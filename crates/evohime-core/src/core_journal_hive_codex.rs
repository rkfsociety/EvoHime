//! Единственная Core-граница долговечной привязки назначения Codex.
//! Здесь нет запросов к модели или доступа к рабочему каталогу.

use crate::EventJournal;
use evohime_local_storage::hive_codex_session_store::{
    self as store, CodexAssignment, CodexSessionPhase, CodexSessionRecord, CodexSessionStoreError,
};

impl EventJournal {
    /// Резервирует отдельное назначение до создания внешней сессии.
    pub async fn reserve_hive_codex_session(
        &self,
        assignment: &CodexAssignment,
        now_ms: i64,
    ) -> Result<CodexSessionRecord, CodexSessionStoreError> {
        let database = self.database.lock().await;
        store::reserve(database.connection(), assignment, now_ms)
    }

    /// Читает приватную привязку для проверки восстановления.
    pub async fn hive_codex_session(
        &self,
        assignment_id: &str,
    ) -> Result<Option<CodexSessionRecord>, CodexSessionStoreError> {
        let database = self.database.lock().await;
        store::get(database.connection(), assignment_id)
    }

    /// Связывает подтверждённый thread исключительно с его назначением.
    pub async fn bind_hive_codex_thread(
        &self,
        record: &CodexSessionRecord,
        thread_id: &str,
        now_ms: i64,
    ) -> Result<CodexSessionRecord, CodexSessionStoreError> {
        let database = self.database.lock().await;
        store::bind_thread(database.connection(), record, thread_id, now_ms)
    }

    /// Фиксирует намерение до отправки turn/start, защищая от повторной отправки.
    pub async fn begin_hive_codex_turn(
        &self,
        record: &CodexSessionRecord,
        now_ms: i64,
    ) -> Result<CodexSessionRecord, CodexSessionStoreError> {
        let database = self.database.lock().await;
        store::begin_turn(database.connection(), record, now_ms)
    }

    /// Фиксирует полученное от app-server подтверждение запуска turn.
    pub async fn acknowledge_hive_codex_turn(
        &self,
        record: &CodexSessionRecord,
        thread_id: &str,
        turn_id: &str,
        now_ms: i64,
    ) -> Result<CodexSessionRecord, CodexSessionStoreError> {
        let database = self.database.lock().await;
        store::acknowledge_turn(database.connection(), record, thread_id, turn_id, now_ms)
    }

    /// Завершает только точный подтверждённый turn.
    pub async fn finish_hive_codex_turn(
        &self,
        record: &CodexSessionRecord,
        thread_id: &str,
        turn_id: &str,
        terminal: CodexSessionPhase,
        now_ms: i64,
    ) -> Result<CodexSessionRecord, CodexSessionStoreError> {
        let database = self.database.lock().await;
        store::finish_turn(
            database.connection(),
            record,
            thread_id,
            turn_id,
            terminal,
            now_ms,
        )
    }

    /// Разрешает только явно выбранный следующий turn той же живой сессии
    /// после подтверждённого завершения предыдущего (не restart/resume).
    pub async fn prepare_live_hive_codex_followup(
        &self,
        record: &CodexSessionRecord,
        now_ms: i64,
    ) -> Result<CodexSessionRecord, CodexSessionStoreError> {
        let database = self.database.lock().await;
        store::prepare_live_followup(database.connection(), record, now_ms)
    }

    /// Оставляет назначение для сверки вместо автоматического повторения.
    pub async fn require_hive_codex_recovery(
        &self,
        record: &CodexSessionRecord,
        now_ms: i64,
    ) -> Result<CodexSessionRecord, CodexSessionStoreError> {
        let database = self.database.lock().await;
        store::require_recovery(database.connection(), record, now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn concurrent_dispatch_uses_only_one_durable_revision() {
        let dir = tempfile::tempdir().unwrap();
        let journal = EventJournal::open(dir.path().join("events.db")).unwrap();
        let reserved = journal
            .reserve_hive_codex_session(
                &CodexAssignment {
                    assignment_id: "child-a".into(),
                    role: "researcher".into(),
                    model: "test-model".into(),
                    scope_hash: "a".repeat(64),
                },
                1,
            )
            .await
            .unwrap();
        let ready = journal
            .bind_hive_codex_thread(&reserved, "thread-a", 2)
            .await
            .unwrap();
        let (one, two) = tokio::join!(
            journal.begin_hive_codex_turn(&ready, 3),
            journal.begin_hive_codex_turn(&ready, 3)
        );
        assert_ne!(one.is_ok(), two.is_ok());
        let current = journal
            .hive_codex_session("child-a")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(current.phase, CodexSessionPhase::Dispatching);
        assert!(journal.begin_hive_codex_turn(&current, 4).await.is_err());
    }
}
