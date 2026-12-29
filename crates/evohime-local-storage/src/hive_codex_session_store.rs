//! Метаданные отдельной Codex-сессии для каждого назначения Улья.
//! Промпты, ответы, ключи и сырые события app-server здесь не хранятся.

use rusqlite::{params, Connection, OptionalExtension};

const MAX_ID_BYTES: usize = 256;
const MAX_MODEL_BYTES: usize = 128;

/// Состояние назначения. Dispatching сохраняется до внешнего thread/start или turn/start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodexSessionPhase {
    /// Назначение зарезервировано, поток ещё не создан.
    Reserved,
    /// Поток привязан, запуск turn ещё не инициирован.
    Ready,
    /// Запуск сохранён до отправки запроса; его исход может быть неизвестен.
    Dispatching,
    /// App-server подтвердил идентификатор turn.
    Running,
    /// Завершение подтверждено app-server.
    Completed,
    /// App-server явно сообщил об ошибке.
    Failed,
    /// Прерывание подтверждено app-server.
    Interrupted,
    /// Исход не подтверждён: повторный запуск запрещён до сверки.
    RecoveryRequired,
}

impl CodexSessionPhase {
    fn as_str(self) -> &'static str {
        match self {
            Self::Reserved => "reserved",
            Self::Ready => "ready",
            Self::Dispatching => "dispatching",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
            Self::RecoveryRequired => "recovery_required",
        }
    }

    fn from_str(value: &str) -> rusqlite::Result<Self> {
        match value {
            "reserved" => Ok(Self::Reserved),
            "ready" => Ok(Self::Ready),
            "dispatching" => Ok(Self::Dispatching),
            "running" => Ok(Self::Running),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "interrupted" => Ok(Self::Interrupted),
            "recovery_required" => Ok(Self::RecoveryRequired),
            _ => Err(rusqlite::Error::InvalidQuery),
        }
    }

    fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Interrupted)
    }
}

/// Неизменяемый контекст назначения. Scope хранится как хеш, а не путь.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexAssignment {
    /// Уникальный идентификатор назначения, не идентификатор роли.
    pub assignment_id: String,
    /// Роль, закреплённая Core при делегировании.
    pub role: String,
    /// Выбранная модель сессии.
    pub model: String,
    /// SHA-256 канонического workspace и разрешений назначения.
    pub scope_hash: String,
}

