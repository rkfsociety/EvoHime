use crate::{ToolContext, ToolError, ToolResult};
use evohime_permissions::Permission;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

// ============================================================================
// archive_create: Create tar/zip archive
// ============================================================================

/// Registry identifier for archive creation.
pub const CREATE_NAME: &str = "archive_create";
/// Catalog summary for archive creation.
pub const CREATE_DESCRIPTION: &str = "Create a tar.gz or zip archive";
/// Permissions needed to read source entries and write the archive.
pub const CREATE_PERMISSIONS: &[Permission] =
    &[Permission::FilesystemRead, Permission::FilesystemWrite];
/// Maximum runtime for archive creation.
pub const CREATE_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Deserialize)]
struct CreateInput {
    source: String,      // file or directory to archive
    destination: String, // output archive path
    #[serde(default = "default_format")]
    format: String, // "tar" | "gz" | "tar.gz" | "zip"
}

fn default_format() -> String {
    "tar.gz".to_string()
}

/// Creates a tar, gzip-compressed tar, or ZIP archive from a workspace path.
///
/// Both source and destination are resolved through the workspace sandbox.
///
/// # Errors
///
/// Returns [`ToolError`] for invalid formats or paths, unavailable archive
/// utilities, process failure, timeout, or I/O errors.
pub async fn create(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: CreateInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: CREATE_NAME.to_string(),
        message: e.to_string(),
    })?;

    let source = ctx.sandbox()?.resolve_existing(&opts.source)?;
    let dest = ctx.sandbox()?.resolve_for_write(&opts.destination)?;

    match opts.format.as_str() {
        "tar" | "tar.gz" | "gz" => {
            let dest_str = dest.to_string_lossy().into_owned();
            let mut args = vec![];

            if opts.format == "tar.gz" || opts.format == "gz" {
                args.push("-z");
            }

            args.push("-c");
            args.push("-f");
            args.push(&dest_str);

            // tar получает имя записи одинаково для файла и каталога:
            // рабочий каталог уже переставлен на родителя источника.
            let source_name = source
                .file_name()
                .ok_or_else(|| ToolError::InvalidInput {
                    tool: "archive".into(),
                    message: "source path has no file name".into(),
                })?
                .to_string_lossy()
                .into_owned();
            args.push(&source_name);

            let mut command = Command::new("tar");
            command
                .args(&args)
                .current_dir(source.parent().unwrap_or_else(|| std::path::Path::new(".")));
            let output = run_bounded_command(&mut command)
                .await
                .map_err(|e| ToolError::Execution(format!("tar failed: {e}")))?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(ToolError::Execution(format!("tar failed: {}", stderr)));
            }

            Ok(ToolResult {
                output: format!(
                    "Archive created: {}",
                    dest.file_name().unwrap_or_default().to_string_lossy()
                ),
                structured: json!({
                    "action": "create",
                    "format": opts.format,
                    "source": opts.source,
                    "destination": opts.destination,
                    "success": true
                }),
            })
        }
        "zip" => {
            let source_for_worker = source.clone();
            let dest_for_worker = dest.clone();
            let token = tokio_util::sync::CancellationToken::new();
            let _cancel_on_drop = token.clone().drop_guard();
            tokio::task::spawn_blocking(move || {
                create_zip(&source_for_worker, &dest_for_worker, &token)
            })
            .await
            .map_err(|e| ToolError::Execution(format!("ZIP worker failed: {e}")))?
            .map_err(|e| ToolError::Execution(format!("ZIP create failed: {e}")))?;
            Ok(ToolResult {
                output: format!(
                    "Archive created: {}",
                    dest.file_name().unwrap_or_default().to_string_lossy()
                ),
                structured: json!({
                    "action": "create",
                    "format": opts.format,
                    "source": opts.source,
                    "destination": opts.destination,
                    "success": true
                }),
            })
        }
        _ => Err(ToolError::InvalidInput {
            tool: CREATE_NAME.to_string(),
            message: format!(
                "unsupported format '{}', expected: tar|tar.gz|gz|zip",
                opts.format
            ),
        }),
    }
}

