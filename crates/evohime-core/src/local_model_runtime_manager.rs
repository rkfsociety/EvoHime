//! Core-owned hardware discovery and secure managed artifact effects.
//! Pure contracts and decisions are provided by the existing model-router.
pub use evohime_model_router::local_model_runtime_manager::*;
use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

#[cfg(windows)]
pub fn discover_hardware() -> Result<LocalHardwareProfile, ManagerError> {
    use std::mem::zeroed;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let cpu_threads = std::thread::available_parallelism()
        .map_err(|_| ManagerError::Invalid("cpu discovery"))?
        .get()
        .min(u16::MAX as usize) as u16;
    let mut memory: MEMORYSTATUSEX = unsafe { zeroed() };
    memory.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut memory) } == 0 || memory.ullTotalPhys == 0 {
        return Err(ManagerError::Invalid("memory discovery"));
    }
    let data_dir = crate::get_data_directory();
    let mut wide: Vec<u16> = data_dir.as_os_str().encode_wide().collect();
    wide.push(0);
    let mut available = 0u64;
    let disk_ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } != 0;
    let runtime_candidates = if std::env::var_os("EVOHIME_LOCAL_ADAPTER_EXE").is_some() {
        vec!["openai-compatible-loopback-v1".into()]
    } else {
        Vec::new()
    };
    let fingerprint = canonical_hash(&(
        cpu_threads,
        memory.ullTotalPhys,
        disk_ok.then_some(available),
        &runtime_candidates,
    ));
    let profile = LocalHardwareProfile {
        schema_version: SCHEMA_VERSION,
        revision: 1,
        cpu_threads,
        ram_bytes: memory.ullTotalPhys,
        accelerator_bytes: None,
        disk_free_bytes: available,
        runtime_candidates,
        fingerprint,
    };
    profile.validate()?;
    Ok(profile)
}

/// Returns a fresh Windows estimate of currently available physical memory.
#[cfg(windows)]
pub fn available_memory_bytes() -> Result<u64, ManagerError> {
    use std::mem::zeroed;
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut memory: MEMORYSTATUSEX = unsafe { zeroed() };
    memory.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut memory) } == 0 || memory.ullAvailPhys == 0 {
        return Err(ManagerError::Invalid("available memory discovery"));
    }
    Ok(memory.ullAvailPhys)
}

/// Discovers host hardware and, when a `model-router` service is registered,
/// enriches `accelerator_bytes` via `model_router.probe_accelerator`.
pub async fn discover_hardware_with_registry(
    registry: Option<&crate::module_registry::ModuleRegistry>,
) -> Result<LocalHardwareProfile, ManagerError> {
    let mut profile = discover_hardware()?;
    if let Some(registry) = registry {
        if let Ok(payload) = registry
            .invoke(
                format!("probe-accelerator-{}", uuid::Uuid::new_v4()),
                "model_router.probe_accelerator",
                serde_json::json!({}),
                None,
                |_| Ok(()),
            )
            .await
        {
            if let Some(bytes) = payload.get("accelerator_bytes").and_then(|v| v.as_u64()) {
                profile.accelerator_bytes = Some(bytes);
            }
        }
    }
    Ok(profile)
}

#[cfg(not(windows))]
pub fn discover_hardware() -> Result<LocalHardwareProfile, ManagerError> {
    let cpu_threads = std::thread::available_parallelism()
        .map_err(|_| ManagerError::Invalid("cpu discovery"))?
        .get()
        .min(u16::MAX as usize) as u16;
    let profile = LocalHardwareProfile {
        schema_version: SCHEMA_VERSION,
        revision: 1,
        cpu_threads,
        ram_bytes: 1,
        accelerator_bytes: None,
        disk_free_bytes: 1,
        runtime_candidates: Vec::new(),
        fingerprint: canonical_hash(&cpu_threads),
    };
    Ok(profile)
}

