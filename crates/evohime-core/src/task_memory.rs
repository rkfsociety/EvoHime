use crate::paths::get_data_directory;
use crate::sha256_hex;
use evohime_local_storage::domains::memory::{
    MemoryPrivacy, MemoryRecord, MemoryRecordInput, MemoryScope,
};
use evohime_local_storage::ToolMetricRecord;
use rusqlite::{Connection, OpenFlags};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const LESSON_TTL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
const MAX_HIVE_SURVEY_SUMMARY_CHARS: usize = 6_000;

/// Derives a stable memory scope ID from a workspace path.
///
/// Path separators and letter case are normalized before hashing so equivalent
/// Windows path spellings share one scope.
///
/// ```
/// use std::path::Path;
/// use evohime_core::task_memory::workspace_scope_id;
/// assert_eq!(
///     workspace_scope_id(Path::new("C:\\work\\Repo")),
///     workspace_scope_id(Path::new("c:/work/repo/")),
/// );
/// ```
pub fn workspace_scope_id(workspace_root: &Path) -> String {
    let normalized = workspace_root
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase();
    format!("workspace-{}", sha256_hex(normalized.as_bytes()))
}

/// Derives the memory scope ID for a task in a given execution world.
///
/// Hive and ordinary chats are separate worlds: even when both work in the
/// same directory, their memory records live in different scopes. Chat tasks
/// keep the plain [`workspace_scope_id`], so existing records stay readable.
pub fn task_memory_scope_id(workspace_root: &Path, hive: bool) -> String {
    let base = workspace_scope_id(workspace_root);
    if hive {
        format!("hive-{}", sha256_hex(base.as_bytes()))
    } else {
        base
    }
}

/// Derive a deterministic scope ID from workspace root path string.
/// Used to isolate memory entries between different projects.
/// Handles case-insensitivity and path separator normalization.
///
/// Returns the 64-character lowercase hexadecimal SHA-256 digest.
pub fn project_scope_id(workspace_root: &str) -> String {
    // 1. Нормализировать путь: привести к lowercase, заменить \\ на /
    let normalized = workspace_root.to_lowercase().replace('\\', "/");

    // 2. Вычислить SHA-256 от нормализованного пути
    sha256_hex(normalized.as_bytes())
}

/// Builds a private memory lesson from tool failures in a completed task.
///
/// Returns `None` when no metric contains a failure class. The lesson groups
/// unique tool names and failure kinds, and is scoped to the supplied project
/// root so tool recovery lessons are shared across chats and Hive runs.
pub fn build_lesson(
    task_id: &str,
    workspace_root: &Path,
    _hive: bool,
    metrics: &[ToolMetricRecord],
) -> Option<MemoryRecord> {
    let failures = metrics
        .iter()
        .filter_map(|metric| metric.failure_kind.as_deref())
        .collect::<Vec<_>>();
    if failures.is_empty() {
        return None;
    }
    let mut failure_names = failures.to_vec();
    failure_names.sort_unstable();
    failure_names.dedup();
    let mut tools = metrics
        .iter()
        .map(|metric| metric.tool_name.as_str())
        .collect::<Vec<_>>();
    tools.sort_unstable();
    tools.dedup();
    let lesson_key =
        sha256_hex(format!("{}|{}", tools.join(","), failure_names.join(",")).as_bytes());
    let now = now_millis();
    let content = format!(
        "Инструменты: {}. Классы провалов: {}. Повторяй только после проверки аргументов и фактического состояния workspace.",
        tools.join(", "),
        failure_names.join(", "),
    );
    let mut record = MemoryRecord::new(MemoryRecordInput {
        id: format!("lesson-{task_id}-{lesson_key}"),
        scope: MemoryScope::Project,
        scope_id: workspace_scope_id(workspace_root),
        title: "Подтверждённый урок восстановления инструмента".to_owned(),
        content,
        provenance: format!("task:{task_id}"),
        privacy: MemoryPrivacy::Private,
        created_at: now.to_string(),
        expires_at: Some((now + LESSON_TTL_MS).to_string()),
    })
    .ok()?;
    record.lesson_key = Some(lesson_key);
    Some(record)
}

/// Returns the current Unix time in milliseconds, saturating to `u64::MAX`.
pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

fn normalize_survey_workspace_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw
        .strip_prefix("\\\\?\\")
        .unwrap_or(raw.as_ref())
        .replace('\\', "/");
    let without_trailing = trimmed.trim_end_matches('/');
    if without_trailing.is_empty() && trimmed.starts_with('/') {
        "/".to_owned()
    } else {
        without_trailing.to_lowercase()
    }
}