// ZIP creation uses the same limits as ZIP extraction. A cancelled operation
// never exposes a partially written destination.
fn create_zip(
    source: &Path,
    destination: &Path,
    cancel: &tokio_util::sync::CancellationToken,
) -> io::Result<()> {
    use std::io::Write;
    let parent = destination
        .parent()
        .ok_or_else(|| io::Error::other("archive destination has no parent"))?;
    let root = source
        .parent()
        .ok_or_else(|| io::Error::other("archive source has no parent"))?;
    if destination.starts_with(source) {
        return Err(io::Error::other("archive destination is inside source"));
    }
    let staging = parent.join(format!(".evohime-zip-{}.tmp", uuid::Uuid::new_v4()));
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging)?;
    let result = (|| {
        let start = std::time::Instant::now();
        let check = || {
            if cancel.is_cancelled() || start.elapsed() >= CREATE_TIMEOUT {
                Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "ZIP creation cancelled",
                ))
            } else {
                Ok(())
            }
        };
        let mut writer = zip::ZipWriter::new(file);
        let mut pending = vec![source.to_path_buf()];
        let mut entries = 0;
        let mut total = 0_u64;
        let options = zip::write::SimpleFileOptions::default();
        while let Some(path) = pending.pop() {
            check()?;
            entries += 1;
            if entries > MAX_ARCHIVE_ENTRIES {
                return Err(io::Error::other("archive contains too many entries"));
            }
            let metadata = std::fs::symlink_metadata(&path)?;
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if metadata.file_attributes() & 0x400 != 0 {
                    return Err(io::Error::other("archive source contains a reparse point"));
                }
            }
            if metadata.file_type().is_symlink() || !path.canonicalize()?.starts_with(source) {
                return Err(io::Error::other(
                    "archive source contains a link or escaped path",
                ));
            }
            let relative = path.strip_prefix(root).map_err(io::Error::other)?;
            let name = relative
                .to_str()
                .ok_or_else(|| io::Error::other("archive entry name is not UTF-8"))?
                .replace('\\', "/");
            safe_archive_path(Path::new(&name))?;
            if metadata.is_dir() {
                writer
                    .add_directory(format!("{name}/"), options)
                    .map_err(io::Error::other)?;
                for child in std::fs::read_dir(&path)? {
                    check()?;
                    if pending.len() + entries >= MAX_ARCHIVE_ENTRIES {
                        return Err(io::Error::other("archive contains too many entries"));
                    }
                    pending.push(child?.path());
                }
            } else if metadata.is_file() {
                writer.start_file(name, options).map_err(io::Error::other)?;
                let mut input = std::fs::File::open(&path)?;
                let mut buf = [0_u8; 64 * 1024];
                loop {
                    check()?;
                    let n = input.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    reserve_extraction(&mut total, n as u64)?;
                    writer.write_all(&buf[..n])?;
                }
            } else {
                return Err(io::Error::other("unsupported archive source entry"));
            }
        }
        writer.finish().map_err(io::Error::other)?;
        check()?;
        // Atomic new-name publication; neither overwrites an existing file nor
        // follows an existing destination symlink.
        std::fs::hard_link(&staging, destination)
    })();
    let _ = std::fs::remove_file(&staging);
    result
}

// ============================================================================
// archive_extract: Extract archive
// ============================================================================

/// Registry identifier for archive extraction.
pub const EXTRACT_NAME: &str = "archive_extract";
/// Catalog summary for archive extraction.
pub const EXTRACT_DESCRIPTION: &str = "Extract a tar.gz or zip archive";
/// Permission required to create extracted files in the workspace.
pub const EXTRACT_PERMISSIONS: &[Permission] = &[Permission::FilesystemWrite];
/// Maximum runtime for archive extraction.
pub const EXTRACT_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_EXTRACTED_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 4_096;

#[derive(Debug, Deserialize)]
struct ExtractInput {
    archive: String,
    #[serde(default)]
    destination: Option<String>,
}

/// Extracts a ZIP or tar archive into a sandboxed workspace destination.
///
/// Archive paths are checked against traversal, and extraction is bounded by
/// entry-count and uncompressed-size limits.
///
/// # Errors
///
/// Returns [`ToolError`] for invalid paths, unsafe archive entries, extraction
/// limits, worker failure, or I/O errors.
pub async fn extract(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: ExtractInput =
        serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
            tool: EXTRACT_NAME.to_string(),
            message: e.to_string(),
        })?;

    let archive = ctx.sandbox()?.resolve_existing(&opts.archive)?;
    let dest = if let Some(path) = opts.destination {
        ctx.sandbox()?.resolve_for_write(&path)?
    } else {
        ctx.workspace_root.clone()
    };

    // Detect format from file extension
    let is_zip = archive.to_string_lossy().ends_with(".zip");

    let archive_for_worker = archive.clone();
    let dest_for_worker = dest.clone();
    tokio::task::spawn_blocking(move || {
        if is_zip {
            extract_zip(&archive_for_worker, &dest_for_worker)
        } else {
            extract_tar(&archive_for_worker, &dest_for_worker)
        }
    })
    .await
    .map_err(|e| ToolError::Execution(format!("archive extraction worker failed: {e}")))?
    .map_err(|e| ToolError::Execution(format!("archive extraction failed: {e}")))?;

    Ok(ToolResult {
        output: format!("Archive extracted to {}", dest.display()),
        structured: json!({
            "action": "extract",
            "archive": opts.archive,
            "destination": dest.to_string_lossy(),
            "success": true
        }),
    })
}