/// Download a verified artifact into a Core-owned staging file. A shorter
/// existing file is resumed only with an explicit range response; an unknown
/// response is never appended blindly. The caller owns the managed-path check
/// and supplies cancellation from the Core operation budget.
pub async fn download_verified_artifact(
    url: &str,
    staging: &Path,
    expected_hash: &str,
    expected_size: u64,
    cancellation: &tokio_util::sync::CancellationToken,
) -> Result<(), ManagerError> {
    if !(url.starts_with("https://")
        || url.starts_with("http://127.0.0.1:")
        || url.starts_with("http://localhost:"))
        || !valid_hash(expected_hash)
        || expected_size == 0
        || expected_size > MAX_ARTIFACT_BYTES
    {
        return Err(ManagerError::Download("invalid download contract"));
    }
    let existing = fs::metadata(staging)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    if existing > expected_size {
        return Err(ManagerError::Download("staging exceeds expected size"));
    }
    if cancellation.is_cancelled() {
        return Err(ManagerError::Download("cancelled"));
    }
    if let Some(parent) = staging.parent() {
        fs::create_dir_all(parent).map_err(|_| ManagerError::Download("staging directory"))?;
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| ManagerError::Download("client"))?;
    let mut request = client.get(url);
    if existing > 0 && existing < expected_size {
        request = request.header(reqwest::header::RANGE, format!("bytes={existing}-"));
    }
    let response = request
        .send()
        .await
        .map_err(|_| ManagerError::Download("transport"))?;
    let status = response.status();
    let resume = existing > 0 && status == reqwest::StatusCode::PARTIAL_CONTENT;
    if !(status.is_success() && (existing == 0 || resume || status == reqwest::StatusCode::OK)) {
        return Err(ManagerError::Download("range response"));
    }
    let mut file = if resume {
        fs::OpenOptions::new()
            .append(true)
            .open(staging)
            .map_err(|_| ManagerError::Download("staging open"))?
    } else {
        fs::File::create(staging).map_err(|_| ManagerError::Download("staging create"))?
    };
    let mut downloaded = if resume { existing } else { 0 };
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        if cancellation.is_cancelled() {
            return Err(ManagerError::Download("cancelled"));
        }
        let chunk = chunk.map_err(|_| ManagerError::Download("body"))?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        if downloaded > expected_size {
            return Err(ManagerError::Download("response exceeds expected size"));
        }
        file.write_all(&chunk)
            .map_err(|_| ManagerError::Download("staging write"))?;
    }
    file.flush()
        .map_err(|_| ManagerError::Download("staging flush"))?;
    if downloaded != expected_size {
        return Err(ManagerError::Download("incomplete artifact"));
    }
    let (observed_hash, observed_size) = file_sha256(staging)?;
    if observed_hash != expected_hash || observed_size != expected_size {
        return Err(ManagerError::Download("artifact verification failed"));
    }
    Ok(())
}

/// Resolves and verifies one immutable artifact under the managed model root.
/// A missing or stale registry path, symlink, hash or size fails closed.
pub fn verify_managed_artifact(
    models_root: &Path,
    relative_path: &Path,
    expected_hash: &str,
    expected_size: u64,
) -> Result<PathBuf, ManagerError> {
    if !valid_hash(expected_hash) || expected_size == 0 || expected_size > MAX_ARTIFACT_BYTES {
        return Err(ManagerError::Invalid("artifact identity"));
    }
    let path = managed_artifact_path(models_root, relative_path)?;
    let (observed_hash, observed_size) = file_sha256(&path)?;
    if observed_hash != expected_hash || observed_size != expected_size {
        return Err(ManagerError::Invalid("artifact verification failed"));
    }
    Ok(path)
}

pub fn managed_artifact_path(root: &Path, relative: &Path) -> Result<PathBuf, ManagerError> {
    validate_artifact_relative_path(relative)?;
    let metadata =
        fs::symlink_metadata(root).map_err(|_| ManagerError::Invalid("artifact root"))?;
    if !metadata.is_dir() || unsafe_managed_path(&metadata) {
        return Err(ManagerError::Invalid("artifact root"));
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err(ManagerError::Invalid("artifact path"));
        };
        current.push(part);
        if let Ok(metadata) = fs::symlink_metadata(&current) {
            if unsafe_managed_path(&metadata) {
                return Err(ManagerError::Invalid("artifact path"));
            }
        }
    }
    Ok(root.join(relative))
}