fn truncate_survey_summary(summary: &str) -> Option<String> {
    let trimmed = summary.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut chars = trimmed.char_indices();
    if let Some((byte_idx, _)) = chars.nth(MAX_HIVE_SURVEY_SUMMARY_CHARS) {
        let prefix = trimmed[..byte_idx].trim_end();
        Some(format!("{prefix}\n... (сокращено)"))
    } else {
        Some(trimmed.to_owned())
    }
}

/// Loads the non-archived Hive project survey summary for `workspace_root`
/// from the default `hive.db` in read-only mode, if present.
pub fn load_hive_project_survey_summary(workspace_root: &Path) -> Option<String> {
    let db_path = get_data_directory().join("hive.db");
    load_hive_project_survey_summary_from_db(&db_path, workspace_root)
}

/// Loads the non-archived Hive project survey summary for `workspace_root`
/// from the given `hive.db` path in read-only mode, if present.
pub fn load_hive_project_survey_summary_from_db(
    db_path: &Path,
    workspace_root: &Path,
) -> Option<String> {
    if !db_path.is_file() {
        return None;
    }
    let target = normalize_survey_workspace_path(workspace_root);
    if target.is_empty() {
        return None;
    }
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(50));
    let mut stmt = conn
        .prepare(
            "SELECT workspace_path, summary
             FROM hive_project_surveys
             WHERE archived = 0
             ORDER BY updated_at_ms DESC",
        )
        .ok()?;
    let rows = stmt
        .query_map([], |row| {
            let stored_path: String = row.get(0)?;
            let summary: String = row.get(1)?;
            Ok((stored_path, summary))
        })
        .ok()?;
    for row in rows {
        let Ok((stored_path, summary)) = row else {
            continue;
        };
        if normalize_survey_workspace_path(Path::new(&stored_path)) == target {
            if let Some(bounded) = truncate_survey_summary(&summary) {
                return Some(bounded);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hive_and_chat_memory_scopes_differ_for_the_same_directory() {
        let root = Path::new("C:\\github\\EvoHime");
        let chat = task_memory_scope_id(root, false);
        let hive = task_memory_scope_id(root, true);
        assert_eq!(chat, workspace_scope_id(root));
        assert_ne!(chat, hive);
        assert_eq!(
            hive,
            task_memory_scope_id(Path::new("c:/github/evohime/"), true)
        );
    }

    #[test]
    fn scope_is_stable_for_windows_path_spelling() {
        assert_eq!(
            workspace_scope_id(Path::new("C:\\github\\EvoHime")),
            workspace_scope_id(Path::new("c:/github/evohime/"))
        );
    }

    #[test]
    fn test_project_scope_id_identical_paths_same_case_and_separator() {
        let path = "C:\\Users\\roman\\repo";
        let scope1 = project_scope_id(path);
        let scope2 = project_scope_id(path);

        assert_eq!(scope1, scope2);
        assert_eq!(scope1.len(), 64); // SHA-256 = 32 bytes * 2 hex chars
        assert!(scope1.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn test_project_scope_id_different_case_same_scope() {
        let path_lower = "c:\\users\\roman\\repo";
        let path_upper = "C:\\USERS\\ROMAN\\REPO";
        let path_mixed = "C:\\Users\\Roman\\Repo";

        let scope_lower = project_scope_id(path_lower);
        let scope_upper = project_scope_id(path_upper);
        let scope_mixed = project_scope_id(path_mixed);

        assert_eq!(scope_lower, scope_upper);
        assert_eq!(scope_lower, scope_mixed);
    }

    #[test]
    fn test_project_scope_id_different_separators_same_scope() {
        let path_backslash = "C:\\Users\\roman\\repo";
        let path_forward = "C:/Users/roman/repo";
        let path_mixed = "C:\\Users/roman\\repo";

        let scope_backslash = project_scope_id(path_backslash);
        let scope_forward = project_scope_id(path_forward);
        let scope_mixed = project_scope_id(path_mixed);

        assert_eq!(scope_backslash, scope_forward);
        assert_eq!(scope_backslash, scope_mixed);
    }

    #[test]
    fn test_project_scope_id_different_paths_different_scope() {
        let path1 = "C:\\Users\\roman\\repo1";
        let path2 = "C:\\Users\\roman\\repo2";
        let path3 = "/home/alice/project";

        let scope1 = project_scope_id(path1);
        let scope2 = project_scope_id(path2);
        let scope3 = project_scope_id(path3);

        assert_ne!(scope1, scope2);
        assert_ne!(scope1, scope3);
        assert_ne!(scope2, scope3);
    }

    #[test]
    fn test_project_scope_id_deterministic_hash() {
        let path = "G:\\github\\EvoHime";

        let mut scopes = Vec::new();
        for _ in 0..10 {
            scopes.push(project_scope_id(path));
        }

        // Все должны быть одинаковыми
        for scope in &scopes[1..] {
            assert_eq!(scope, &scopes[0]);
        }
    }

    #[test]
    fn test_project_scope_id_format() {
        let path = "/var/workspace";
        let scope = project_scope_id(path);

        // Должен быть hex-строка длины 64 (32 байта SHA-256)
        assert_eq!(scope.len(), 64);
        assert!(scope.chars().all(|c| c.is_ascii_hexdigit()));
        // Проверим, что это lowercase
        assert_eq!(scope, scope.to_lowercase());
    }

    #[test]
    fn test_project_scope_id_empty_string_produces_scope() {
        let scope = project_scope_id("");
        assert_eq!(scope.len(), 64);
        assert!(scope.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn test_project_scope_id_unicode_paths() {
        let path_cyrillic = "C:\\Users\\пользователь\\проект";
        let path_cyrillic_upper = "C:\\USERS\\ПОЛЬЗОВАТЕЛЬ\\ПРОЕКТ";

        let scope_lower = project_scope_id(path_cyrillic);
        let scope_upper = project_scope_id(path_cyrillic_upper);

        assert_eq!(scope_lower, scope_upper);
        assert_eq!(scope_lower.len(), 64);
    }

    #[test]
    fn test_load_hive_project_survey_from_db_matches_normalized_non_archived() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("hive.db");
        let conn = Connection::open(&db_path).expect("open");
        conn.execute_batch(
            "CREATE TABLE hive_project_surveys (
                project_id TEXT PRIMARY KEY,
                workspace_path TEXT NOT NULL,
                fingerprint TEXT NOT NULL,
                summary TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                revision INTEGER NOT NULL,
                archived INTEGER NOT NULL DEFAULT 0
            );",
        )
        .expect("schema");
        conn.execute(
            "INSERT INTO hive_project_surveys (project_id, workspace_path, fingerprint, summary, updated_at_ms, revision, archived)
             VALUES ('p-old', 'C:\\github\\EvoHime', 'fp1', 'Старая сводка', 100, 1, 1),
                    ('p-cur', 'C:\\github\\EvoHime', 'fp2', 'Актуальный обзор проекта', 200, 2, 0);",
            [],
        )
        .expect("insert");

        let loaded = load_hive_project_survey_summary_from_db(
            &db_path,
            Path::new("\\\\?\\c:/github/evohime/"),
        );
        assert_eq!(loaded.as_deref(), Some("Актуальный обзор проекта"));
    }

    #[test]
    fn test_load_hive_project_survey_from_db_missing_file_returns_none() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("missing-hive.db");
        assert!(
            load_hive_project_survey_summary_from_db(&missing, Path::new("C:\\repo")).is_none()
        );
    }

    #[test]
    fn test_load_hive_project_survey_from_db_truncates_long_summary() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("hive.db");
        let conn = Connection::open(&db_path).expect("open");
        conn.execute_batch(
            "CREATE TABLE hive_project_surveys (
                project_id TEXT PRIMARY KEY,
                workspace_path TEXT NOT NULL,
                fingerprint TEXT NOT NULL,
                summary TEXT NOT NULL,
                updated_at_ms INTEGER NOT NULL,
                revision INTEGER NOT NULL,
                archived INTEGER NOT NULL DEFAULT 0
            );",
        )
        .expect("schema");
        let long_text = "я".repeat(MAX_HIVE_SURVEY_SUMMARY_CHARS + 50);
        conn.execute(
            "INSERT INTO hive_project_surveys (project_id, workspace_path, fingerprint, summary, updated_at_ms, revision, archived)
             VALUES ('p-long', 'C:\\repo', 'fp', ?1, 100, 1, 0);",
            [long_text],
        )
        .expect("insert");

        let loaded = load_hive_project_survey_summary_from_db(&db_path, Path::new("C:\\repo"))
            .expect("summary");
        assert!(loaded.ends_with("... (сокращено)"));
        assert!(loaded.chars().count() < MAX_HIVE_SURVEY_SUMMARY_CHARS + 30);
    }

    #[test]
    fn test_build_lesson_shares_scope_between_chat_and_hive() {
        let root = Path::new("C:\\github\\EvoHime");
        let metrics = vec![ToolMetricRecord {
            id: 1,
            task_id: "t-1".to_owned(),
            tool_name: "read".to_owned(),
            iteration: 1,
            ok: false,
            failure_kind: Some("not_found".to_owned()),
            recovery_hint: false,
            escalated: false,
            created_at: "1".to_owned(),
        }];
        let chat_lesson = build_lesson("t-chat", root, false, &metrics).expect("chat lesson");
        let hive_lesson = build_lesson("t-hive", root, true, &metrics).expect("hive lesson");
        assert_eq!(chat_lesson.scope_id, hive_lesson.scope_id);
        assert_eq!(chat_lesson.scope_id, workspace_scope_id(root));
    }
}