fn safe_archive_path(raw: &Path) -> io::Result<PathBuf> {
    let mut safe = PathBuf::new();
    for component in raw.components() {
        match component {
            Component::Normal(part) => safe.push(part),
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) | Component::ParentDir => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive entry escapes destination",
                ));
            }
        }
    }
    if safe.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive entry has an empty path",
        ));
    }
    Ok(safe)
}

fn ensure_safe_parent(destination: &Path, target: &Path) -> io::Result<()> {
    if std::fs::symlink_metadata(destination)?
        .file_type()
        .is_symlink()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive destination is a symbolic link",
        ));
    }
    let parent = target.parent().unwrap_or(destination);
    std::fs::create_dir_all(parent)?;
    let mut current = destination.to_path_buf();
    for component in parent
        .strip_prefix(destination)
        .unwrap_or(parent)
        .components()
    {
        if let Component::Normal(part) = component {
            current.push(part);
            let metadata = std::fs::symlink_metadata(&current)?;
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive entry traverses a symbolic link or non-directory",
                ));
            }
        }
    }
    Ok(())
}

fn extract_tar(archive_path: &Path, destination: &Path) -> io::Result<()> {
    let file = std::fs::File::open(archive_path)?;
    let reader: Box<dyn Read> = if archive_path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("gz"))
    {
        Box::new(flate2::read::GzDecoder::new(file))
    } else {
        Box::new(file)
    };
    let mut archive = tar::Archive::new(reader);
    let mut total_bytes = 0_u64;
    for (index, entry) in archive.entries()?.enumerate() {
        if index >= MAX_ARCHIVE_ENTRIES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "archive contains too many entries",
            ));
        }
        let mut entry = entry?;
        let path = safe_archive_path(&entry.path()?)?;
        let entry_type = entry.header().entry_type();
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "symbolic and hard links are not allowed in archives",
            ));
        }
        reserve_extraction(&mut total_bytes, entry.header().size()?)?;
        let target = destination.join(path);
        ensure_safe_parent(destination, &target)?;
        if entry_type.is_dir() {
            std::fs::create_dir_all(&target)?;
        } else if entry_type.is_file() {
            if std::fs::symlink_metadata(&target)
                .map(|metadata| metadata.file_type().is_symlink())
                .unwrap_or(false)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive entry would overwrite a symbolic link",
                ));
            }
            entry.unpack(&target)?;
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported archive entry type",
            ));
        }
    }
    Ok(())
}

fn extract_zip(archive_path: &Path, destination: &Path) -> io::Result<()> {
    let file = std::fs::File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file).map_err(io::Error::other)?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive contains too many entries",
        ));
    }
    let mut total_bytes = 0_u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(io::Error::other)?;
        if entry.is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "symbolic links are not allowed in archives",
            ));
        }
        reserve_extraction(&mut total_bytes, entry.size())?;
        let raw_name = entry.name().map_err(io::Error::other)?.replace('\\', "/");
        let path = safe_archive_path(Path::new(&raw_name))?;
        let target = destination.join(path);
        if entry.is_dir() {
            ensure_safe_parent(destination, &target.join("placeholder"))?;
            std::fs::create_dir_all(&target)?;
        } else {
            ensure_safe_parent(destination, &target)?;
            if std::fs::symlink_metadata(&target)
                .map(|metadata| metadata.file_type().is_symlink())
                .unwrap_or(false)
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive entry would overwrite a symbolic link",
                ));
            }
            let mut output = std::fs::File::create(&target)?;
            io::copy(&mut entry, &mut output)?;
        }
    }
    Ok(())
}

/// Verifies a pinned ZIP archive's exact size and SHA-256, then extracts it
/// into a new staging directory using the runtime's bounded safe extractor.
///
/// The caller must choose a Core-owned destination below a managed root and
/// publish that directory only after validating its package contents.
pub fn extract_verified_zip(
    archive_path: &Path,
    destination: &Path,
    expected_sha256: &str,
    expected_size_bytes: u64,
) -> io::Result<()> {
    if expected_sha256.len() != 64
        || !expected_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        || expected_size_bytes == 0
        || std::fs::symlink_metadata(destination).is_ok()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid verified archive contract",
        ));
    }
    let metadata = std::fs::symlink_metadata(archive_path)?;
    if !metadata.file_type().is_file() || metadata.len() != expected_size_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "verified archive size mismatch",
        ));
    }
    let mut file = std::fs::File::open(archive_path)?;
    let mut digest = sha2::Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    use sha2::Digest;
    loop {
        let read = std::io::Read::read(&mut file, &mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    if hex::encode(digest.finalize()) != expected_sha256.to_ascii_lowercase() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "verified archive digest mismatch",
        ));
    }
    std::fs::create_dir(destination)?;
    if let Err(error) = extract_zip(archive_path, destination) {
        let _ = std::fs::remove_dir_all(destination);
        return Err(error);
    }
    Ok(())
}

