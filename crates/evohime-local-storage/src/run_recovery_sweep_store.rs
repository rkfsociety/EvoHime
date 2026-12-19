use crate::{LocalDatabase, RecoveredRunRecord, StorageError};

impl LocalDatabase {
    /// Lists unresolved effects, including interrupted recovery decisions.
    pub fn pending_recovery_effects(&self) -> Result<Vec<RecoveredRunRecord>, StorageError> {
        let mut statement = self.connection.prepare(
            "SELECT e.run_id, r.work_item_id, e.effect_id, e.kind FROM run_effects e
             JOIN runs r ON r.id = e.run_id
             WHERE e.state = 'unknown' OR EXISTS (
                 SELECT 1 FROM run_recovery rr WHERE rr.run_id = e.run_id
                 AND rr.effect_id = e.effect_id AND rr.state IN ('RECOVERING', 'RECONCILING', 'BLOCKED')
                 AND e.state IN ('completed_success', 'completed_failure')
                 AND rr.id = (SELECT MAX(id) FROM run_recovery WHERE run_id = e.run_id AND effect_id = e.effect_id))
             UNION ALL
             SELECT e.run_id, e.task_id, e.effect_id, e.kind FROM agent_run_effects e
             WHERE e.state = 'unknown' OR EXISTS (
                 SELECT 1 FROM agent_run_recovery rr WHERE rr.run_id = e.run_id
                 AND rr.effect_id = e.effect_id AND rr.state IN ('RECOVERING', 'RECONCILING', 'BLOCKED')
                 AND e.state IN ('completed_success', 'completed_failure')
                 AND rr.id = (SELECT MAX(id) FROM agent_run_recovery WHERE run_id = e.run_id AND effect_id = e.effect_id))
             ORDER BY run_id, effect_id",
        )?;
        let records = statement
            .query_map([], |row| {
                Ok(RecoveredRunRecord {
                    run_id: row.get(0)?,
                    work_item_id: row.get(1)?,
                    effect_id: row.get(2)?,
                    kind: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(records)
    }

    /// Checks whether another run of the task has an unresolved effect.
    pub fn task_has_unresolved_effect(
        &self,
        task_id: &str,
        run_id: &str,
    ) -> Result<bool, StorageError> {
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_run_effects
                   WHERE task_id = ?1 AND run_id <> ?2 AND state IN ('executing', 'unknown', 'abandoned_unknown'))
                 OR EXISTS(SELECT 1 FROM run_effects e JOIN runs r ON r.id = e.run_id
                   WHERE r.work_item_id = ?1 AND e.run_id <> ?2
                     AND e.state IN ('executing', 'unknown'))",
                rusqlite::params![task_id, run_id],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    /// Completes a verified workflow run only when all effects succeeded.
    pub fn complete_recovered_run(&self, run_id: &str) -> Result<(), StorageError> {
        self.connection.execute(
            "UPDATE runs SET status = 'completed' WHERE id = ?1
             AND EXISTS (SELECT 1 FROM run_effects WHERE run_id = ?1)
             AND NOT EXISTS (SELECT 1 FROM run_effects WHERE run_id = ?1
                             AND state <> 'completed_success')",
            [run_id],
        )?;
        Ok(())
    }

    /// Sets the persisted status of a workflow run.
    ///
    /// The update affects the row matching `run_id`; a missing run is a no-op.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if SQLite cannot execute the update.
    pub fn update_run_status(&self, run_id: &str, status: &str) -> Result<(), StorageError> {
        self.connection.execute(
            "UPDATE runs SET status = ?1 WHERE id = ?2",
            rusqlite::params![status, run_id],
        )?;
        Ok(())
    }

    /// Finds effects left in `executing` state and marks their outcome unknown.
    ///
    /// The recovery sweep releases associated leases, blocks workflow runs
    /// whose effects need reconciliation, and appends a recovery event for each
    /// affected record. All updates occur in one transaction.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if any query, update, event serialization, or
    /// transaction commit fails.
    pub fn recover_unknown_effects(&self) -> Result<Vec<RecoveredRunRecord>, StorageError> {
        let transaction = self.connection.unchecked_transaction()?;
        let mut statement = transaction.prepare(
            "SELECT e.run_id, r.work_item_id, e.effect_id, e.kind FROM run_effects e
             JOIN runs r ON r.id = e.run_id WHERE e.state = 'executing'",
        )?;
        let mut records = statement
            .query_map([], |row| {
                Ok(RecoveredRunRecord {
                    run_id: row.get(0)?,
                    work_item_id: row.get(1)?,
                    effect_id: row.get(2)?,
                    kind: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        let mut agent_statement = transaction.prepare(
            "SELECT run_id, task_id, effect_id, kind FROM agent_run_effects
             WHERE state = 'executing'",
        )?;
        records.extend(
            agent_statement
                .query_map([], |row| {
                    Ok(RecoveredRunRecord {
                        run_id: row.get(0)?,
                        work_item_id: row.get(1)?,
                        effect_id: row.get(2)?,
                        kind: row.get(3)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?,
        );
        drop(agent_statement);
        for record in &records {
            if record.kind == "agent_task" {
                transaction.execute(
                    "DELETE FROM agent_run_leases WHERE run_id = ?1",
                    [&record.run_id],
                )?;
                transaction.execute(
                    "UPDATE agent_run_effects SET state = 'unknown',
                     completed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                     WHERE effect_id = ?1 AND run_id = ?2 AND state = 'executing'",
                    rusqlite::params![record.effect_id, record.run_id],
                )?;
            } else {
                transaction
                    .execute("DELETE FROM run_leases WHERE run_id = ?1", [&record.run_id])?;
                transaction.execute(
                    "UPDATE run_effects SET state = 'unknown', completed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                     WHERE effect_id = ?1 AND run_id = ?2 AND state = 'executing'",
                    rusqlite::params![record.effect_id, record.run_id],
                )?;
                transaction.execute(
                    "UPDATE runs SET status = 'blocked' WHERE id = ?1 AND status = 'running'",
                    [&record.run_id],
                )?;
            }
            let payload = serde_json::to_vec(&serde_json::json!({
                "run_id": record.run_id, "effect_id": record.effect_id,
                "reason": "recovery_unknown_effect"
            }))?;
            transaction.execute(
                "INSERT INTO events(task_id, event_type, payload) VALUES (?1, 'run.recovery.blocked', ?2)",
                rusqlite::params![record.work_item_id, payload],
            )?;
        }
        transaction.commit()?;
        Ok(records)
    }
}
