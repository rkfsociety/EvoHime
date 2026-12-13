#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
use evohime_local_storage::{LocalDatabase, SCHEMA_VERSION};
use jni::{objects::{JClass, JString}, sys::jstring, JNIEnv};
use std::path::Path;
use evohime_core::{CoreVersion, EventJournal};
use std::sync::Mutex;
static STARTUP: Mutex<()> = Mutex::new(());

fn probe(root: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let _guard = STARTUP.lock().map_err(|_| "Startup lock poisoned")?;
    let db = LocalDatabase::open(root.join("evohime.db"))?;
    let version = db.schema_version()?;
    if version != SCHEMA_VERSION || !db.has_events_table()? {
        return Err("Storage schema verification failed".into());
    }
    drop(db);
    let path = root.join("evohime.db");
    let report = std::thread::Builder::new().stack_size(8 * 1024 * 1024).spawn(move || -> Result<String, String> {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        runtime.block_on(async {
            let journal = EventJournal::open(path).map_err(|e| e.to_string())?;
            journal.recover_and_reconcile_after_restart().await.map_err(|e| e.to_string())?;
            journal.recover_persistent_agent_registry().await.map_err(|e| e.to_string())?;
            Ok(format!("Rust / SQLite: OK\nSchema: {version}\nCore {}: journal recovery OK", CoreVersion::current()))
        })
    })?.join().map_err(|_| "Core startup thread failed")?;
    Ok(report?)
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opens_and_reopens_shared_schema() {
        let root = tempfile::tempdir().unwrap();
        assert!(probe(root.path()).unwrap().contains("OK"));
        assert!(probe(root.path()).unwrap().contains("OK"));
    }
}
