use serde::Serialize;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const TEXT_EXTENSIONS: &[&str] = &[
    "cs", "json", "md", "proto", "ps1", "rs", "toml", "txt", "xaml", "yaml", "yml",
];
const IGNORED_DIRECTORIES: &[&str] = &[
    ".git",
    ".evohime",
    ".evohime-native",
    ".launcher-logs",
    "artifacts",
    "bin",
    "build",
    "dist",
    "node_modules",
    "obj",
    "target",
];
/// Maximum number of directory entries returned by one listing.
pub const MAX_LIST_ENTRIES: usize = 200;
/// Maximum bytes accepted when reading one workspace text file.
pub const MAX_READ_BYTES: usize = 512 * 1024;

/// Metadata and content digest for one file included in a workspace manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManifestEntry {
    /// Workspace-relative normalized file path.
    pub relative_path: String,
    /// Number of content bytes captured for this file.
    pub bytes: usize,
    /// Stable digest of the captured file bytes.
    pub content_hash: String,
}

/// Bounded manifest of eligible text files in a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceManifest {
    /// Files included in deterministic path order.
    pub entries: Vec<ManifestEntry>,
    /// Digest of the canonical entry list.
    pub workspace_hash: String,
    /// Total captured content size in bytes.
    pub total_bytes: usize,
}

/// Task, reference, and skill inputs used to assemble model context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextInput<'a> {
    /// Short task title.
    pub title: &'a str,
    /// Longer task description.
    pub description: &'a str,
    /// Conditions that define acceptable task completion.
    pub acceptance_criteria: &'a str,
    /// Work explicitly excluded from the task.
    pub non_goals: &'a str,
    /// Workspace references rendered after task and skill sections.
    pub references: &'a [String],
    /// Context contributed by installed skills, as `(skill_name, content)`
    /// pairs. Assembly never trusts caller-supplied order: entries are
    /// always sorted by `skill_name` before being rendered into a single
    /// "Skill context" section at a fixed position in the output (after
    /// non-goals, before workspace references). This guarantees two runs
    /// with the same skill set produce byte-identical context regardless
    /// of registry iteration order or which skill matched first, and that
    /// no skill can push its content earlier/later relative to task fields
    /// by controlling insertion order.
    pub skill_context: &'a [(String, String)],
}

/// One bounded entry returned by workspace directory listing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceEntry {
    /// Entry name within its parent directory.
    pub name: String,
    /// Normalized path relative to the selected workspace root.
    pub relative_path: String,
    /// Whether the entry is a directory.
    pub directory: bool,
    /// File size when the entry is a regular file.
    pub bytes: Option<usize>,
}

/// Result of a workspace directory listing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceListing {
    /// Normalized relative path that was listed.
    pub path: String,
    /// Sorted entries returned for the directory.
    pub entries: Vec<WorkspaceEntry>,
    /// Whether additional entries were omitted to honor the requested limit.
    pub truncated: bool,
}

/// Lists eligible immediate children of a workspace-relative directory.
///
/// Rejects paths that escape the canonical workspace root and limits the
/// result to `max_entries` (at most [`MAX_LIST_ENTRIES`]).
pub fn list_directory(
    root: impl AsRef<Path>,
    relative_path: &str,
    max_entries: usize,
) -> std::io::Result<WorkspaceListing> {
    if max_entries == 0 || max_entries > MAX_LIST_ENTRIES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("workspace listing limit must be between 1 and {MAX_LIST_ENTRIES}"),
        ));
    }
    let root = root.as_ref().canonicalize()?;
    let directory = resolve_inside(&root, relative_path)?;
    if !directory.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "workspace path is not a directory",
        ));
    }

    let mut entries: Vec<WorkspaceEntry> = fs::read_dir(&directory)?
        .map(|entry| {
            let entry = entry?;
            if is_ignored_directory(&entry) {
                return Ok(None);
            }
            let path = entry.path();
            let metadata = entry.metadata()?;
            let relative_path = path
                .strip_prefix(&root)
                .map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "workspace entry escaped root",
                    )
                })?
                .to_string_lossy()
                .replace('\\', "/");
            Ok(Some(WorkspaceEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                relative_path,
                directory: metadata.is_dir(),
                bytes: metadata.is_file().then_some(metadata.len() as usize),
            }))
        })
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect();
    entries.sort_by_cached_key(|entry| (!entry.directory, entry.name.to_ascii_lowercase()));
    let truncated = entries.len() > max_entries;
    entries.truncate(max_entries);

    Ok(WorkspaceListing {
        path: normalize_relative_path(relative_path),
        entries,
        truncated,
    })
}

