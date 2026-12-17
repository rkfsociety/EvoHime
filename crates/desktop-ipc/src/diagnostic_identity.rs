//! Local diagnostic identity shared by the Windows desktop processes.
//! Not an authentication credential or hardware fingerprint.

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
};

const ID_FILE: &str = "diagnostic-device-id";

fn valid_id(id: &str) -> bool {
    id.len() == 35
        && id.starts_with("pc-")
        && id[3..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn read_id(path: &Path) -> Option<String> {
    let mut value = String::new();
    File::open(path)
        .ok()?
        .take(64)
        .read_to_string(&mut value)
        .ok()?;
    valid_id(&value).then_some(value)
}

fn random_id() -> Option<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    let mut result = String::from("pc-");
    for byte in bytes {
        use std::fmt::Write as _;
        write!(&mut result, "{byte:02x}").ok()?;
    }
    Some(result)
}

fn create_id(data_dir: &Path) -> Option<String> {
    let target = data_dir.join(ID_FILE);
    if target.exists() {
        return read_id(&target);
    }
    fs::create_dir_all(data_dir).ok()?;
    let id = random_id()?;
    let temporary = data_dir.join(format!(".{ID_FILE}-{id}.tmp"));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .ok()?;
    let written = file.write_all(id.as_bytes()).is_ok();
    drop(file);
    if written {
        // Publish complete bytes without replacing another process's winner.
        let _ = fs::hard_link(&temporary, &target);
    }
    let _ = fs::remove_file(&temporary);
    read_id(&target)
}

/// Returns a random, persistent ID for this local data directory, or
/// `unknown` when storage is unavailable or the existing ID is invalid.
/// Does not read the computer name, serial number, user name or IP address.
pub fn diagnostic_device_id(data_dir: &Path) -> String {
    create_id(data_dir).unwrap_or_else(|| "unknown".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_id_is_stable_and_distinct_per_directory() {
        let root = std::env::temp_dir().join(random_id().unwrap());
        let first = root.join("first");
        let second = root.join("second");
        let id = diagnostic_device_id(&first);
        assert!(valid_id(&id));
        assert_eq!(id, diagnostic_device_id(&first));
        assert_ne!(id, diagnostic_device_id(&second));
        fs::write(first.join(ID_FILE), "invalid").unwrap();
        assert_eq!(diagnostic_device_id(&first), "unknown");
        assert_eq!(fs::read_to_string(first.join(ID_FILE)).unwrap(), "invalid");
        fs::remove_dir_all(root).unwrap();
    }
}