fn reserve_extraction(total: &mut u64, bytes: u64) -> io::Result<()> {
    let next = total.checked_add(bytes).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "archive extracted size overflow",
        )
    })?;
    if next > MAX_EXTRACTED_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive extracted size exceeds 64 MiB",
        ));
    }
    *total = next;
    Ok(())
}

// ============================================================================
// archive_list: List archive contents
// ============================================================================

/// Registry identifier for archive entry listing.
pub const LIST_NAME: &str = "archive_list";
/// Catalog summary for archive entry listing.
pub const LIST_DESCRIPTION: &str = "List contents of an archive";
/// Permission required to read the archive from the workspace.
pub const LIST_PERMISSIONS: &[Permission] = &[Permission::FilesystemRead];
/// Maximum runtime for archive listing.
pub const LIST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_LIST_STDOUT_BYTES: usize = 1024 * 1024;
const MAX_LIST_STDERR_BYTES: usize = 64 * 1024;

/// Registry identifier for reading one bounded range from an archive entry.
pub const READ_NAME: &str = "archive_read";
/// Catalog summary for bounded archive entry reads.
pub const READ_DESCRIPTION: &str =
    "Read a bounded byte range from one ZIP or TAR archive entry without extracting the archive";
/// Permission required to read an archive entry.
pub const READ_PERMISSIONS: &[Permission] = &[Permission::FilesystemRead];
/// Maximum runtime for one archive entry read.
pub const READ_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_ENTRY_RANGE_BYTES: usize = 64 * 1024;
const MAX_ENTRY_SCAN_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ZIP_DIRECTORY_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Deserialize)]
struct ListInput {
    archive: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadInput {
    archive: String,
    entry: String,
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    offset_bytes: Option<usize>,
    #[serde(default, deserialize_with = "super::deserialize_optional_usize")]
    limit_bytes: Option<usize>,
}

/// Lists bounded metadata for entries in a workspace archive.
///
/// # Errors
///
/// Returns [`ToolError`] for invalid paths or formats, unsupported archives,
/// extraction-tool failure, or I/O errors.
pub async fn list(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    let opts: ListInput = serde_json::from_value(input).map_err(|e| ToolError::InvalidInput {
        tool: LIST_NAME.to_string(),
        message: e.to_string(),
    })?;

    let archive = ctx.sandbox()?.resolve_existing(&opts.archive)?;
    let stdout = if archive
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        tokio::task::spawn_blocking(move || list_zip(&archive))
            .await
            .map_err(|e| ToolError::Execution(format!("ZIP worker failed: {e}")))?
            .map_err(|e| ToolError::Execution(format!("ZIP list failed: {e}")))?
    } else {
        let mut command = Command::new("tar");
        command.arg("-t").arg("-f").arg(&archive);
        let output = run_bounded_command(&mut command)
            .await
            .map_err(|e| ToolError::Execution(format!("archive list failed: {e}")))?;
        if !output.status.success() {
            return Err(ToolError::Execution(format!(
                "archive list failed: {}",
                String::from_utf8_lossy(&output.stderr)
            )));
        }
        if output.stdout.len() > MAX_LIST_STDOUT_BYTES {
            return Err(ToolError::Execution("archive listing exceeds 1 MiB".into()));
        }
        String::from_utf8_lossy(&output.stdout).into_owned()
    };

    Ok(ToolResult {
        output: stdout.clone(),
        structured: json!({
            "action": "list",
            "archive": opts.archive,
            "entries": stdout.lines().collect::<Vec<_>>()
        }),
    })
}

fn list_zip(path: &Path) -> io::Result<String> {
    validate_zip_directory(path)?;
    let mut archive = zip::ZipArchive::new(std::fs::File::open(path)?).map_err(io::Error::other)?;
    if archive.len() > MAX_ARCHIVE_ENTRIES {
        return Err(io::Error::other("archive contains too many entries"));
    }
    let mut result = String::new();
    for index in 0..archive.len() {
        let entry = archive.by_index(index).map_err(io::Error::other)?;
        let name = entry.name().map_err(io::Error::other)?;
        if name.chars().any(char::is_control) {
            return Err(io::Error::other(
                "archive entry contains control characters",
            ));
        }
        if result.len().saturating_add(name.len()).saturating_add(1) > MAX_LIST_STDOUT_BYTES {
            return Err(io::Error::other("archive listing exceeds 1 MiB"));
        }
        result.extend(name.chars());
        result.push('\n');
    }
    Ok(result)
}