impl CodexAssignment {
    fn valid(&self) -> bool {
        valid_identifier(&self.assignment_id, MAX_ID_BYTES)
            && valid_identifier(&self.role, MAX_MODEL_BYTES)
            && valid_identifier(&self.model, MAX_MODEL_BYTES)
            && self.scope_hash.len() == 64
            && self.scope_hash.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

/// Приватная запись Core о сессии. Идентификаторы thread/turn не отдавать UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexSessionRecord {
    /// Контекст назначения.
    pub assignment: CodexAssignment,
    /// Идентификатор потока, возвращённый app-server.
    pub thread_id: Option<String>,
    /// Идентификатор подтверждённого запроса.
    pub turn_id: Option<String>,
    /// Подтверждённая стадия выполнения.
    pub phase: CodexSessionPhase,
    /// Защита от устаревших конкурентных событий.
    pub revision: i64,
    /// Момент резервирования в миллисекундах Unix.
    pub created_at_ms: i64,
    /// Момент последнего изменения в миллисекундах Unix.
    pub updated_at_ms: i64,
}

/// Ошибка хранения или нарушение неизменяемой привязки назначения.
#[derive(Debug, thiserror::Error)]
pub enum CodexSessionStoreError {
    /// Некорректный идентификатор или время.
    #[error("invalid_codex_session_metadata")]
    InvalidMetadata,
    /// Назначение уже закреплено за другим контекстом.
    #[error("codex_assignment_conflict")]
    AssignmentConflict,
    /// Состояние изменилось или несовместимо с переходом.
    #[error("codex_session_transition_conflict")]
    TransitionConflict,
    /// Ошибка SQLite; сырые детали не предназначены для UI.
    #[error("codex_session_storage")]
    Storage(#[from] rusqlite::Error),
}

fn valid_identifier(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.' | b'/'))
}

/// Идемпотентная установка отдельной таблицы без изменения старых записей.
/// UNIQUE не позволяет двум назначениям разделить один Codex thread даже
/// при конкурентных событиях разных процессов.
pub fn install_schema(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS hive_codex_sessions (
             assignment_id TEXT PRIMARY KEY NOT NULL,
             role TEXT NOT NULL,
             model TEXT NOT NULL,
             scope_hash TEXT NOT NULL,
             thread_id TEXT UNIQUE,
             turn_id TEXT,
             phase TEXT NOT NULL CHECK(phase IN ('reserved','ready','dispatching','running',
                 'completed','failed','interrupted','recovery_required')),
             revision INTEGER NOT NULL CHECK(revision > 0),
             created_at_ms INTEGER NOT NULL,
             updated_at_ms INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_hive_codex_sessions_phase
             ON hive_codex_sessions(phase, updated_at_ms);",
    )
}

/// Читает только метаданные назначения; отсутствие строки не означает успех.
pub fn get(
    connection: &Connection,
    assignment_id: &str,
) -> Result<Option<CodexSessionRecord>, CodexSessionStoreError> {
    if !valid_identifier(assignment_id, MAX_ID_BYTES) {
        return Err(CodexSessionStoreError::InvalidMetadata);
    }
    let record = connection
        .query_row(
            "SELECT assignment_id, role, model, scope_hash, thread_id, turn_id,
                    phase, revision, created_at_ms, updated_at_ms
             FROM hive_codex_sessions WHERE assignment_id=?1",
            [assignment_id],
            |row| {
                Ok(CodexSessionRecord {
                    assignment: CodexAssignment {
                        assignment_id: row.get(0)?,
                        role: row.get(1)?,
                        model: row.get(2)?,
                        scope_hash: row.get(3)?,
                    },
                    thread_id: row.get(4)?,
                    turn_id: row.get(5)?,
                    phase: CodexSessionPhase::from_str(&row.get::<_, String>(6)?)?,
                    revision: row.get(7)?,
                    created_at_ms: row.get(8)?,
                    updated_at_ms: row.get(9)?,
                })
            },
        )
        .optional()?;
    if let Some(record) = &record {
        if !record.assignment.valid()
            || record.revision <= 0
            || record.created_at_ms < 0
            || record.updated_at_ms < record.created_at_ms
            || record
                .thread_id
                .as_deref()
                .is_some_and(|id| !valid_identifier(id, MAX_ID_BYTES))
            || record
                .turn_id
                .as_deref()
                .is_some_and(|id| !valid_identifier(id, MAX_ID_BYTES))
            || (record.phase == CodexSessionPhase::Reserved && record.thread_id.is_some())
            || (matches!(
                record.phase,
                CodexSessionPhase::Ready | CodexSessionPhase::Running
            ) && record.thread_id.is_none())
            || ((record.phase == CodexSessionPhase::Running || record.phase.is_terminal())
                && record.turn_id.is_none())
            || (matches!(
                record.phase,
                CodexSessionPhase::Ready | CodexSessionPhase::Dispatching
            ) && record.turn_id.is_some())
            || (record.turn_id.is_some() && record.thread_id.is_none())
        {
            return Err(CodexSessionStoreError::InvalidMetadata);
        }
    }
    Ok(record)
}

/// Резервирует назначение перед запуском. Повтор с тем же контекстом читает
/// прежнюю запись; другой scope, роль или модель никогда не заменяют её.
pub fn reserve(
    connection: &Connection,
    assignment: &CodexAssignment,
    now_ms: i64,
) -> Result<CodexSessionRecord, CodexSessionStoreError> {
    if !assignment.valid() || now_ms < 0 {
        return Err(CodexSessionStoreError::InvalidMetadata);
    }
    connection.execute(
        "INSERT INTO hive_codex_sessions(assignment_id,role,model,scope_hash,phase,
             revision,created_at_ms,updated_at_ms)
         VALUES (?1,?2,?3,?4,'reserved',1,?5,?5)
         ON CONFLICT(assignment_id) DO NOTHING",
        params![
            assignment.assignment_id,
            assignment.role,
            assignment.model,
            assignment.scope_hash,
            now_ms
        ],
    )?;
    let record = get(connection, &assignment.assignment_id)?
        .ok_or(CodexSessionStoreError::TransitionConflict)?;
    if record.assignment != *assignment {
        return Err(CodexSessionStoreError::AssignmentConflict);
    }
    Ok(record)
}

/// Атомарно привязывает подтверждённый поток к текущему назначению.
pub fn bind_thread(
    connection: &Connection,
    record: &CodexSessionRecord,
    thread_id: &str,
    now_ms: i64,
) -> Result<CodexSessionRecord, CodexSessionStoreError> {
    if !valid_identifier(thread_id, MAX_ID_BYTES) || now_ms < record.updated_at_ms {
        return Err(CodexSessionStoreError::InvalidMetadata);
    }
    if !matches!(
        record.phase,
        CodexSessionPhase::Reserved | CodexSessionPhase::Dispatching
    ) || record.thread_id.is_some()
        || record.turn_id.is_some()
    {
        return Err(CodexSessionStoreError::TransitionConflict);
    }
    let phase = record.phase;
    let count = connection.execute(
        "UPDATE hive_codex_sessions SET thread_id=?1,phase='ready',
            revision=revision+1,updated_at_ms=?2
         WHERE assignment_id=?3 AND revision=?4 AND phase=?8 AND thread_id IS NULL
             AND turn_id IS NULL
             AND role=?5 AND model=?6 AND scope_hash=?7 AND updated_at_ms<=?2",
        params![
            thread_id,
            now_ms,
            record.assignment.assignment_id,
            record.revision,
            record.assignment.role,
            record.assignment.model,
            record.assignment.scope_hash,
            phase.as_str()
        ],
    )?;
    updated(connection, record, count)
}

/// Durably records intent before the external thread/start request. If the
/// process or response is lost, the assignment cannot create a replacement
/// ephemeral thread automatically.
pub fn begin_thread_creation(
    connection: &Connection,
    record: &CodexSessionRecord,
    now_ms: i64,
) -> Result<CodexSessionRecord, CodexSessionStoreError> {
    transition(
        connection,
        record,
        CodexSessionPhase::Reserved,
        CodexSessionPhase::Dispatching,
        now_ms,
    )
}

/// Записывает намерение до отправки turn/start. Повтор по старой ревизии или
/// после перезапуска в dispatching/running не проходит эту проверку.
pub fn begin_turn(
    connection: &Connection,
    record: &CodexSessionRecord,
    now_ms: i64,
) -> Result<CodexSessionRecord, CodexSessionStoreError> {
    transition(
        connection,
        record,
        CodexSessionPhase::Ready,
        CodexSessionPhase::Dispatching,
        now_ms,
    )
}

/// Сохраняет подтверждённый turn. Несовпадающий поток не может обновить запись.
pub fn acknowledge_turn(
    connection: &Connection,
    record: &CodexSessionRecord,
    thread_id: &str,
    turn_id: &str,
    now_ms: i64,
) -> Result<CodexSessionRecord, CodexSessionStoreError> {
    if !valid_identifier(turn_id, MAX_ID_BYTES) || now_ms < record.updated_at_ms {
        return Err(CodexSessionStoreError::InvalidMetadata);
    }
    if record.phase != CodexSessionPhase::Dispatching
        || record.thread_id.as_deref() != Some(thread_id)
    {
        return Err(CodexSessionStoreError::TransitionConflict);
    }
    let count = connection.execute(
        "UPDATE hive_codex_sessions SET turn_id=?1,phase='running',
            revision=revision+1,updated_at_ms=?2
         WHERE assignment_id=?3 AND revision=?4 AND phase='dispatching' AND thread_id=?5 AND turn_id IS NULL
             AND role=?6 AND model=?7 AND scope_hash=?8 AND updated_at_ms<=?2",
        params![turn_id, now_ms, record.assignment.assignment_id, record.revision, thread_id,
            record.assignment.role, record.assignment.model, record.assignment.scope_hash],
    )?;
    updated(connection, record, count)
}

/// Финальный статус принимается только для того же подтверждённого turn.
pub fn finish_turn(
    connection: &Connection,
    record: &CodexSessionRecord,
    thread_id: &str,
    turn_id: &str,
    terminal: CodexSessionPhase,
    now_ms: i64,
) -> Result<CodexSessionRecord, CodexSessionStoreError> {
    if !terminal.is_terminal()
        || record.thread_id.as_deref() != Some(thread_id)
        || record.turn_id.as_deref() != Some(turn_id)
    {
        return Err(CodexSessionStoreError::TransitionConflict);
    }
    transition(
        connection,
        record,
        CodexSessionPhase::Running,
        terminal,
        now_ms,
    )
}

/// Подготовка следующего явно порученного turn в той же ЖИВОЙ ephemeral
/// сессии. Вызывать только из живого Core owner после точного completed;
/// загрузка записи после restart не является разрешением на продолжение.
pub fn prepare_live_followup(
    connection: &Connection,
    record: &CodexSessionRecord,
    now_ms: i64,
) -> Result<CodexSessionRecord, CodexSessionStoreError> {
    if record.phase != CodexSessionPhase::Completed
        || record.thread_id.is_none()
        || record.turn_id.is_none()
        || now_ms < record.updated_at_ms
    {
        return Err(CodexSessionStoreError::TransitionConflict);
    }
    let count = connection.execute(
        "UPDATE hive_codex_sessions SET phase='ready',turn_id=NULL,
            revision=revision+1,updated_at_ms=?1
         WHERE assignment_id=?2 AND revision=?3 AND phase='completed'
             AND thread_id=?4 AND turn_id=?5 AND role=?6 AND model=?7
             AND scope_hash=?8 AND updated_at_ms<=?1",
        params![
            now_ms,
            record.assignment.assignment_id,
            record.revision,
            record.thread_id,
            record.turn_id,
            record.assignment.role,
            record.assignment.model,
            record.assignment.scope_hash
        ],
    )?;
    updated(connection, record, count)
}

/// Отмечает неподтверждённый исход, не освобождая identity для повтора.
pub fn require_recovery(
    connection: &Connection,
    record: &CodexSessionRecord,
    now_ms: i64,
) -> Result<CodexSessionRecord, CodexSessionStoreError> {
    if !matches!(
        record.phase,
        CodexSessionPhase::Ready | CodexSessionPhase::Dispatching | CodexSessionPhase::Running
    ) {
        return Err(CodexSessionStoreError::TransitionConflict);
    }
    transition(
        connection,
        record,
        record.phase,
        CodexSessionPhase::RecoveryRequired,
        now_ms,
    )
}

fn transition(
    connection: &Connection,
    record: &CodexSessionRecord,
    from: CodexSessionPhase,
    to: CodexSessionPhase,
    now_ms: i64,
) -> Result<CodexSessionRecord, CodexSessionStoreError> {
    if now_ms < record.updated_at_ms {
        return Err(CodexSessionStoreError::InvalidMetadata);
    }
    if record.phase != from {
        return Err(CodexSessionStoreError::TransitionConflict);
    }
    let count = connection.execute(
        "UPDATE hive_codex_sessions SET phase=?1, revision=revision+1,updated_at_ms=?2
         WHERE assignment_id=?3 AND revision=?4 AND phase=?5 AND thread_id IS ?6 AND turn_id IS ?7
             AND role=?8 AND model=?9 AND scope_hash=?10 AND updated_at_ms<=?2",
        params![
            to.as_str(),
            now_ms,
            record.assignment.assignment_id,
            record.revision,
            from.as_str(),
            record.thread_id,
            record.turn_id,
            record.assignment.role,
            record.assignment.model,
            record.assignment.scope_hash
        ],
    )?;
    updated(connection, record, count)
}

fn updated(
    connection: &Connection,
    previous: &CodexSessionRecord,
    count: usize,
) -> Result<CodexSessionRecord, CodexSessionStoreError> {
    if count != 1 {
        return Err(CodexSessionStoreError::TransitionConflict);
    }
    get(connection, &previous.assignment.assignment_id)?
        .filter(|next| {
            next.revision == previous.revision.saturating_add(1)
                && next.assignment == previous.assignment
        })
        .ok_or(CodexSessionStoreError::TransitionConflict)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assignment(id: &str) -> CodexAssignment {
        CodexAssignment {
            assignment_id: id.into(),
            role: "researcher".into(),
            model: "model-a".into(),
            scope_hash: "a".repeat(64),
        }
    }

    #[test]
    fn separate_assignments_of_same_role_cannot_share_thread() {
        let c = Connection::open_in_memory().unwrap();
        install_schema(&c).unwrap();
        let a = reserve(&c, &assignment("child-a"), 10).unwrap();
        let b = reserve(&c, &assignment("child-b"), 10).unwrap();
        assert_eq!(reserve(&c, &a.assignment, 11).unwrap(), a);
        let a_ready = bind_thread(&c, &a, "thread-a", 12).unwrap();
        assert!(bind_thread(&c, &b, "thread-a", 12).is_err());
        let b_ready = bind_thread(&c, &b, "thread-b", 12).unwrap();
        assert_ne!(a_ready.thread_id, b_ready.thread_id);
        assert!(bind_thread(&c, &a, "other-thread", 13).is_err());
        let mut changed = a.assignment.clone();
        changed.model = "model-b".into();
        assert!(matches!(
            reserve(&c, &changed, 13),
            Err(CodexSessionStoreError::AssignmentConflict)
        ));
    }

    #[test]
    fn durable_dispatch_does_not_repeat_after_reopen_or_unknown_outcome() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.db");
        let c = Connection::open(&path).unwrap();
        install_schema(&c).unwrap();
        let reserved = reserve(&c, &assignment("child-a"), 1).unwrap();
        let ready = bind_thread(&c, &reserved, "thread-a", 2).unwrap();
        let dispatch = begin_turn(&c, &ready, 3).unwrap();
        drop(c);
        let c = Connection::open(path).unwrap();
        install_schema(&c).unwrap();
        let loaded = reserve(&c, &assignment("child-a"), 4).unwrap();
        assert_eq!(loaded, dispatch);
        assert!(begin_turn(&c, &ready, 4).is_err());
        assert!(begin_turn(&c, &loaded, 4).is_err());
        let unknown = require_recovery(&c, &loaded, 4).unwrap();
        assert_eq!(unknown.phase, CodexSessionPhase::RecoveryRequired);
        assert!(begin_turn(&c, &unknown, 5).is_err());
        assert!(acknowledge_turn(&c, &dispatch, "thread-a", "turn-a", 5).is_err());
    }

