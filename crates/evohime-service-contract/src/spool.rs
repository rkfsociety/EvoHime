//! Out-of-band blob transfer for capability payloads that do not fit a bounded
//! contract frame.
//!
//! A contract frame is capped by [`crate::MAX_SERVICE_FRAME_BYTES`] (`1 MiB`),
//! while image generation legitimately exchanges several megabytes per picture
//! (up to `8 MiB` per image, `4` images per response). Base64 inside JSON adds
//! another third on top, so such payloads can never travel inside a frame.
//!
//! Capabilities that need bulk bytes therefore declare an optional `spool_dir`
//! input property. The caller (Core) creates one private directory per
//! invocation, writes the input blobs there and passes
//! [`SpoolBlobRef`](crate::spool::SpoolBlobRef) descriptors instead of encoded
//! bytes; the service writes its results into
//! the same directory and answers with descriptors. Every blob is addressed by
//! a plain file name inside the directory — never by a path — and is verified
//! by exact length and SHA-256 on the receiving side.
//!
//! Directory privacy is the caller's responsibility: Core creates spool
//! directories with an owner-only, protected DACL (`%LOCALAPPDATA%\EvoHime\
//! runtime\media-spool`), the same way it protects its other local state.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ServiceContractError;

/// Maximum size of one spooled blob, in bytes.
pub const MAX_SPOOL_BLOB_BYTES: usize = 8 * 1024 * 1024;

/// Maximum number of blobs one capability exchange may reference: four input
/// images, one mask and four generated images with headroom.
pub const MAX_SPOOL_BLOBS: usize = 16;

/// Longest accepted spool file name, in bytes.
pub const MAX_SPOOL_NAME_BYTES: usize = 64;

/// Capability input property that selects spool transfer for bulk bytes.
pub const SPOOL_DIR_PROPERTY: &str = "spool_dir";

/// Reference to one blob stored inside a spool directory.
///
/// `name` is a plain file name inside the directory: separators, `..` and
/// leading dots are rejected, so a reference can never escape the directory it
/// was issued for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpoolBlobRef {
    /// Plain file name inside the spool directory.
    pub name: String,
    /// Exact blob length in bytes.
    pub bytes: u64,
    /// Lowercase hex SHA-256 of the blob.
    pub sha256: String,
}

impl SpoolBlobRef {
    /// Validates the file name, the declared length and the digest shape.
    pub fn validate(&self) -> Result<(), ServiceContractError> {
        validate_spool_name(&self.name)?;
        if self.bytes == 0 || self.bytes > MAX_SPOOL_BLOB_BYTES as u64 {
            return Err(ServiceContractError::invalid_input(format!(
                "spool blob length must be between 1 and {MAX_SPOOL_BLOB_BYTES}"
            )));
        }
        if self.sha256.len() != 64 || !self.sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ServiceContractError::invalid_input(
                "spool blob sha256 must be 64 hex characters",
            ));
        }
        Ok(())
    }
}

/// Returns the lowercase hex SHA-256 digest of `bytes`.
pub fn spool_sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(HEX[usize::from(byte >> 4)] as char);
        out.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    out
}

fn validate_spool_name(name: &str) -> Result<(), ServiceContractError> {
    if name.is_empty() || name.len() > MAX_SPOOL_NAME_BYTES {
        return Err(ServiceContractError::invalid_input(format!(
            "spool blob name length must be between 1 and {MAX_SPOOL_NAME_BYTES}"
        )));
    }
    if !name.bytes().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_' | b'.')
    }) {
        return Err(ServiceContractError::invalid_input(
            "spool blob name contains unsupported characters",
        ));
    }
    if name == "." || name == ".." || name.starts_with('.') {
        return Err(ServiceContractError::invalid_input(
            "spool blob name must be a plain file name inside the spool directory",
        ));
    }
    Ok(())
}

/// Resolves an existing spool directory to its canonical absolute path.
///
/// The directory must be absolute so a relative path can never be interpreted
/// against the service process working directory.
pub fn canonical_spool_dir(dir: &Path) -> Result<PathBuf, ServiceContractError> {
    if !dir.is_absolute() {
        return Err(ServiceContractError::invalid_input(
            "spool_dir must be an absolute path",
        ));
    }
    let canonical = std::fs::canonicalize(dir)
        .map_err(|_| ServiceContractError::invalid_input("spool_dir is missing"))?;
    if !canonical.is_dir() {
        return Err(ServiceContractError::invalid_input(
            "spool_dir is not a directory",
        ));
    }
    Ok(canonical)
}