/// Reads a UTF-8 text file beneath a workspace root, enforcing a byte limit.
///
/// Returns `InvalidInput` for non-files or invalid limits, `PermissionDenied`
/// when a path escapes the workspace, and `InvalidData` for oversized or
/// non-UTF-8 content.
pub fn read_text_file(
    root: impl AsRef<Path>,
    relative_path: &str,
    max_bytes: usize,
) -> std::io::Result<String> {
    if max_bytes == 0 || max_bytes > MAX_READ_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("workspace read limit must be between 1 and {MAX_READ_BYTES}"),
        ));
    }
    let root = root.as_ref().canonicalize()?;
    let path = resolve_inside(&root, relative_path)?;
    if !path.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "workspace path is not a file",
        ));
    }
    let content = read_bounded_bytes(&path, max_bytes)?;
    String::from_utf8(content)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error.utf8_error()))
}

fn read_bounded_bytes(path: &Path, limit: usize) -> std::io::Result<Vec<u8>> {
    if fs::metadata(path)?.len() > limit as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "workspace file exceeds the read limit",
        ));
    }
    let file = fs::File::open(path)?;
    let mut content = Vec::with_capacity(limit.min(16 * 1024));
    file.take((limit + 1) as u64).read_to_end(&mut content)?;
    if content.len() > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "workspace file exceeds the read limit",
        ));
    }
    Ok(content)
}

fn resolve_inside(root: &Path, relative_path: &str) -> std::io::Result<PathBuf> {
    let candidate = root.join(relative_path);
    let resolved = candidate.canonicalize()?;
    if resolved.starts_with(root) {
        Ok(resolved)
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "workspace path escapes the selected workspace",
        ))
    }
}

/// Narrow user-clicked source preview paths; not a new filesystem permission.
pub(crate) fn valid_source_reference(path: &str) -> bool {
    if path.is_empty() || path.len() > 900 || path.starts_with('/') || path.contains('\\') {
        return false;
    }
    let parts: Vec<_> = path.split('/').collect();
    if parts.iter().any(|part| {
        let lower = part.to_lowercase();
        let base = lower.split('.').next().unwrap_or_default();
        part.is_empty()
            || part.starts_with('.')
            || part.ends_with('.')
            || part.trim() != *part
            || !part
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | ' '))
            || ["con", "prn", "aux", "nul"].contains(&base)
            || (base.len() == 4
                && (base.starts_with("com") || base.starts_with("lpt"))
                && matches!(base.as_bytes()[3], b'1'..=b'9'))
            || [
                "secret",
                "credential",
                "password",
                "token",
                "private-key",
                "private_key",
                "privatekey",
                "api-key",
                "api_key",
                "apikey",
                "keystore",
            ]
            .iter()
            .any(|value| lower.contains(*value))
    }) {
        return false;
    }
    if [
        "uploads",
        "outputs",
        "scratch",
        "workspace",
        "node_modules",
        "target",
    ]
    .contains(&parts[0].to_ascii_lowercase().as_str())
    {
        return false;
    }
    let extension = parts
        .last()
        .and_then(|part| part.rsplit_once('.'))
        .map(|(_, ext)| ext.to_ascii_lowercase());
    extension.is_some_and(|ext| {
        [
            "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "java", "kt", "c", "h",
            "cpp", "hpp", "cs", "swift", "wgsl", "glsl", "css", "scss", "html", "md", "mdx", "txt",
            "sql",
        ]
        .contains(&ext.as_str())
    })
}

/// Refuse obvious embedded credentials rather than rendering a partial key.
pub(crate) fn source_preview_contains_secret(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("-----begin") && lower.contains("private key-----") {
        return true;
    }
    text.split(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '\\' | '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';'
            )
    })
    .any(|token| {
        let value = token.trim_matches(|c: char| {
            !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '/' | '+' | '=')
        });
        let lower = value.to_ascii_lowercase();
        [
            "sk-",
            "ghp_",
            "gho_",
            "github_pat_",
            "aiza",
            "xoxb-",
            "xoxp-",
        ]
        .iter()
        .any(|prefix| lower.starts_with(*prefix) && value.len() >= 24)
    })
}