    #[test]
    fn uncertain_thread_start_after_reopen_never_creates_a_second_thread() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.db");
        let c = Connection::open(&path).unwrap();
        install_schema(&c).unwrap();
        let reserved = reserve(&c, &assignment("child-a"), 1).unwrap();
        let creating = begin_thread_creation(&c, &reserved, 2).unwrap();
        drop(c);

        let c = Connection::open(path).unwrap();
        install_schema(&c).unwrap();
        let recovered = reserve(&c, &assignment("child-a"), 3).unwrap();
        assert_eq!(recovered, creating);
        assert!(begin_thread_creation(&c, &recovered, 4).is_err());

        let unknown = require_recovery(&c, &recovered, 4).unwrap();
        assert_eq!(unknown.phase, CodexSessionPhase::RecoveryRequired);
        assert!(begin_thread_creation(&c, &unknown, 5).is_err());
        assert!(bind_thread(&c, &unknown, "replacement-thread", 5).is_err());
    }

    #[test]
    fn terminal_notification_must_match_thread_turn_and_revision() {
        let c = Connection::open_in_memory().unwrap();
        install_schema(&c).unwrap();
        let a = reserve(&c, &assignment("a"), 1).unwrap();
        let a = bind_thread(&c, &a, "thread-a", 2).unwrap();
        let a = begin_turn(&c, &a, 3).unwrap();
        assert!(acknowledge_turn(&c, &a, "thread-b", "turn-a", 4).is_err());
        let a = acknowledge_turn(&c, &a, "thread-a", "turn-a", 4).unwrap();
        assert!(finish_turn(
            &c,
            &a,
            "thread-a",
            "turn-b",
            CodexSessionPhase::Completed,
            5
        )
        .is_err());
        let terminal = finish_turn(
            &c,
            &a,
            "thread-a",
            "turn-a",
            CodexSessionPhase::Completed,
            5,
        )
        .unwrap();
        assert_eq!(terminal.phase, CodexSessionPhase::Completed);
        assert!(finish_turn(
            &c,
            &a,
            "thread-a",
            "turn-a",
            CodexSessionPhase::Interrupted,
            6
        )
        .is_err());
        assert!(begin_turn(&c, &terminal, 6).is_err());
    }

    #[test]
    fn known_completed_turn_allows_only_explicit_same_live_thread_followup() {
        let c = Connection::open_in_memory().unwrap();
        install_schema(&c).unwrap();
        let a = reserve(&c, &assignment("a"), 1).unwrap();
        let a = bind_thread(&c, &a, "thread-a", 2).unwrap();
        let a = begin_turn(&c, &a, 3).unwrap();
        let a = acknowledge_turn(&c, &a, "thread-a", "turn-a", 4).unwrap();
        let done = finish_turn(
            &c,
            &a,
            "thread-a",
            "turn-a",
            CodexSessionPhase::Completed,
            5,
        )
        .unwrap();
        assert!(begin_turn(&c, &done, 6).is_err());
        let next = prepare_live_followup(&c, &done, 6).unwrap();
        assert_eq!(next.thread_id.as_deref(), Some("thread-a"));
        assert!(next.turn_id.is_none());
        assert!(prepare_live_followup(&c, &done, 7).is_err());
        let dispatch = begin_turn(&c, &next, 7).unwrap();
        assert!(prepare_live_followup(&c, &dispatch, 8).is_err());
    }

    #[test]
    fn current_schema_installation_and_prepared_pool_find_same_record() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.db");
        let db = crate::LocalDatabase::open(&path).unwrap();
        let a = reserve(db.connection(), &assignment("child-a"), 1).unwrap();
        let mut forged = a.clone();
        forged.assignment.scope_hash = "b".repeat(64);
        assert!(bind_thread(db.connection(), &forged, "forged-thread", 2).is_err());
        assert_eq!(get(db.connection(), "child-a").unwrap(), Some(a.clone()));
        let ready = bind_thread(db.connection(), &a, "thread-a", 2).unwrap();
        drop(db);
        let prepared = crate::LocalDatabase::open_prepared(&path).unwrap();
        assert_eq!(get(prepared.connection(), "child-a").unwrap(), Some(ready));
    }

    #[test]
    fn malformed_identity_never_persists() {
        let c = Connection::open_in_memory().unwrap();
        install_schema(&c).unwrap();
        assert!(reserve(&c, &assignment(&"x".repeat(257)), 1).is_err());
        let mut a = assignment("child-a");
        a.scope_hash = "secret".into();
        assert!(reserve(&c, &a, 1).is_err());
        assert!(get(&c, "child-a").unwrap().is_none());
    }
}