/// Reads a byte range from one archive entry without extracting other entries.
///
/// ZIP, TAR, and gzip-compressed TAR archives are supported. Each call returns
/// at most 64 KiB and scans at most 64 MiB of uncompressed archive data.
///
/// # Errors
///
/// Returns [`ToolError`] for invalid paths, unsupported archives, missing
/// entries, scan limits, corrupt archive data, or I/O errors.
pub async fn read_entry(ctx: &ToolContext, input: Value) -> Result<ToolResult, ToolError> {
    use base64::Engine;

    let opts: ReadInput =
        serde_json::from_value(input).map_err(|error| ToolError::InvalidInput {
            tool: READ_NAME.to_string(),
            message: error.to_string(),
        })?;
    if opts.archive.trim().is_empty() || opts.entry.trim().is_empty() || opts.entry.len() > 4096 {
        return Err(ToolError::InvalidInput {
            tool: READ_NAME.into(),
            message: "archive and entry are required; entry must be at most 4096 bytes".into(),
        });
    }
    let offset = opts.offset_bytes.unwrap_or(0);
    let limit = opts
        .limit_bytes
        .unwrap_or(32 * 1024)
        .clamp(1, MAX_ENTRY_RANGE_BYTES);
    let range_end = offset
        .checked_add(limit)
        .ok_or_else(|| ToolError::InvalidInput {
            tool: READ_NAME.into(),
            message: "offset_bytes plus limit_bytes overflows".into(),
        })?;
    if range_end as u64 > MAX_ENTRY_SCAN_BYTES {
        return Err(ToolError::InvalidInput {
            tool: READ_NAME.into(),
            message: "requested range exceeds the 64 MiB scan budget; start from a smaller offset"
                .into(),
        });
    }

    let archive = ctx
        .sandbox()?
        .resolve_existing_for_tool(&opts.archive, READ_NAME)?;
    let archive_for_worker = archive.clone();
    let entry_name = opts.entry.clone();
    let range = tokio::task::spawn_blocking(move || {
        read_archive_entry(&archive_for_worker, &entry_name, offset, limit)
    })
    .await
    .map_err(|error| ToolError::Execution(format!("archive read worker failed: {error}")))?
    .map_err(|error| ToolError::Execution(format!("archive read failed: {error}")))?;

    let (content, encoding) = match std::str::from_utf8(&range.bytes) {
        Ok(text) => (text.to_owned(), "utf-8"),
        Err(_) => (
            base64::engine::general_purpose::STANDARD.encode(&range.bytes),
            "base64",
        ),
    };
    let next_offset = (offset as u64).saturating_add(range.bytes.len() as u64);
    let structured = json!({
        "archive": opts.archive,
        "entry": opts.entry,
        "entry_size_bytes": range.entry_size,
        "offset_bytes": offset,
        "returned_bytes": range.bytes.len(),
        "next_offset_bytes": next_offset,
        "truncated": next_offset < range.entry_size,
        "encoding": encoding,
        "content": content
    });
    Ok(ToolResult {
        output: structured.to_string(),
        structured,
    })
}

struct ArchiveEntryRange {
    bytes: Vec<u8>,
    entry_size: u64,
}

fn read_archive_entry(
    archive_path: &Path,
    entry_name: &str,
    offset: usize,
    limit: usize,
) -> io::Result<ArchiveEntryRange> {
    let name = archive_path
        .file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name.ends_with(".zip") {
        validate_zip_directory(archive_path)?;
        let file = std::fs::File::open(archive_path)?;
        let mut archive = zip::ZipArchive::new(file)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if archive.len() > MAX_ARCHIVE_ENTRIES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "archive contains too many entries",
            ));
        }
        let mut entry = archive
            .by_name(entry_name)
            .map_err(|error| io::Error::new(io::ErrorKind::NotFound, error))?;
        let entry_size = entry.size();
        read_entry_range(&mut entry, entry_size, offset, limit)
    } else if name.ends_with(".tar")
        || name.ends_with(".tar.gz")
        || name.ends_with(".tgz")
        || name.ends_with(".gz")
    {
        let file = std::fs::File::open(archive_path)?;
        let reader: Box<dyn Read> = if name.ends_with(".gz") || name.ends_with(".tgz") {
            Box::new(flate2::read::GzDecoder::new(file))
        } else {
            Box::new(file)
        };
        let mut archive = tar::Archive::new(reader);
        let mut scanned = 0_u64;
        for (index, entry) in archive.entries()?.enumerate() {
            if index >= MAX_ARCHIVE_ENTRIES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive contains too many entries",
                ));
            }
            let mut entry = entry?;
            let size = entry.size();
            let path = entry.path()?.to_string_lossy().replace('\\', "/");
            if path == entry_name {
                let remaining = size.saturating_sub(offset as u64);
                let requested_scan = (limit as u64).min(remaining);
                if scanned
                    .saturating_add(offset as u64)
                    .saturating_add(requested_scan)
                    > MAX_ENTRY_SCAN_BYTES
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "archive entry is beyond the 64 MiB scan budget",
                    ));
                }
                return read_entry_range(&mut entry, size, offset, limit);
            }
            scanned = scanned.saturating_add(size);
            if scanned > MAX_ENTRY_SCAN_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "archive entry is beyond the 64 MiB scan budget",
                ));
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "archive entry was not found",
        ))
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unsupported archive type; expected .zip, .tar, .tar.gz, or .tgz",
        ))
    }
}