fn normalize_relative_path(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    if normalized.is_empty() {
        ".".to_string()
    } else {
        normalized
    }
}

fn is_ignored_directory(entry: &fs::DirEntry) -> bool {
    entry
        .file_type()
        .map(|kind| {
            kind.is_dir()
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| IGNORED_DIRECTORIES.contains(&name))
        })
        .unwrap_or(false)
}

/// Builds a deterministic manifest bounded by file count and total content bytes.
///
/// Symlinks, ignored directories, binaries, and unsupported file extensions
/// are excluded. Files are sorted by path before computing the workspace digest.
pub fn build_manifest(
    root: impl AsRef<Path>,
    max_files: usize,
    max_bytes: usize,
) -> std::io::Result<WorkspaceManifest> {
    let root = root.as_ref().canonicalize()?;
    let mut paths = Vec::new();
    collect_paths(&root, &mut paths)?;
    paths.sort();
    let mut entries = Vec::new();
    let mut total_bytes: usize = 0;
    for path in paths.into_iter().take(max_files) {
        let remaining = max_bytes.saturating_sub(total_bytes);
        let content = match read_bounded_bytes(&path, remaining) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => break,
            Err(error) => return Err(error),
        };
        let relative_path = path
            .strip_prefix(&root)
            .map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "manifest path escaped root",
                )
            })?
            .to_string_lossy()
            .replace('\\', "/");
        total_bytes += content.len();
        entries.push(ManifestEntry {
            relative_path,
            bytes: content.len(),
            content_hash: content_hash(&content),
        });
    }
    let canonical = entries
        .iter()
        .map(|entry| {
            format!(
                "{}:{}:{}\n",
                entry.relative_path, entry.bytes, entry.content_hash
            )
        })
        .collect::<String>();
    Ok(WorkspaceManifest {
        entries,
        workspace_hash: content_hash(canonical.as_bytes()),
        total_bytes,
    })
}

/// Renders task, skill, and workspace reference sections within a character budget.
///
/// Skill entries are sorted by name so output does not depend on caller order.
/// Later sections are truncated when the budget is exhausted.
///
/// # Example
///
/// ```
/// use evohime_core::workspace::{assemble_context, ContextInput};
///
/// let references = vec!["src/lib.rs".to_string()];
/// let context = assemble_context(ContextInput {
///     title: "Review API",
///     description: "Check the public Rust surface.",
///     acceptance_criteria: "All exported items are documented.",
///     non_goals: "Do not change runtime behavior.",
///     references: &references,
///     skill_context: &[],
/// }, 2_000);
/// assert!(context.starts_with("## Task\nReview API"));
/// ```
pub fn assemble_context(input: ContextInput<'_>, max_chars: usize) -> String {
    let mut sections = vec![
        ("Task", input.title),
        ("Description", input.description),
        ("Acceptance criteria", input.acceptance_criteria),
        ("Non-goals", input.non_goals),
    ];
    // Deterministic, caller-order-independent rendering: sort by skill
    // name so registry/matcher iteration order can never change output.
    let mut skill_entries = input.skill_context.to_vec();
    skill_entries.sort_by(|a, b| a.0.cmp(&b.0));
    let skill_context = skill_entries
        .iter()
        .map(|(name, content)| format!("### {name}\n{}", content.trim()))
        .collect::<Vec<_>>()
        .join("\n\n");
    let references = input.references.join("\n");
    sections.push(("Skill context", &skill_context));
    sections.push(("Workspace references", &references));
    let mut output = String::new();
    for (label, value) in sections {
        if value.trim().is_empty() {
            continue;
        }
        let section = format!("## {label}\n{}\n\n", value.trim());
        if output.len() + section.len() > max_chars {
            let remaining = max_chars.saturating_sub(output.len());
            output.push_str(&section.chars().take(remaining).collect::<String>());
            break;
        }
        output.push_str(&section);
    }
    output
}

