use rusqlite::Transaction;

pub(crate) fn apply(transaction: &Transaction<'_>, current: u32) -> rusqlite::Result<()> {
    if current >= 188 {
        return Ok(());
    }

    // Some historical databases predate the agent runtime tables.
    let has_agent_effects: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'agent_run_effects')",
        [],
        |row| row.get(0),
    )?;
    if !has_agent_effects {
        return transaction.execute_batch("PRAGMA user_version = 188;");
    }

    // Retire only already-blocked agent runs without a lease. Preserve the
    // unknown outcome and the previous reconciliation for later inspection.
    transaction.execute_batch(
        "CREATE TEMP TABLE retired_agent_runs AS
           SELECT e.run_id, e.effect_id, e.task_id
           FROM agent_run_effects e
           JOIN agent_run_recovery r ON r.id = (
             SELECT MAX(id) FROM agent_run_recovery
             WHERE run_id = e.run_id AND effect_id = e.effect_id
           )
           JOIN agent_run_reconciliations c ON c.effect_id = e.effect_id
           WHERE e.kind = 'agent_task' AND e.state = 'unknown'
             AND r.state = 'BLOCKED' AND c.state = 'reconciled_blocked'
             AND NOT EXISTS (SELECT 1 FROM agent_run_leases l WHERE l.run_id = e.run_id)
             AND NOT EXISTS (
               SELECT 1 FROM events ev WHERE ev.task_id = e.task_id
                 AND ev.event_type IN ('task.completed', 'task.failed', 'task.stopped', 'task.cancelled')
             );
         INSERT INTO agent_run_recovery
           (run_id, state, effect_id, idempotency_key, verifier, evidence_json, decision)
           SELECT run_id, 'FAILED', effect_id, run_id || ':retired-unknown',
             'legacy_recovery_retirement',
             CAST('{\"outcome\":\"unknown\",\"automatic_retry\":false}' AS BLOB),
             'abandoned_unknown'
           FROM retired_agent_runs;
         INSERT INTO events(task_id, event_type, payload)
           SELECT task_id, 'run.recovery.abandoned',
             CAST('{\"outcome\":\"unknown\",\"automatic_retry\":false}' AS BLOB)
           FROM retired_agent_runs;
         UPDATE agent_run_effects
            SET state = 'abandoned_unknown',
                completed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
          WHERE state = 'unknown'
            AND effect_id IN (SELECT effect_id FROM retired_agent_runs);
         DROP TABLE retired_agent_runs;
         PRAGMA user_version = 188;",
    )
}

#[cfg(test)]
mod tests {
    use super::apply;
    use rusqlite::Connection;

    #[test]
    fn retires_only_blocked_unleased_agent_runs() -> Result<(), Box<dyn std::error::Error>> {
        let mut connection = Connection::open_in_memory()?;
        connection.execute_batch(
            "CREATE TABLE agent_run_effects (
               effect_id TEXT PRIMARY KEY, run_id TEXT, task_id TEXT, kind TEXT,
               state TEXT, completed_at TEXT);
             CREATE TABLE agent_run_recovery (
               id INTEGER PRIMARY KEY, run_id TEXT, effect_id TEXT, state TEXT,
               idempotency_key TEXT, verifier TEXT, evidence_json BLOB, decision TEXT);
             CREATE TABLE agent_run_reconciliations (effect_id TEXT, state TEXT);
             CREATE TABLE agent_run_leases (run_id TEXT);
             CREATE TABLE run_effects (run_id TEXT, state TEXT);
             CREATE TABLE runs (id TEXT, work_item_id TEXT);
             CREATE TABLE events (task_id TEXT, event_type TEXT, payload BLOB);
             INSERT INTO agent_run_effects(effect_id, run_id, task_id, kind, state) VALUES
               ('e1', 'old', 't1', 'agent_task', 'unknown'),
               ('e2', 'leased', 't2', 'agent_task', 'unknown'),
               ('e3', 'active', 't3', 'agent_task', 'executing'),
               ('e4', 'unverified', 't4', 'agent_task', 'unknown'),
               ('e5', 'with-evidence', 't5', 'agent_task', 'unknown');
             INSERT INTO agent_run_recovery(run_id, effect_id, state) VALUES
               ('old', 'e1', 'BLOCKED'), ('leased', 'e2', 'BLOCKED'),
               ('unverified', 'e4', 'RECONCILING'), ('with-evidence', 'e5', 'BLOCKED');
             INSERT INTO agent_run_reconciliations VALUES
               ('e1', 'reconciled_blocked'), ('e2', 'reconciled_blocked'),
               ('e4', 'reconciled_blocked'), ('e5', 'reconciled_blocked');
             INSERT INTO agent_run_leases VALUES ('leased');
             INSERT INTO events VALUES ('t5', 'task.failed', '{}');",
        )?;
        let transaction = connection.transaction()?;
        apply(&transaction, 187)?;
        apply(&transaction, 188)?;
        transaction.commit()?;
        let retired: i64 = connection.query_row(
            "SELECT COUNT(*) FROM agent_run_effects WHERE state = 'abandoned_unknown'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(retired, 1);
        let decision: String = connection.query_row(
            "SELECT decision FROM agent_run_recovery WHERE run_id = 'old' ORDER BY id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(decision, "abandoned_unknown");
        let audit: i64 = connection.query_row(
            "SELECT COUNT(*) FROM events WHERE event_type = 'run.recovery.abandoned'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(audit, 1);
        let completed_at: Option<String> = connection.query_row(
            "SELECT completed_at FROM agent_run_effects WHERE effect_id = 'e1'",
            [],
            |row| row.get(0),
        )?;
        assert!(completed_at.is_some());
        let untouched: i64 = connection.query_row(
            "SELECT COUNT(*) FROM agent_run_effects
             WHERE effect_id IN ('e2', 'e3', 'e4', 'e5')
               AND state <> CASE WHEN effect_id = 'e3' THEN 'executing' ELSE 'unknown' END",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(untouched, 0);
        let transaction = connection.transaction()?;
        apply(&transaction, 188)?;
        transaction.commit()?;
        let audit_after_replay: i64 = connection.query_row(
            "SELECT COUNT(*) FROM events WHERE event_type = 'run.recovery.abandoned'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(audit_after_replay, 1);
        let database = crate::LocalDatabase {
            path: Default::default(),
            connection,
        };
        assert!(database.task_has_unresolved_effect("t1", "new-run")?);
        assert!(!database.task_has_unresolved_effect("new-task", "new-run")?);
        Ok(())
    }

    #[test]
    fn legacy_database_without_agent_tables_can_upgrade() -> rusqlite::Result<()> {
        let mut connection = Connection::open_in_memory()?;
        let transaction = connection.transaction()?;
        apply(&transaction, 187)?;
        transaction.commit()?;
        let version: u32 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        assert_eq!(version, 188);
        Ok(())
    }
}