fn validate_zip_directory(archive_path: &Path) -> io::Result<()> {
    const EOCD_SIGNATURE: &[u8; 4] = b"PK\x05\x06";
    const EOCD_FIXED_BYTES: usize = 22;
    const MAX_EOCD_SEARCH_BYTES: usize = EOCD_FIXED_BYTES + u16::MAX as usize;

    let mut file = std::fs::File::open(archive_path)?;
    let file_len = file.metadata()?.len();
    let tail_len = file_len.min(MAX_EOCD_SEARCH_BYTES as u64) as usize;
    if tail_len < EOCD_FIXED_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ZIP end-of-directory record is missing",
        ));
    }
    file.seek(SeekFrom::End(-(tail_len as i64)))?;
    let mut tail = vec![0; tail_len];
    file.read_exact(&mut tail)?;

    let eocd_index = tail
        .windows(4)
        .enumerate()
        .rev()
        .find_map(|(index, bytes)| {
            if bytes != EOCD_SIGNATURE || index + EOCD_FIXED_BYTES > tail.len() {
                return None;
            }
            let comment_len = u16::from_le_bytes([tail[index + 20], tail[index + 21]]) as usize;
            (index + EOCD_FIXED_BYTES + comment_len == tail.len()).then_some(index)
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "ZIP end-of-directory record is missing or malformed",
            )
        })?;
    let eocd_offset = file_len.saturating_sub(tail_len as u64) + eocd_index as u64;
    let record = &tail[eocd_index..];
    let disk_number = u16::from_le_bytes([record[4], record[5]]);
    let directory_disk = u16::from_le_bytes([record[6], record[7]]);
    let disk_entries = u16::from_le_bytes([record[8], record[9]]);
    let total_entries = u16::from_le_bytes([record[10], record[11]]);
    let directory_size = u32::from_le_bytes([record[12], record[13], record[14], record[15]]);
    let directory_offset = u32::from_le_bytes([record[16], record[17], record[18], record[19]]);

    if disk_number != 0 || directory_disk != 0 || disk_entries != total_entries {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "multi-disk ZIP archives are not supported",
        ));
    }
    if total_entries == u16::MAX || directory_size == u32::MAX || directory_offset == u32::MAX {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ZIP64 directory metadata exceeds the bounded reader format",
        ));
    }
    if total_entries as usize > MAX_ARCHIVE_ENTRIES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "archive contains too many entries",
        ));
    }
    if directory_size as u64 > MAX_ZIP_DIRECTORY_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ZIP central directory exceeds 8 MiB",
        ));
    }
    if (directory_offset as u64).saturating_add(directory_size as u64) > eocd_offset {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ZIP central directory is outside the archive bounds",
        ));
    }
    Ok(())
}

fn read_entry_range(
    reader: &mut impl Read,
    entry_size: u64,
    offset: usize,
    limit: usize,
) -> io::Result<ArchiveEntryRange> {
    if offset as u64 > entry_size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "offset_bytes is past the end of the archive entry",
        ));
    }
    if offset > 0 {
        let skipped = io::copy(&mut reader.by_ref().take(offset as u64), &mut io::sink())?;
        if skipped != offset as u64 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "archive entry ended before offset_bytes",
            ));
        }
    }
    let available = entry_size.saturating_sub(offset as u64).min(limit as u64) as usize;
    let mut bytes = vec![0; available];
    let mut filled = 0;
    while filled < bytes.len() {
        let read = reader.read(&mut bytes[filled..])?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    bytes.truncate(filled);
    Ok(ArchiveEntryRange { bytes, entry_size })
}