/// Walks the workspace tree for manifest purposes.
///
/// Symlinks and Windows reparse points are never followed: their manifest
/// entries would silently alias content outside the intended workspace
/// scope. `fs::symlink_metadata` (unlike `fs::metadata`/`Path::is_dir`) does
/// not dereference the link, so a symlinked directory is detected here and
/// skipped rather than traversed, and a symlinked file is skipped rather
/// than hashed. Untracked files (extensions outside `TEXT_EXTENSIONS`) and
/// binaries are excluded from the manifest by default, matching the same
/// "don't silently include what wasn't asked for" policy.
fn collect_paths(root: &Path, paths: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        let symlink_metadata = fs::symlink_metadata(&path)?;
        if symlink_metadata.file_type().is_symlink() {
            // Never follow: a symlink/reparse point could point outside the
            // workspace root. Explicitly excluded, not silently resolved.
            continue;
        }
        if symlink_metadata.is_dir() {
            if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| IGNORED_DIRECTORIES.contains(&name))
            {
                continue;
            }
            collect_paths(&path, paths)?;
        } else if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| TEXT_EXTENSIONS.contains(&ext))
        {
            paths.push(path);
        }
    }
    Ok(())
}

/// Computes the module's stable 64-bit non-cryptographic digest for content keys.
///
/// This FNV-1a digest is intended for deterministic local change detection, not
/// for authenticity, signatures, or adversarial integrity verification.
pub fn content_hash(bytes: &[u8]) -> String {
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::{
        assemble_context, build_manifest, list_directory, read_text_file, ContextInput,
        MAX_LIST_ENTRIES, MAX_READ_BYTES,
    };
    use std::{fs, path::PathBuf};

    fn temp_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("evohime-workspace-{name}-{}", std::process::id()))
    }

    #[test]
    fn manifest_is_deterministic_and_ignores_build_directories() {
        let root = temp_root("manifest");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join("main.rs"), "fn main() {}\n").unwrap();
        fs::write(root.join("ignored.bin"), [1, 2, 3]).unwrap();
        fs::write(root.join("target/generated.rs"), "generated").unwrap();
        let first = build_manifest(&root, 10, 1000).unwrap();
        let second = build_manifest(&root, 10, 1000).unwrap();
        assert_eq!(first, second);
        assert_eq!(first.entries.len(), 1);
        assert_eq!(first.entries[0].relative_path, "main.rs");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn manifest_respects_file_and_byte_bounds() {
        let root = temp_root("bounds");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a.txt"), "12345").unwrap();
        fs::write(root.join("b.txt"), "67890").unwrap();
        let manifest = build_manifest(&root, 1, 6).unwrap();
        assert_eq!(manifest.entries.len(), 1);
        assert_eq!(manifest.total_bytes, 5);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn manifest_does_not_fully_buffer_a_file_over_remaining_budget() {
        let root = temp_root("manifest-physical-bound");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("large.txt"), vec![b'x'; MAX_READ_BYTES + 1]).unwrap();

        let manifest = build_manifest(&root, 1, MAX_READ_BYTES).unwrap();
        assert!(manifest.entries.is_empty());
        assert_eq!(manifest.total_bytes, 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn context_assembler_is_bounded_and_contains_task_sections() {
        let references = vec!["src/main.rs".into()];
        let context = assemble_context(
            ContextInput {
                title: "Implement feature",
                description: "A bounded context",
                acceptance_criteria: "Tests pass",
                non_goals: "No network",
                references: &references,
                skill_context: &[],
            },
            80,
        );
        assert!(context.len() <= 80);
        assert!(context.contains("## Task"));
    }

    #[test]
    fn skill_context_is_ordered_deterministically_regardless_of_input_order() {
        let references: Vec<String> = Vec::new();
        let base = |skill_context: &[(String, String)]| {
            assemble_context(
                ContextInput {
                    title: "Implement feature",
                    description: "A bounded context",
                    acceptance_criteria: "Tests pass",
                    non_goals: "No network",
                    references: &references,
                    skill_context,
                },
                4_096,
            )
        };
        let forward = vec![
            ("zeta".to_string(), "zeta content".to_string()),
            ("alpha".to_string(), "alpha content".to_string()),
        ];
        let reversed = vec![
            ("alpha".to_string(), "alpha content".to_string()),
            ("zeta".to_string(), "zeta content".to_string()),
        ];
        let first = base(&forward);
        let second = base(&reversed);
        assert_eq!(
            first, second,
            "skill context order must not depend on caller-supplied insertion order"
        );
        assert!(first.contains("## Skill context"));
        let alpha_pos = first.find("### alpha").unwrap();
        let zeta_pos = first.find("### zeta").unwrap();
        let skill_pos = first.find("## Skill context").unwrap();
        let refs_pos = first.find("## Workspace references");
        assert!(alpha_pos < zeta_pos, "entries must be sorted by skill name");
        assert!(
            skill_pos > first.find("## Non-goals").unwrap(),
            "skill context is fixed after non-goals"
        );
        if let Some(refs_pos) = refs_pos {
            assert!(
                skill_pos < refs_pos,
                "skill context is fixed before workspace references"
            );
        }
    }

    #[test]
    fn context_assembly_is_deterministic_across_repeated_runs_with_same_inputs() {
        let references = vec!["src/main.rs".into(), "src/lib.rs".into()];
        let skills = vec![
            ("reviewer".to_string(), "Review the diff".to_string()),
            ("planner".to_string(), "Plan the next step".to_string()),
        ];
        let make = || {
            assemble_context(
                ContextInput {
                    title: "Implement feature",
                    description: "A bounded context",
                    acceptance_criteria: "Tests pass",
                    non_goals: "No network",
                    references: &references,
                    skill_context: &skills,
                },
                4_096,
            )
        };
        assert_eq!(make(), make());
    }

    #[test]
    fn lists_directories_before_files_and_ignores_build_output() {
        let root = temp_root("listing");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::create_dir_all(root.join(".evohime-native")).unwrap();
        fs::write(root.join("README.md"), "readme").unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();

        let listing = list_directory(&root, ".", 20).unwrap();

        assert_eq!(listing.path, ".");
        assert_eq!(
            listing
                .entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["src", "README.md"]
        );
        assert!(!listing.truncated);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn listing_reports_truncation_and_rejects_escape() {
        let root = temp_root("listing-bounds");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a.txt"), "a").unwrap();
        fs::write(root.join("b.txt"), "b").unwrap();

        let listing = list_directory(&root, ".", 1).unwrap();
        assert_eq!(listing.entries.len(), 1);
        assert!(listing.truncated);
        assert!(list_directory(&root, ".", MAX_LIST_ENTRIES + 1).is_err());
        assert!(list_directory(&root, "..", 10).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reads_bounded_utf8_file_and_rejects_binary_or_oversized_input() {
        let root = temp_root("read");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("note.txt"), "hello\nworld").unwrap();
        fs::write(root.join("binary.dat"), [0, 159, 146, 150]).unwrap();

        assert_eq!(
            read_text_file(&root, "note.txt", 100).unwrap(),
            "hello\nworld"
        );
        assert!(read_text_file(&root, "note.txt", 5).is_err());
        assert!(read_text_file(&root, "note.txt", MAX_READ_BYTES + 1).is_err());
        assert!(read_text_file(&root, "binary.dat", 100).is_err());
        assert!(read_text_file(&root, "../note.txt", 100).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_physically_oversized_file_before_full_read() {
        let root = temp_root("read-physical-bound");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("large.txt"), vec![b'x'; MAX_READ_BYTES + 1]).unwrap();

        assert!(read_text_file(&root, "large.txt", MAX_READ_BYTES).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod source_reference_tests {
    use super::{source_preview_contains_secret, valid_source_reference};
    #[test]
    fn source_reference_rejects_sensitive_and_escaping_paths() {
        assert!(source_preview_contains_secret(
            "-----BEGIN PRIVATE KEY-----"
        ));
        assert!(source_preview_contains_secret(&format!(
            "ghp_{}",
            "x".repeat(32)
        )));
        assert!(!source_preview_contains_secret("fn main() {}"));
        assert!(valid_source_reference("crates/core/src/main.rs"));
        assert!(valid_source_reference("README.md"));
        for path in [
            "../main.rs",
            "src/../main.rs",
            "C:/main.rs",
            "/tmp/main.rs",
            "uploads/file.txt",
            "src/.env",
            "src/private_key.txt",
            "src/credentials.md",
            "CON.txt",
            "src//main.rs",
            "src/file.rs:3",
            "src\\main.rs",
        ] {
            assert!(!valid_source_reference(path), "{path}");
        }
    }
}
