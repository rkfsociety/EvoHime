#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
use evohime_local_storage::{LocalDatabase, SCHEMA_VERSION};
use jni::{objects::{JClass, JString}, sys::jstring, JNIEnv};
use std::path::Path;
use evohime_core::{CoreVersion, EventJournal};
use std::sync::Mutex;
use evohime_hive::{honeycomb_db::{HiveDatabase, HIVE_DB_SCHEMA_VERSION}, honeycomb_engine::HoneycombEngine};
static REPORT: Mutex<Option<String>> = Mutex::new(None);
static STARTUP: Mutex<()> = Mutex::new(());
static WORKER: Mutex<Option<(tokio::sync::oneshot::Sender<()>, std::thread::JoinHandle<()>)>> = Mutex::new(None);

fn probe(root: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let _guard = STARTUP.lock().map_err(|_| "Startup lock poisoned")?;
    let mut worker = WORKER.lock().map_err(|_| "Worker lock poisoned")?;
    if let Some((_, thread)) = worker.as_ref() {
        if !thread.is_finished() { return REPORT.lock().map_err(|_| "Report lock poisoned")?.clone().ok_or_else(|| "Core report unavailable".into()); }
    }
    if let Some((_, thread)) = worker.take() { let _ = thread.join(); }
    let db = LocalDatabase::open(root.join("evohime.db"))?;
    let version = db.schema_version()?;
    if version != SCHEMA_VERSION || !db.has_events_table()? {
        return Err("Storage schema verification failed".into());
    }
    drop(db);
    let path = root.join("evohime.db");
    let hive_path = root.join("hive.db");
    let (stop, shutdown) = tokio::sync::oneshot::channel();
    let (ready, result) = std::sync::mpsc::sync_channel(1);
    let thread = std::thread::Builder::new().stack_size(8 * 1024 * 1024).spawn(move || {
        let run = || -> Result<(), String> {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
            runtime.block_on(async {
                let journal = EventJournal::open(path).map_err(|e| e.to_string())?;
                journal.recover_and_reconcile_after_restart().await.map_err(|e| e.to_string())?;
                journal.recover_persistent_agent_registry().await.map_err(|e| e.to_string())?;
                journal.recover_grounded_research_sessions().await.map_err(|e| e.to_string())?;
                journal.recover_execution_environment_profiles().await.map_err(|e| e.to_string())?;
                journal.recover_model_provenance_on_startup().await.map_err(|e| e.to_string())?;
                journal.recover_continuation_runs().await.map_err(|e| e.to_string())?;
                journal.recover_retained_children().await.map_err(|e| e.to_string())?;
                journal.recover_analysis_kernels().await.map_err(|e| e.to_string())?;
                journal.recover_durable_background_execution(evohime_core::task_memory::now_millis() as i64).await.map_err(|e| e.to_string())?;
                let retention = evohime_core::spawn_model_provenance_retention(journal.clone());
                let ambient = evohime_core::spawn_ambient_retention(journal.clone());
                let hive = HoneycombEngine::open(HiveDatabase::open(&hive_path).map_err(|e| e.to_string())?, &[]).map_err(|e| e.to_string())?;
                let world = hive.world();
                let agents: usize = world.cities.iter().flat_map(|city| &city.sectors).map(|sector| sector.agents.len()).sum();
                let report = format!("Rust / SQLite: OK\nSchema: {version}\nCore {}: running\nHive: storage ready (schema {HIVE_DB_SCHEMA_VERSION})\nHive city agents: {agents}\nHive dispatch: disabled", CoreVersion::current());
                *REPORT.lock().map_err(|_| "Report lock poisoned")? = Some(report.clone());
                let _ = ready.send(Ok(report));
                let _ = shutdown.await;
                drop((retention, ambient, journal, hive));
                if let Ok(mut report) = REPORT.lock() { *report = None; }
                Ok(())
            })
        };
        if let Err(error) = run() { let _ = ready.send(Err(error)); }
    })?;
    match result.recv() {
        Ok(Ok(report)) => { *worker = Some((stop, thread)); Ok(report) }
        Ok(Err(error)) => { let _ = thread.join(); Err(error.into()) }
        Err(error) => { let _ = thread.join(); Err(error.into()) }
    }
}

/// JNI diagnostic entry point for the Android bootstrap.
#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_probe(
    mut env: JNIEnv, _class: JClass, root: JString,
) -> jstring {
    let result = match env.get_string(&root) {
        Ok(value) => {
            let path: String = value.into();
            match std::panic::catch_unwind(|| probe(Path::new(&path))) {
                Ok(Ok(report)) => report,
                Ok(Err(error)) => format!("Rust / SQLite: {error}"),
                Err(_) => "Rust / SQLite: native failure".to_owned(),
            }
        }
        Err(error) => format!("JNI: {error}"),
    };
    match env.new_string(result.replace("\\n", "\n")) {
        Ok(value) => value.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

fn stop_worker() -> Result<(), String> {
    let _guard = STARTUP.lock().map_err(|_| "Startup lock poisoned")?;
    let mut worker = WORKER.lock().map_err(|_| "Worker lock poisoned")?;
    if let Some((stop, thread)) = worker.take() {
        let _ = stop.send(());
        thread.join().map_err(|_| "Core thread failed")?;
    }
    Ok(())
}

#[no_mangle]
pub extern "system" fn Java_com_evohime_android_NativeBridge_stop(
    env: JNIEnv, _class: JClass,
) -> jstring {
    let report = match stop_worker() {
        Ok(()) => "Core: stopped\nHive: stopped".to_owned(),
        Err(error) => error,
    };
    env.new_string(report).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opens_and_reopens_shared_schema() {
        let root = tempfile::tempdir().unwrap();
        assert!(probe(root.path()).unwrap().contains("Hive: storage ready"));
        assert!(probe(root.path()).unwrap().contains("running"));
        stop_worker().unwrap();
        assert!(probe(root.path()).unwrap().contains("OK"));
        stop_worker().unwrap();
    }
}