struct BoundedCommandOutput {
    status: std::process::ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

async fn run_bounded_command(command: &mut Command) -> io::Result<BoundedCommandOutput> {
    command
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let _process_guard =
        crate::execution_policy_profiles::ProcessGuard::attach_process_tree(&mut child)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("archive command stdout unavailable"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("archive command stderr unavailable"))?;
    let mut stdout_reader = tokio::io::BufReader::new(stdout);
    let mut stderr_reader = tokio::io::BufReader::new(stderr);
    let stdout = read_bounded(&mut stdout_reader, MAX_LIST_STDOUT_BYTES);
    let stderr = read_bounded(&mut stderr_reader, MAX_LIST_STDERR_BYTES);
    let status = child.wait();
    let (stdout, stderr, status) = tokio::join!(stdout, stderr, status);
    Ok(BoundedCommandOutput {
        status: status?,
        stdout: stdout?,
        stderr: stderr?,
    })
}

async fn read_bounded<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
    limit: usize,
) -> io::Result<Vec<u8>> {
    let mut output = Vec::with_capacity(limit.min(16 * 1024));
    let mut chunk = [0_u8; 16 * 1024];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        if output.len() <= limit {
            output.extend_from_slice(&chunk[..read.min(limit + 1 - output.len())]);
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs as std_fs;
    use tempfile::tempdir;
    use uuid::Uuid;

    #[tokio::test]
    async fn archive_create_and_extract_works() {
        let dir = tempdir().expect("tempdir");
        let src = dir.path().join("source.txt");
        std_fs::write(&src, "test content").expect("write");

        let ctx = ToolContext {
            workspace_root: dir.path().to_path_buf(),
            task_id: Uuid::nil(),
            session_id: None,
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 1,
            self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
                crate::tools::self_development::TestGate::default(),
            )),
        };

        let archive_path = "test.tar.gz";
        let result = create(
            &ctx,
            json!({
                "source": "source.txt",
                "destination": archive_path,
                "format": "tar.gz"
            }),
        )
        .await;

        assert!(result.is_ok(), "archive create failed");
        assert!(dir.path().join(archive_path).exists());
    }

    #[test]
    fn native_zip_creates_and_lists_without_external_programs() {
        let dir = tempdir().expect("tempdir");
        let source = dir.path().join("source");
        std_fs::create_dir(&source).expect("source");
        std_fs::write(source.join("entry.txt"), "hello").expect("write");
        let destination = dir.path().join("native.zip");
        let token = tokio_util::sync::CancellationToken::new();
        create_zip(
            &source.canonicalize().expect("source"),
            &destination,
            &token,
        )
        .expect("native ZIP");
        assert!(list_zip(&destination)
            .expect("list")
            .contains("source/entry.txt"));
        let previous = std_fs::read(&destination).expect("read");
        assert!(create_zip(
            &source.canonicalize().expect("source"),
            &destination,
            &token
        )
        .is_err());
        assert_eq!(std_fs::read(&destination).expect("unchanged"), previous);
        token.cancel();
        let other = dir.path().join("cancelled.zip");
        assert!(create_zip(&source.canonicalize().expect("source"), &other, &token).is_err());
        assert!(!other.exists());
    }

    #[test]
    fn archive_extraction_budget_is_bounded() {
        let mut total = 0;
        assert!(reserve_extraction(&mut total, MAX_EXTRACTED_BYTES).is_ok());
        assert!(reserve_extraction(&mut total, 1).is_err());
    }

    #[test]
    fn verified_archive_rejects_digest_mismatch_before_extracting() {
        let dir = tempdir().expect("tempdir");
        let archive_path = dir.path().join("package.zip");
        std_fs::write(&archive_path, b"not the pinned package").expect("write archive");
        let destination = dir.path().join("tools");
        let error = extract_verified_zip(&archive_path, &destination, &"0".repeat(64), 22)
            .expect_err("digest mismatch must fail");
        assert!(error.to_string().contains("digest mismatch"));
        assert!(!destination.exists());
    }

    #[test]
    fn verified_archive_rejects_traversal_and_removes_staging_directory() {
        let dir = tempdir().expect("tempdir");
        let archive_path = dir.path().join("unsafe.zip");
        let file = std_fs::File::create(&archive_path).expect("archive");
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file("../escaped.txt", zip::write::SimpleFileOptions::default())
            .expect("entry");
        std::io::Write::write_all(&mut writer, b"must not extract").expect("content");
        writer.finish().expect("finish");
        let bytes = std_fs::read(&archive_path).expect("read archive");
        use sha2::Digest;
        let digest = hex::encode(sha2::Sha256::digest(&bytes));
        let destination = dir.path().join("tools");
        let error = extract_verified_zip(&archive_path, &destination, &digest, bytes.len() as u64)
            .expect_err("unsafe archive must be rejected");
        assert!(error.to_string().contains("escapes destination"));
        assert!(!destination.exists());
        assert!(!dir.path().join("escaped.txt").exists());
    }

    #[tokio::test]
    async fn archive_listing_reader_keeps_output_bounded() {
        let (mut writer, mut reader) = tokio::io::duplex(64);
        let payload = vec![b'x'; MAX_LIST_STDOUT_BYTES + 1_024];
        let writer_task = tokio::spawn(async move {
            tokio::io::AsyncWriteExt::write_all(&mut writer, &payload)
                .await
                .unwrap();
            tokio::io::AsyncWriteExt::shutdown(&mut writer)
                .await
                .unwrap();
        });
        let output = read_bounded(&mut reader, MAX_LIST_STDOUT_BYTES)
            .await
            .unwrap();
        writer_task.await.unwrap();
        assert_eq!(output.len(), MAX_LIST_STDOUT_BYTES + 1);
    }

    #[test]
    fn archive_entry_reader_returns_only_the_requested_zip_range() {
        let dir = tempdir().expect("tempdir");
        let archive_path = dir.path().join("large.zip");
        let file = std_fs::File::create(&archive_path).expect("archive");
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file("docs/readme.txt", zip::write::SimpleFileOptions::default())
            .expect("entry");
        std::io::Write::write_all(&mut writer, b"hello from a large archive")
            .expect("entry content");
        writer.finish().expect("finish archive");

        let range = read_archive_entry(&archive_path, "docs/readme.txt", 6, 4)
            .expect("selected entry range should be readable");
        assert_eq!(range.entry_size, 26);
        assert_eq!(range.bytes, b"from");
    }

    #[test]
    fn archive_entry_reader_reads_gzip_tar_without_extracting() {
        use flate2::{write::GzEncoder, Compression};

        let dir = tempdir().expect("tempdir");
        let archive_path = dir.path().join("bundle.tar.gz");
        let file = std_fs::File::create(&archive_path).expect("archive");
        let encoder = GzEncoder::new(file, Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let content = b"stream the chosen tar entry";
        let mut header = tar::Header::new_gnu();
        header.set_path("src/readme.txt").expect("entry path");
        header.set_size(content.len() as u64);
        header.set_cksum();
        builder
            .append(&header, std::io::Cursor::new(content))
            .expect("entry");
        builder
            .into_inner()
            .expect("tar finish")
            .finish()
            .expect("gzip finish");

        let range = read_archive_entry(&archive_path, "src/readme.txt", 7, 6)
            .expect("selected gzip tar entry range should be readable");
        assert_eq!(range.bytes, b"the ch");
    }

    #[tokio::test]
    async fn archive_extract_rejects_zip_traversal() {
        let dir = tempdir().expect("tempdir");
        let archive_path = dir.path().join("unsafe.zip");
        let file = std_fs::File::create(&archive_path).expect("archive");
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file("../escaped.txt", zip::write::SimpleFileOptions::default())
            .expect("entry");
        std::io::Write::write_all(&mut writer, b"must not extract").expect("content");
        writer.finish().expect("finish");

        let ctx = ToolContext {
            workspace_root: dir.path().to_path_buf(),
            task_id: Uuid::nil(),
            session_id: None,
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 1,
            self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
                crate::tools::self_development::TestGate::default(),
            )),
        };
        let error = extract(&ctx, json!({"archive": "unsafe.zip", "destination": "out"}))
            .await
            .expect_err("unsafe archive must be rejected");
        assert!(error.to_string().contains("escapes destination"));
        assert!(!dir.path().join("escaped.txt").exists());
    }

    #[tokio::test]
    async fn archive_extract_rejects_tar_traversal() {
        let dir = tempdir().expect("tempdir");
        let archive_path = dir.path().join("unsafe.tar");
        let file = std_fs::File::create(&archive_path).expect("archive");
        let mut builder = tar::Builder::new(file);
        let mut header = tar::Header::new_gnu();
        let content = b"must not extract";
        header.set_path("placeholder.txt").expect("path");
        header.as_mut_bytes()[..16].copy_from_slice(b"../escaped.txt\0\0");
        header.set_size(content.len() as u64);
        header.set_cksum();
        builder
            .append(&header, std::io::Cursor::new(content))
            .expect("entry");
        builder.finish().expect("finish");

        let ctx = ToolContext {
            workspace_root: dir.path().to_path_buf(),
            task_id: Uuid::nil(),
            session_id: None,
            progress_tx: None,
            eva_workspace_root: None,
            self_development_profile: None,
            agent_depth: 1,
            self_development_test_gate: std::sync::Arc::new(tokio::sync::Mutex::new(
                crate::tools::self_development::TestGate::default(),
            )),
        };
        let error = extract(&ctx, json!({"archive": "unsafe.tar", "destination": "out"}))
            .await
            .expect_err("unsafe archive must be rejected");
        assert!(error.to_string().contains("escapes destination"));
        assert!(!dir.path().join("escaped.txt").exists());
    }

    #[tokio::test]
    async fn archive_bounded_command_timeout_kills_child() {
        crate::tools::assert_timeout_terminates_child(|mut cmd| async move {
            run_bounded_command(&mut cmd).await
        })
        .await;
    }
}
