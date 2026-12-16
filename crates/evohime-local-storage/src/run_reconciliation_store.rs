use crate::{LocalDatabase, RunReconciliationRecord, StorageError};

impl LocalDatabase {
    /// Records the verified outcome of an agent-run side effect.
    ///
    /// The first reconciliation is stored transactionally. A successful
    /// reconciliation advances an `unknown` effect to `completed_success`;
    /// a blocked outcome leaves it unresolved. Repeating the operation returns
    /// the existing terminal record. A blocked record may advance on verified evidence.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] when the database transaction or record lookup
    /// fails.
    pub fn reconcile_agent_run_effect(
        &self,
        effect_id: &str,
        success: bool,
        verifier: &str,
        evidence_json: &[u8],
    ) -> Result<RunReconciliationRecord, StorageError> {
        let (reconciliation_state, next_effect_state) = if success {
            ("reconciled_success", Some("completed_success"))
        } else {
            ("reconciled_blocked", None)
        };
        self.reconcile_agent_run_effect_with_state(
            effect_id,
            reconciliation_state,
            next_effect_state,
            verifier,
            evidence_json,
        )
    }

    /// Records a verified terminal failure/stop outcome for an agent-run side effect.
    ///
    /// Advances an `unknown` effect to `completed_failure` so tasks that already
    /// recorded `task.failed`, `task.stopped`, or `task.cancelled` in the event
    /// journal do not remain stuck in `unknown` / `BLOCKED`.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] when the database transaction or record lookup
    /// fails.
    pub fn reconcile_agent_run_effect_terminal_failure(
        &self,
        effect_id: &str,
        verifier: &str,
        evidence_json: &[u8],
    ) -> Result<RunReconciliationRecord, StorageError> {
        self.reconcile_agent_run_effect_with_state(
            effect_id,
            "reconciled_failed",
            Some("completed_failure"),
            verifier,
            evidence_json,
        )
    }

    fn reconcile_agent_run_effect_with_state(
        &self,
        effect_id: &str,
        reconciliation_state: &str,
        next_effect_state: Option<&str>,
        verifier: &str,
        evidence_json: &[u8],
    ) -> Result<RunReconciliationRecord, StorageError> {
        let transaction = self.connection.unchecked_transaction()?;
        let inserted = transaction.execute(
            "INSERT INTO agent_run_reconciliations(
                effect_id, state, verifier, evidence_json
             ) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(effect_id) DO UPDATE SET
                 state = excluded.state, verifier = excluded.verifier,
                 evidence_json = excluded.evidence_json,
                 reconciled_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
             WHERE agent_run_reconciliations.state = 'reconciled_blocked'
               AND excluded.state IN ('reconciled_success', 'reconciled_failed')
               AND EXISTS (SELECT 1 FROM agent_run_effects WHERE effect_id = ?1 AND state = 'unknown')",
            rusqlite::params![effect_id, reconciliation_state, verifier, evidence_json],
        )? == 1;
        if inserted {
            if let Some(effect_state) = next_effect_state {
                transaction.execute(
                    "UPDATE agent_run_effects SET state = ?1,
                     result_hash = ?2 WHERE effect_id = ?3 AND state = 'unknown'",
                    rusqlite::params![effect_state, verifier, effect_id],
                )?;
            }
        }
        transaction.commit()?;
        self.connection
            .query_row(
                "SELECT effect_id, state, verifier, evidence_json, reconciled_at
                 FROM agent_run_reconciliations WHERE effect_id = ?1",
                [effect_id],
                |row| {
                    Ok(RunReconciliationRecord {
                        effect_id: row.get(0)?,
                        state: row.get(1)?,
                        verifier: row.get(2)?,
                        evidence_json: row.get(3)?,
                        reconciled_at: row.get(4)?,
                    })
                },
            )
            .map_err(Into::into)
    }

    /// Records the verified outcome of a workflow-run side effect.
    ///
    /// The first reconciliation is stored transactionally. A successful
    /// reconciliation advances an `unknown` effect to `completed_success`;
    /// a blocked outcome remains unresolved. Existing evidence is preserved
    /// when the same terminal effect is reconciled again; a blocked record may advance.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] when the database transaction or record lookup
    /// fails.
    pub fn reconcile_run_effect(
        &self,
        effect_id: &str,
        success: bool,
        verifier: &str,
        evidence_json: &[u8],
    ) -> Result<RunReconciliationRecord, StorageError> {
        let state = if success {
            "reconciled_success"
        } else {
            "reconciled_blocked"
        };
        let transaction = self.connection.unchecked_transaction()?;
        let inserted = transaction.execute(
            "INSERT INTO run_reconciliations(effect_id, state, verifier, evidence_json)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(effect_id) DO UPDATE SET
                 state = excluded.state, verifier = excluded.verifier,
                 evidence_json = excluded.evidence_json,
                 reconciled_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
             WHERE run_reconciliations.state = 'reconciled_blocked'
               AND excluded.state = 'reconciled_success'
               AND EXISTS (SELECT 1 FROM run_effects WHERE effect_id = ?1 AND state = 'unknown')",
            rusqlite::params![effect_id, state, verifier, evidence_json],
        )? == 1;
        if inserted && success {
            transaction.execute(
                "UPDATE run_effects SET state = 'completed_success', result_hash = ?1
                 WHERE effect_id = ?2 AND state = 'unknown'",
                rusqlite::params![verifier, effect_id],
            )?;
        }
        transaction.commit()?;
        self.connection
            .query_row(
                "SELECT effect_id, state, verifier, evidence_json, reconciled_at
                 FROM run_reconciliations WHERE effect_id = ?1",
                [effect_id],
                |row| {
                    Ok(RunReconciliationRecord {
                        effect_id: row.get(0)?,
                        state: row.get(1)?,
                        verifier: row.get(2)?,
                        evidence_json: row.get(3)?,
                        reconciled_at: row.get(4)?,
                    })
                },
            )
            .map_err(Into::into)
    }
}
