use crate::{
    LocalDatabase, RecoveredRunRecord, RecoveryState, RecoveryTransitionInput, RunRecoveryRecord,
    StorageError,
};
use rusqlite::OptionalExtension;

impl LocalDatabase {
    /// Persists the next verified recovery decision for a workflow run.
    ///
    /// Transitions follow `Recovering → Reconciling → terminal`; each record
    /// includes bounded verifier/evidence data and an idempotency key. A
    /// matching replay returns the original record.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] for invalid transitions, conflicting key reuse,
    /// invalid fields, or transaction failure.
    pub fn transition_recovery(
        &self,
        input: RecoveryTransitionInput<'_>,
    ) -> Result<RunRecoveryRecord, StorageError> {
        let RecoveryTransitionInput {
            run_id,
            next,
            effect_id,
            idempotency_key,
            verifier,
            evidence_json,
            decision,
        } = input;
        const MAX_TEXT: usize = 256;
        const MAX_EVIDENCE_BYTES: usize = 64 * 1024;
        for (field, value) in [
            ("run_id", run_id),
            ("effect_id", effect_id),
            ("idempotency_key", idempotency_key),
            ("verifier", verifier),
            ("decision", decision),
        ] {
            if value.trim().is_empty() || value.chars().count() > MAX_TEXT {
                return Err(StorageError::InvalidRecovery(format!(
                    "{field} is empty or exceeds {MAX_TEXT} characters"
                )));
            }
        }
        if evidence_json.len() > MAX_EVIDENCE_BYTES {
            return Err(StorageError::InvalidRecovery(format!(
                "evidence exceeds {MAX_EVIDENCE_BYTES} bytes"
            )));
        }

        let transaction = self.connection.unchecked_transaction()?;
        let current = transaction
            .query_row(
                "SELECT id, run_id, state, effect_id, idempotency_key, verifier, evidence_json, decision, created_at
                 FROM run_recovery WHERE run_id = ?1 AND effect_id = ?2 ORDER BY id DESC LIMIT 1",
                rusqlite::params![run_id, effect_id],
                |row| {
                    Ok(RunRecoveryRecord {
                        id: row.get(0)?,
                        run_id: row.get(1)?,
                        state: RecoveryState::parse(&row.get::<_, String>(2)?).map_err(|_| rusqlite::Error::InvalidQuery)?,
                        effect_id: row.get(3)?,
                        idempotency_key: row.get(4)?,
                        verifier: row.get(5)?,
                        evidence_json: row.get(6)?,
                        decision: row.get(7)?,
                        created_at: row.get(8)?,
                    })
                },
            )
            .optional()?;
        if let Some(record) = &current {
            if record.idempotency_key == idempotency_key {
                if record.state == next {
                    transaction.commit()?;
                    return Ok(record.clone());
                }
                return Err(StorageError::InvalidRecovery(format!(
                    "idempotency key {} was already used for {:?}",
                    idempotency_key, record.state
                )));
            }
        }
        let current_state = current.as_ref().map(|record| record.state);
        let verified_resolution = if current_state == Some(RecoveryState::Blocked)
            && matches!(next, RecoveryState::Resumable | RecoveryState::Failed)
            && current
                .as_ref()
                .is_some_and(|record| record.effect_id == effect_id)
        {
            let (effect_state, reconciliation_state) = if next == RecoveryState::Resumable {
                ("completed_success", "reconciled_success")
            } else {
                ("completed_failure", "reconciled_failed")
            };
            transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM run_effects e
                 JOIN run_reconciliations r ON r.effect_id = e.effect_id
                 WHERE e.effect_id = ?1 AND e.run_id = ?2 AND e.state = ?3 AND r.state = ?4)",
                rusqlite::params![effect_id, run_id, effect_state, reconciliation_state],
                |row| row.get::<_, bool>(0),
            )?
        } else {
            false
        };
        let valid = verified_resolution
            || match (current_state, next) {
                (None, RecoveryState::Recovering) => true,
                (Some(RecoveryState::Recovering), RecoveryState::Reconciling) => true,
                (Some(RecoveryState::Reconciling), state) if state.is_terminal() => true,
                (Some(state), next) if state == next && state.is_terminal() => true,
                _ => false,
            };
        if !valid {
            return Err(StorageError::InvalidRecovery(format!(
                "cannot transition from {:?} to {:?}",
                current_state, next
            )));
        }

        transaction.execute(
            "INSERT INTO run_recovery(run_id, state, effect_id, idempotency_key, verifier, evidence_json, decision)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                run_id,
                next.as_str(),
                effect_id,
                idempotency_key,
                verifier,
                evidence_json,
                decision,
            ],
        )?;
        let work_item_id: String = transaction.query_row(
            "SELECT work_item_id FROM runs WHERE id = ?1",
            [run_id],
            |row| row.get(0),
        )?;
        let payload = serde_json::to_vec(&serde_json::json!({
            "run_id": run_id,
            "effect_id": effect_id,
            "idempotency_key": idempotency_key,
            "verifier": verifier,
            "evidence": serde_json::from_slice::<serde_json::Value>(evidence_json)
                .unwrap_or_else(|_| serde_json::json!({"raw_bytes": evidence_json})),
            "decision": decision,
            "state": next.as_str(),
        }))?;
        transaction.execute(
            "INSERT INTO events(task_id, event_type, payload) VALUES (?1, 'run.recovery.decision', ?2)",
            rusqlite::params![work_item_id, payload],
        )?;
        let record = transaction.query_row(
            "SELECT id, run_id, state, effect_id, idempotency_key, verifier, evidence_json, decision, created_at
             FROM run_recovery WHERE run_id = ?1 AND effect_id = ?2 ORDER BY id DESC LIMIT 1",
            rusqlite::params![run_id, effect_id],
            |row| {
                Ok(RunRecoveryRecord {
                    id: row.get(0)?,
                    run_id: row.get(1)?,
                    state: RecoveryState::parse(&row.get::<_, String>(2)?).map_err(|_| rusqlite::Error::InvalidQuery)?,
                    effect_id: row.get(3)?,
                    idempotency_key: row.get(4)?,
                    verifier: row.get(5)?,
                    evidence_json: row.get(6)?,
                    decision: row.get(7)?,
                    created_at: row.get(8)?,
                })
            },
        )?;
        transaction.commit()?;
        Ok(record)
    }

    /// Persists a verified recovery decision for an agent-run effect.
    ///
    /// Uses the agent recovery ledger and the same bounded, idempotent state
    /// transitions as [`Self::transition_recovery`].
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] for invalid transitions, conflicting key reuse,
    /// invalid fields, or transaction failure.
    pub fn transition_agent_recovery(
        &self,
        input: RecoveryTransitionInput<'_>,
    ) -> Result<RunRecoveryRecord, StorageError> {
        let RecoveryTransitionInput {
            run_id,
            next,
            effect_id,
            idempotency_key,
            verifier,
            evidence_json,
            decision,
        } = input;
        const MAX_TEXT: usize = 256;
        const MAX_EVIDENCE_BYTES: usize = 64 * 1024;
        for (field, value) in [
            ("run_id", run_id),
            ("effect_id", effect_id),
            ("idempotency_key", idempotency_key),
            ("verifier", verifier),
            ("decision", decision),
        ] {
            if value.trim().is_empty() || value.chars().count() > MAX_TEXT {
                return Err(StorageError::InvalidRecovery(format!(
                    "{field} is empty or exceeds {MAX_TEXT} characters"
                )));
            }
        }
        if evidence_json.len() > MAX_EVIDENCE_BYTES {
            return Err(StorageError::InvalidRecovery(format!(
                "evidence exceeds {MAX_EVIDENCE_BYTES} bytes"
            )));
        }

        let transaction = self.connection.unchecked_transaction()?;
        let current = transaction
            .query_row(
                "SELECT id, run_id, state, effect_id, idempotency_key, verifier,
                 evidence_json, decision, created_at
                 FROM agent_run_recovery WHERE run_id = ?1 ORDER BY id DESC LIMIT 1",
                [run_id],
                |row| {
                    Ok(RunRecoveryRecord {
                        id: row.get(0)?,
                        run_id: row.get(1)?,
                        state: RecoveryState::parse(&row.get::<_, String>(2)?)
                            .map_err(|_| rusqlite::Error::InvalidQuery)?,
                        effect_id: row.get(3)?,
                        idempotency_key: row.get(4)?,
                        verifier: row.get(5)?,
                        evidence_json: row.get(6)?,
                        decision: row.get(7)?,
                        created_at: row.get(8)?,
                    })
                },
            )
            .optional()?;
        if let Some(record) = &current {
            if record.idempotency_key == idempotency_key {
                if record.state == next {
                    transaction.commit()?;
                    return Ok(record.clone());
                }
                return Err(StorageError::InvalidRecovery(format!(
                    "idempotency key {} was already used for {:?}",
                    idempotency_key, record.state
                )));
            }
        }
        let current_state = current.as_ref().map(|record| record.state);
        let verified_resolution = if current_state == Some(RecoveryState::Blocked)
            && matches!(next, RecoveryState::Resumable | RecoveryState::Failed)
            && current
                .as_ref()
                .is_some_and(|record| record.effect_id == effect_id)
        {
            let (effect_state, reconciliation_state) = if next == RecoveryState::Resumable {
                ("completed_success", "reconciled_success")
            } else {
                ("completed_failure", "reconciled_failed")
            };
            transaction.query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_run_effects e
                 JOIN agent_run_reconciliations r ON r.effect_id = e.effect_id
                 WHERE e.effect_id = ?1 AND e.run_id = ?2 AND e.state = ?3 AND r.state = ?4)",
                rusqlite::params![effect_id, run_id, effect_state, reconciliation_state],
                |row| row.get::<_, bool>(0),
            )?
        } else {
            false
        };
        let valid = verified_resolution
            || match (current_state, next) {
                (None, RecoveryState::Recovering) => true,
                (Some(RecoveryState::Recovering), RecoveryState::Reconciling) => true,
                (Some(RecoveryState::Reconciling), state) if state.is_terminal() => true,
                (Some(state), next) if state == next && state.is_terminal() => true,
                _ => false,
            };
        if !valid {
            return Err(StorageError::InvalidRecovery(format!(
                "cannot transition agent run from {:?} to {:?}",
                current_state, next
            )));
        }

        transaction.execute(
            "INSERT INTO agent_run_recovery(
                run_id, state, effect_id, idempotency_key, verifier, evidence_json, decision
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                run_id,
                next.as_str(),
                effect_id,
                idempotency_key,
                verifier,
                evidence_json,
                decision,
            ],
        )?;
        let task_id: String = transaction.query_row(
            "SELECT task_id FROM agent_run_effects WHERE run_id = ?1",
            [run_id],
            |row| row.get(0),
        )?;
        let payload = serde_json::to_vec(&serde_json::json!({
            "run_id": run_id,
            "effect_id": effect_id,
            "idempotency_key": idempotency_key,
            "verifier": verifier,
            "evidence": serde_json::from_slice::<serde_json::Value>(evidence_json)
                .unwrap_or_else(|_| serde_json::json!({"raw_bytes": evidence_json})),
            "decision": decision,
            "state": next.as_str(),
        }))?;
        transaction.execute(
            "INSERT INTO events(task_id, event_type, payload) VALUES (?1, 'run.recovery.decision', ?2)",
            rusqlite::params![task_id, payload],
        )?;
        let record = transaction.query_row(
            "SELECT id, run_id, state, effect_id, idempotency_key, verifier,
             evidence_json, decision, created_at
             FROM agent_run_recovery WHERE run_id = ?1 ORDER BY id DESC LIMIT 1",
            [run_id],
            |row| {
                Ok(RunRecoveryRecord {
                    id: row.get(0)?,
                    run_id: row.get(1)?,
                    state: RecoveryState::parse(&row.get::<_, String>(2)?)
                        .map_err(|_| rusqlite::Error::InvalidQuery)?,
                    effect_id: row.get(3)?,
                    idempotency_key: row.get(4)?,
                    verifier: row.get(5)?,
                    evidence_json: row.get(6)?,
                    decision: row.get(7)?,
                    created_at: row.get(8)?,
                })
            },
        )?;
        transaction.commit()?;
        Ok(record)
    }

    /// Returns `unknown` agent-run effects whose latest recovery state is `BLOCKED`.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if the SQLite query fails.
    pub fn stale_blocked_agent_runs(&self) -> Result<Vec<RecoveredRunRecord>, StorageError> {
        let mut statement = self.connection.prepare(
            "SELECT e.run_id, e.task_id, e.effect_id, e.kind
             FROM agent_run_effects e
             JOIN agent_run_recovery r ON r.run_id = e.run_id
             WHERE e.state = 'unknown'
               AND r.id = (SELECT MAX(r2.id) FROM agent_run_recovery r2 WHERE r2.run_id = e.run_id)
               AND r.state = 'BLOCKED'",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok(RecoveredRunRecord {
                    run_id: row.get(0)?,
                    work_item_id: row.get(1)?,
                    effect_id: row.get(2)?,
                    kind: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Resolves a previously `BLOCKED` agent run as `FAILED` when a durable
    /// terminal failure/stop event is later confirmed in the event journal.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] when the SQLite transaction or query fails.
    pub fn resolve_blocked_agent_run_as_failed(
        &self,
        run_id: &str,
        effect_id: &str,
        idempotency_key: &str,
        verifier: &str,
        evidence_json: &[u8],
    ) -> Result<Option<RunRecoveryRecord>, StorageError> {
        let transaction = self.connection.unchecked_transaction()?;
        let current_state: Option<String> = transaction
            .query_row(
                "SELECT state FROM agent_run_recovery WHERE run_id = ?1 ORDER BY id DESC LIMIT 1",
                [run_id],
                |row| row.get(0),
            )
            .optional()?;
        if current_state.as_deref() != Some(RecoveryState::Blocked.as_str()) {
            transaction.commit()?;
            return Ok(None);
        }

        transaction.execute(
            "UPDATE agent_run_effects SET state = 'completed_failure', result_hash = ?1
             WHERE effect_id = ?2 AND state = 'unknown'",
            rusqlite::params![verifier, effect_id],
        )?;
        transaction.execute(
            "UPDATE agent_run_reconciliations
             SET state = 'reconciled_failed', verifier = ?1, evidence_json = ?2
             WHERE effect_id = ?3 AND state = 'reconciled_blocked'",
            rusqlite::params![verifier, evidence_json, effect_id],
        )?;
        transaction.execute(
            "INSERT INTO agent_run_recovery(
                run_id, state, effect_id, idempotency_key, verifier, evidence_json, decision
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'failed')",
            rusqlite::params![
                run_id,
                RecoveryState::Failed.as_str(),
                effect_id,
                idempotency_key,
                verifier,
                evidence_json,
            ],
        )?;
        let task_id: String = transaction.query_row(
            "SELECT task_id FROM agent_run_effects WHERE run_id = ?1",
            [run_id],
            |row| row.get(0),
        )?;
        let payload = serde_json::to_vec(&serde_json::json!({
            "run_id": run_id,
            "effect_id": effect_id,
            "idempotency_key": idempotency_key,
            "verifier": verifier,
            "evidence": serde_json::from_slice::<serde_json::Value>(evidence_json)
                .unwrap_or_else(|_| serde_json::json!({"raw_bytes": evidence_json})),
            "decision": "failed",
            "state": RecoveryState::Failed.as_str(),
        }))?;
        transaction.execute(
            "INSERT INTO events(task_id, event_type, payload) VALUES (?1, 'run.recovery.decision', ?2)",
            rusqlite::params![task_id, payload],
        )?;
        let record = transaction.query_row(
            "SELECT id, run_id, state, effect_id, idempotency_key, verifier,
             evidence_json, decision, created_at
             FROM agent_run_recovery WHERE run_id = ?1 ORDER BY id DESC LIMIT 1",
            [run_id],
            |row| {
                Ok(RunRecoveryRecord {
                    id: row.get(0)?,
                    run_id: row.get(1)?,
                    state: RecoveryState::parse(&row.get::<_, String>(2)?)
                        .map_err(|_| rusqlite::Error::InvalidQuery)?,
                    effect_id: row.get(3)?,
                    idempotency_key: row.get(4)?,
                    verifier: row.get(5)?,
                    evidence_json: row.get(6)?,
                    decision: row.get(7)?,
                    created_at: row.get(8)?,
                })
            },
        )?;
        transaction.commit()?;
        Ok(Some(record))
    }

    /// Returns the latest agent-effect recovery record for a run, if present.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if the SQLite query fails.
    pub fn latest_agent_recovery(
        &self,
        run_id: &str,
    ) -> Result<Option<RunRecoveryRecord>, StorageError> {
        self.connection
            .query_row(
                "SELECT id, run_id, state, effect_id, idempotency_key, verifier,
                 evidence_json, decision, created_at
                 FROM agent_run_recovery WHERE run_id = ?1 ORDER BY id DESC LIMIT 1",
                [run_id],
                |row| {
                    Ok(RunRecoveryRecord {
                        id: row.get(0)?,
                        run_id: row.get(1)?,
                        state: RecoveryState::parse(&row.get::<_, String>(2)?)
                            .map_err(|_| rusqlite::Error::InvalidQuery)?,
                        effect_id: row.get(3)?,
                        idempotency_key: row.get(4)?,
                        verifier: row.get(5)?,
                        evidence_json: row.get(6)?,
                        decision: row.get(7)?,
                        created_at: row.get(8)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Returns the latest workflow-effect recovery record for a run, if present.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if the SQLite query fails.
    pub fn latest_recovery(&self, run_id: &str) -> Result<Option<RunRecoveryRecord>, StorageError> {
        self.connection
            .query_row(
                "SELECT id, run_id, state, effect_id, idempotency_key, verifier, evidence_json, decision, created_at
                 FROM run_recovery WHERE run_id = ?1 ORDER BY id DESC LIMIT 1",
                [run_id],
                |row| {
                    Ok(RunRecoveryRecord {
                        id: row.get(0)?,
                        run_id: row.get(1)?,
                        state: RecoveryState::parse(&row.get::<_, String>(2)?).map_err(|_| rusqlite::Error::InvalidQuery)?,
                        effect_id: row.get(3)?,
                        idempotency_key: row.get(4)?,
                        verifier: row.get(5)?,
                        evidence_json: row.get(6)?,
                        decision: row.get(7)?,
                        created_at: row.get(8)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Returns the latest recovery decision for one workflow effect.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if the SQLite query fails.
    pub fn latest_recovery_for_effect(
        &self,
        run_id: &str,
        effect_id: &str,
    ) -> Result<Option<RunRecoveryRecord>, StorageError> {
        self.connection
            .query_row(
                "SELECT id, run_id, state, effect_id, idempotency_key, verifier, evidence_json, decision, created_at
                 FROM run_recovery WHERE run_id = ?1 AND effect_id = ?2 ORDER BY id DESC LIMIT 1",
                rusqlite::params![run_id, effect_id],
                |row| {
                    Ok(RunRecoveryRecord {
                        id: row.get(0)?,
                        run_id: row.get(1)?,
                        state: RecoveryState::parse(&row.get::<_, String>(2)?).map_err(|_| rusqlite::Error::InvalidQuery)?,
                        effect_id: row.get(3)?,
                        idempotency_key: row.get(4)?,
                        verifier: row.get(5)?,
                        evidence_json: row.get(6)?,
                        decision: row.get(7)?,
                        created_at: row.get(8)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }
}