/// Reads one blob from `dir` and verifies its declared length and digest.
///
/// The read is bounded by the reference: a file that grew after the length check
/// cannot make the caller allocate more than one byte beyond the declared size.
pub fn read_spool_blob(
    dir: &Path,
    reference: &SpoolBlobRef,
) -> Result<Vec<u8>, ServiceContractError> {
    reference.validate()?;
    let directory = canonical_spool_dir(dir)?;
    let path = directory.join(&reference.name);
    // Ссылка-ярлык могла бы увести чтение за пределы каталога вызова.
    let link_metadata = std::fs::symlink_metadata(&path)
        .map_err(|_| ServiceContractError::invalid_input("spool blob is unreadable"))?;
    if link_metadata.file_type().is_symlink() || !link_metadata.is_file() {
        return Err(ServiceContractError::invalid_input(
            "spool blob is not a regular file",
        ));
    }
    let file = std::fs::File::open(&path)
        .map_err(|_| ServiceContractError::invalid_input("spool blob is unreadable"))?;
    let metadata = file
        .metadata()
        .map_err(|_| ServiceContractError::invalid_input("spool blob is unreadable"))?;
    if !metadata.is_file() {
        return Err(ServiceContractError::invalid_input(
            "spool blob is not a regular file",
        ));
    }
    if metadata.len() != reference.bytes {
        return Err(ServiceContractError::invalid_input(
            "spool blob length does not match its reference",
        ));
    }
    let mut bytes = Vec::with_capacity(reference.bytes as usize);
    let mut reader = std::io::Read::take(file, reference.bytes.saturating_add(1));
    std::io::Read::read_to_end(&mut reader, &mut bytes)
        .map_err(|_| ServiceContractError::invalid_input("spool blob is unreadable"))?;
    if bytes.len() as u64 != reference.bytes || spool_sha256_hex(&bytes) != reference.sha256 {
        return Err(ServiceContractError::invalid_input(
            "spool blob digest does not match its reference",
        ));
    }
    Ok(bytes)
}

/// Writes one new blob into `dir` and returns its reference.
///
/// Existing files are never overwritten: a spool directory belongs to exactly
/// one invocation, so a collision means the caller reused a directory.
pub fn write_spool_blob(
    dir: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<SpoolBlobRef, ServiceContractError> {
    validate_spool_name(name)?;
    if bytes.is_empty() || bytes.len() > MAX_SPOOL_BLOB_BYTES {
        return Err(ServiceContractError::invalid_input(format!(
            "spool blob length must be between 1 and {MAX_SPOOL_BLOB_BYTES}"
        )));
    }
    let directory = canonical_spool_dir(dir)?;
    let path = directory.join(name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|_| ServiceContractError::invalid_input("spool blob could not be created"))?;
    {
        use std::io::Write;
        file.write_all(bytes)
            .map_err(|_| ServiceContractError::invalid_input("spool blob could not be written"))?;
        file.flush()
            .map_err(|_| ServiceContractError::invalid_input("spool blob could not be written"))?;
    }
    Ok(SpoolBlobRef {
        name: name.to_owned(),
        bytes: bytes.len() as u64,
        sha256: spool_sha256_hex(bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_spool_dir(label: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or_default();
        let path = std::env::temp_dir().join(format!(
            "evohime-spool-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("spool dir");
        path
    }

    #[test]
    fn blob_round_trips_and_detects_tampering() {
        let dir = temp_spool_dir("round-trip");
        let bytes = vec![7_u8; 4096];
        let reference = write_spool_blob(&dir, "input-0.bin", &bytes).expect("write blob");
        assert_eq!(reference.bytes, 4096);
        assert_eq!(reference.sha256.len(), 64);
        assert_eq!(read_spool_blob(&dir, &reference).expect("read blob"), bytes);

        std::fs::write(dir.join("input-0.bin"), vec![8_u8; 4096]).expect("tamper");
        assert!(read_spool_blob(&dir, &reference).is_err());

        assert!(write_spool_blob(&dir, "input-0.bin", &bytes).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn references_cannot_escape_the_spool_directory() {
        let dir = temp_spool_dir("escape");
        for name in ["../input.bin", "sub/input.bin", "..", ".", ".hidden"] {
            let reference = SpoolBlobRef {
                name: name.to_owned(),
                bytes: 1,
                sha256: "0".repeat(64),
            };
            assert!(
                reference.validate().is_err(),
                "{name} must be rejected as a spool name"
            );
            assert!(write_spool_blob(&dir, name, b"x").is_err());
        }
        assert!(write_spool_blob(Path::new("relative"), "input.bin", b"x").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn references_and_blobs_enforce_the_size_bound() {
        let dir = temp_spool_dir("bounds");
        let oversized = SpoolBlobRef {
            name: "input.bin".to_owned(),
            bytes: (MAX_SPOOL_BLOB_BYTES + 1) as u64,
            sha256: "0".repeat(64),
        };
        assert!(oversized.validate().is_err());
        let empty = SpoolBlobRef {
            name: "input.bin".to_owned(),
            bytes: 0,
            sha256: "0".repeat(64),
        };
        assert!(empty.validate().is_err());
        assert!(write_spool_blob(&dir, "input.bin", &[]).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
