#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
use evohime_local_storage::{LocalDatabase, SCHEMA_VERSION};
use jni::{objects::{JClass, JString}, sys::jstring, JNIEnv};
use std::path::Path;

fn probe(root: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let db = LocalDatabase::open(root.join("evohime.db"))?;
    let version = db.schema_version()?;
    if version != SCHEMA_VERSION || !db.has_events_table()? {
        return Err("Storage schema verification failed".into());
    }
    Ok(format!("Rust / SQLite: OK\\nSchema: {version}"))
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