fn file_sha256(path: &Path) -> Result<(String, u64), ManagerError> {
    let metadata =
        fs::symlink_metadata(path).map_err(|_| ManagerError::Invalid("artifact file"))?;
    if !metadata.file_type().is_file() || unsafe_managed_path(&metadata) {
        return Err(ManagerError::Invalid("artifact file"));
    }
    let mut file = fs::File::open(path).map_err(|_| ManagerError::Invalid("artifact file"))?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|_| ManagerError::Invalid("artifact file"))?;
        if read == 0 {
            break;
        }
        size = size.saturating_add(read as u64);
        hash.update(&buffer[..read]);
    }
    Ok((hex::encode(hash.finalize()), size))
}

fn unsafe_managed_path(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Verify a staging file and atomically promote it into the Core-owned root.
/// Existing destinations are rejected so an immutable revision cannot be
/// silently replaced by an unreviewed download.
pub fn atomic_promote_verified_artifact(
    staging: &Path,
    destination: &Path,
    expected_hash: &str,
    expected_size: u64,
) -> Result<(), ManagerError> {
    if !valid_hash(expected_hash) || expected_size == 0 || staging == destination {
        return Err(ManagerError::Invalid("artifact promotion input"));
    }
    if destination.exists() {
        return Err(ManagerError::Invalid("artifact already installed"));
    }
    if staging.parent().is_none() || destination.parent().is_none() {
        return Err(ManagerError::Invalid("artifact path"));
    }
    let (observed_hash, observed_size) = file_sha256(staging)?;
    if observed_hash != expected_hash || observed_size != expected_size {
        return Err(ManagerError::Invalid("artifact verification failed"));
    }
    let Some(destination_parent) = destination.parent() else {
        return Err(ManagerError::Invalid("artifact destination"));
    };
    fs::create_dir_all(destination_parent)
        .map_err(|_| ManagerError::Invalid("artifact destination"))?;
    fs::rename(staging, destination).map_err(|_| ManagerError::Invalid("artifact promotion failed"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adaptation_source_artifact_requires_registry_bound_path_hash_and_size() {
        let directory = tempfile::tempdir().unwrap();
        let models_root = directory.path().join("models");
        std::fs::create_dir(&models_root).unwrap();
        std::fs::write(models_root.join("source.gguf"), b"managed model bytes").unwrap();
        let hash = hex::encode(Sha256::digest(b"managed model bytes"));
        assert!(verify_managed_artifact(
            &models_root,
            Path::new("source.gguf"),
            &hash,
            b"managed model bytes".len() as u64,
        )
        .is_ok());
        assert!(verify_managed_artifact(&models_root, Path::new("source.gguf"), &hash, 1).is_err());
        assert!(verify_managed_artifact(
            &models_root,
            Path::new("../outside.gguf"),
            &hash,
            b"managed model bytes".len() as u64,
        )
        .is_err());

        let artifact = LocalArtifactRecord {
            model_id: "m".into(),
            model_revision: 1,
            relative_path: Some("../outside.gguf".into()),
            expected_hash: hash.clone(),
            expected_size_bytes: b"managed model bytes".len() as u64,
            state: ArtifactState::Installed,
            content_hash: None,
        };
        assert!(artifact.validate().is_err());

        let legacy_record: LocalArtifactRecord = serde_json::from_value(serde_json::json!({
            "model_id": "legacy-model",
            "model_revision": 1,
            "expected_hash": hash,
            "expected_size_bytes": 19,
            "state": "installed",
            "content_hash": hash
        }))
        .unwrap();
        assert_eq!(legacy_record.relative_path, None);
        assert!(legacy_record.validate().is_ok());
    }

    #[test]
    fn verified_staging_is_promoted_and_wrong_hash_is_not() {
        let root = std::env::temp_dir().join(format!("evohime-local-model-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let staging = root.join("staging.part");
        let destination = root.join("model.gguf");
        let contents = b"verified artifact";
        fs::write(&staging, contents).unwrap();
        let expected = hex::encode(Sha256::digest(contents));
        assert!(atomic_promote_verified_artifact(
            &staging,
            &destination,
            &expected,
            contents.len() as u64
        )
        .is_ok());
        assert_eq!(fs::read(&destination).unwrap(), contents);
        fs::write(&staging, contents).unwrap();
        assert!(atomic_promote_verified_artifact(
            &staging,
            &root.join("second.gguf"),
            &"a".repeat(64),
            contents.len() as u64
        )
        .is_err());
        let _ = fs::remove_dir_all(&root);
    }
}
