use super::*;

impl IpcBridge {
    pub(crate) async fn dispatch_team_sop_protocols(
        &self,
        request: generated::TeamSopProtocolsCommand,
    ) -> serde_json::Value {
        use crate::team_sop_protocols::{TeamProtocol, TeamSopError, CONTRACT_VERSION};
        if request.schema_version != CONTRACT_VERSION
            || request.request_id.is_empty()
            || request.owner_scope.is_empty()
            || request.idempotency_key.is_empty()
            || request.payload.len() > 64 * 1024
        {
            return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"rejected","state":"unknown","error_code":"invalid_request","projection_json":{"raw_payload":false}});
        }
        let mut registry = self.team_sop.lock().await;
        let mut session_id = String::new();
        let mut state = "pinned".to_owned();
        let mut version = 0_u64;
        let mut projection = serde_json::json!({"schema_version":1,"protocol_count":registry.protocols.len(),"session_count":registry.sessions.len(),"raw_payload":false,"credentials":false});
        let result: Result<(), TeamSopError> = (|| match request.operation.as_str() {
            "list" => Ok(()),
            "create" | "revise" => {
                let payload: TeamProtocol = serde_json::from_slice(&request.payload)
                    .map_err(|_| TeamSopError::Invalid("payload"))?;
                let saved = if request.operation == "create" {
                    registry.create(payload, &request.idempotency_key)?
                } else {
                    registry.revise(payload, request.expected_version, &request.idempotency_key)?
                };
                let hash = saved.content_hash.clone();
                if let Ok(database) = self.journal.database().try_lock() {
                    let json = serde_json::to_vec(&saved).unwrap_or_default();
                    let _ = evohime_local_storage::team_sop_protocols_store::save_protocol(
                        database.connection(),
                        &saved.id,
                        saved.version,
                        &hash,
                        &json,
                        chrono::Utc::now().timestamp_millis(),
                    );
                }
                projection = serde_json::json!({"schema_version":1,"protocol_id":saved.id,"protocol_version":saved.version,"content_hash":hash,"participant_count":saved.participants.len(),"phase_count":saved.phases.len(),"handoff_count":saved.handoffs.len(),"raw_payload":false});
                Ok(())
            }
            "start" => {
                let p: TeamSopSessionPayload = serde_json::from_slice(&request.payload)
                    .map_err(|_| TeamSopError::Invalid("payload"))?;
                session_id = p.session_id;
                let protocol_id = p
                    .protocol_id
                    .as_deref()
                    .ok_or(TeamSopError::Invalid("protocol_id"))?;
                let protocol_version = p
                    .protocol_version
                    .ok_or(TeamSopError::Invalid("protocol_version"))?;
                let s = registry.start(
                    session_id.clone(),
                    protocol_id,
                    protocol_version,
                    p.workflow_run_id,
                )?;
                version = s.version;
                state = format!("{:?}", s.status).to_lowercase();
                projection = serde_json::json!({"schema_version":1,"session_id":s.id,"protocol_id":s.snapshot.protocol_id,"protocol_version":s.snapshot.version,"content_hash":s.snapshot.content_hash,"current_phase":s.current_phase,"completed_phase_count":s.completed_phases.len(),"review_iterations":s.review_iterations,"state":state,"version":s.version,"raw_payload":false});
                Ok(())
            }
            "advance" => {
                let p: TeamSopSessionPayload = serde_json::from_slice(&request.payload)
                    .map_err(|_| TeamSopError::Invalid("payload"))?;
                session_id = p.session_id;
                let s = registry.advance(&session_id, request.expected_version)?;
                version = s.version;
                state = format!("{:?}", s.status).to_lowercase();
                projection = serde_json::json!({"schema_version":1,"session_id":s.id,"protocol_id":s.snapshot.protocol_id,"protocol_version":s.snapshot.version,"content_hash":s.snapshot.content_hash,"current_phase":s.current_phase,"completed_phase_count":s.completed_phases.len(),"review_iterations":s.review_iterations,"state":state,"version":s.version,"raw_payload":false});
                Ok(())
            }
            "cancel" => {
                let p: TeamSopSessionPayload = serde_json::from_slice(&request.payload)
                    .map_err(|_| TeamSopError::Invalid("payload"))?;
                session_id = p.session_id;
                let s = registry.cancel(&session_id)?;
                version = s.version;
                state = "cancelled".into();
                projection = serde_json::json!({"schema_version":1,"session_id":s.id,"state":state,"version":s.version,"raw_payload":false});
                Ok(())
            }
            "review" | "revise_session" => {
                let p: TeamSopSessionPayload = serde_json::from_slice(&request.payload)
                    .map_err(|_| TeamSopError::Invalid("payload"))?;
                session_id = p.session_id;
                let s = registry.review(
                    &session_id,
                    request.expected_version,
                    request.operation == "revise_session",
                )?;
                version = s.version;
                state = format!("{:?}", s.status);
                projection = serde_json::json!({"schema_version":1,"session_id":s.id,"current_phase":s.current_phase,"review_iterations":s.review_iterations,"state":state,"version":s.version,"raw_payload":false});
                Ok(())
            }
            _ => Err(TeamSopError::Invalid("unsupported_operation")),
        })();
        let (status, error_code) = match result {
            Ok(()) => ("ok".to_owned(), String::new()),
            Err(e) => ("rejected".to_owned(), e.to_string()),
        };
        if status == "ok" && !session_id.is_empty() {
            if let Some(session) = registry.sessions.get(&session_id) {
                if let Ok(database) = self.journal.database().try_lock() {
                    let snapshot = serde_json::to_vec(&session.snapshot).unwrap_or_default();
                    let state = format!("{:?}", session.status).to_lowercase();
                    let _ = evohime_local_storage::team_sop_protocols_store::save_session(
                        database.connection(),
                        evohime_local_storage::team_sop_protocols_store::SaveSessionInput {
                            id: &session.id,
                            protocol_id: &session.snapshot.protocol_id,
                            protocol_version: session.snapshot.version,
                            hash: &session.snapshot.content_hash,
                            snapshot: &snapshot,
                            status: &state,
                            phase: &session.current_phase,
                            version: session.version,
                            now_ms: chrono::Utc::now().timestamp_millis(),
                        },
                    );
                }
            }
        }
        serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":status,"session_id":session_id,"version":version,"state":state,"error_code":error_code,"projection_json":projection})
    }

    pub(crate) async fn write_team_sop_protocols_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: TeamSopProtocolsResponse = serde_json::from_slice(&payload)?;
        let result = generated::TeamSopProtocolsEvent {
            schema_version: 1,
            request_id: value.request_id,
            operation: value.operation,
            status: value.status,
            session_id: value.session_id,
            version: value.version,
            state: value.state,
            error_code: value.error_code,
            projection_json: serde_json::to_vec(&value.projection_json)?,
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: "team_sop_protocols.result".into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(generated::event_envelope::Event::TeamSopProtocols(result)),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn dispatch_external_coding_agent_adapter(
        &self,
        request: generated::ExternalCodingAgentAdapterCommand,
    ) -> serde_json::Value {
        use evohime_service_contract::{
            EXTERNAL_AGENT_CONTRACT_ID, EXTERNAL_AGENT_CONTRACT_VERSION,
        };
        if request.schema_version != EXTERNAL_AGENT_CONTRACT_VERSION
            || request.request_id.is_empty()
            || request.owner_scope.is_empty()
            || request.idempotency_key.is_empty()
            || request.payload.len() > 64 * 1024
        {
            return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"rejected","state":"unavailable","error_code":"invalid_request","projection_json":{"raw_payload":false}});
        }
        let unavailable = || serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"unavailable","state":"unavailable","protocol":EXTERNAL_AGENT_CONTRACT_ID,"control_level":"supervised_opaque","error_code":"service_module_unavailable:remote.external_agent_op","projection_json":{"raw_payload":false}});
        let service_error = |error: String| serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"rejected","state":"unavailable","protocol":EXTERNAL_AGENT_CONTRACT_ID,"control_level":"supervised_opaque","error_code":error,"projection_json":{"raw_payload":false}});
        // External-agent lifecycle state and A2A transitions live in the
        // isolated remote-a2a service; Core validates the envelope, executes
        // the supervised launch, persists returned store operations in SQLite,
        // and reports typed unavailability when the module is not ready.
        let service_op = if request.operation == "start" {
            "start_check"
        } else {
            request.operation.as_str()
        };
        let service_payload = serde_json::json!({
            "operation": service_op,
            "request_id": request.request_id,
            "now_ms": chrono::Utc::now().timestamp_millis(),
            "payload_bytes": request.payload,
        });
        let invocation = self
            .module_registry
            .invoke_if_ready(
                format!("external-agent-{}", request.request_id),
                "remote.external_agent_op",
                service_payload,
                None,
                |_| Ok(()),
            )
            .await;
        let mut response = match invocation {
            None => return unavailable(),
            Some(Err(error)) => return service_error(error.to_string()),
            Some(Ok(value)) => value,
        };
        if request.operation == "start"
            && response.get("status").and_then(|value| value.as_str()) == Some("needs_supervisor")
        {
            let projection = response.get("projection_json").cloned().unwrap_or_default();
            let run_id = projection
                .get("run_id")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string();
            let conversation_id = projection
                .get("conversation_id")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string();
            let executable_ref = projection
                .get("executable_ref")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string();
            #[cfg(windows)]
            let supervisor_result = crate::analysis_kernel::supervisor_command(
                serde_json::json!({"op":"external_agent_start","run_id":&run_id,"executable_ref":&executable_ref}),
            )
            .await;
            #[cfg(not(windows))]
            let supervisor_result: Result<serde_json::Value, String> =
                Err("unsupported_platform".into());
            let supervisor_accepted = supervisor_result
                .ok()
                .and_then(|value| value.get("accepted").and_then(serde_json::Value::as_bool))
                .unwrap_or(false);
            let commit = self
                .module_registry
                .invoke_if_ready(
                    format!("external-agent-commit-{}", request.request_id),
                    "remote.external_agent_op",
                    serde_json::json!({
                        "operation": "start_commit",
                        "request_id": request.request_id,
                        "now_ms": chrono::Utc::now().timestamp_millis(),
                        "run_id": run_id,
                        "conversation_id": conversation_id,
                        "supervisor_accepted": supervisor_accepted,
                    }),
                    None,
                    |_| Ok(()),
                )
                .await;
            response = match commit {
                None => return unavailable(),
                Some(Err(error)) => return service_error(error.to_string()),
                Some(Ok(value)) => value,
            };
        }
        if let Some(store_op) = response.get("store_op").cloned() {
            self.execute_remote_a2a_store_op(&store_op).await;
        }
        if request.operation == "start" || request.operation == "cancel" {
            let projection = response.get("projection_json").cloned().unwrap_or_default();
            let run_id = projection
                .get("run_id")
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            let conversation_id = projection
                .get("conversation_id")
                .and_then(|value| value.as_str())
                .unwrap_or_default();
            if !run_id.is_empty() && !conversation_id.is_empty() {
                if let Ok(database) = self.journal.database().try_lock() {
                    let state = response
                        .get("state")
                        .and_then(|value| value.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let status = response
                        .get("status")
                        .and_then(|value| value.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let _ = evohime_local_storage::external_coding_agent_adapter_store::record_event(
                        database.connection(),
                        evohime_local_storage::external_coding_agent_adapter_store::RecordEventInput {
                            conversation_id,
                            run_id,
                            state: &state,
                            outcome: &status,
                            correlation_id: &request.request_id,
                            idempotency_key: &request.idempotency_key,
                            now_ms: chrono::Utc::now().timestamp_millis(),
                        },
                    );
                }
            }
        }
        response
    }

    /// Persists one `store_op` returned by the remote-a2a service in Core-owned
    /// SQLite. The service owns the state machine; Core owns the durable store.
    async fn execute_remote_a2a_store_op(&self, op: &serde_json::Value) {
        use evohime_local_storage::external_agent_a2a_store as store;
        let Ok(database) = self.journal.database().try_lock() else {
            return;
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let field_str = |name: &str| {
            op.get(name)
                .and_then(|value| value.as_str())
                .unwrap_or_default()
        };
        match op.get("kind").and_then(|value| value.as_str()) {
            Some("upsert_profile") => {
                let _ = store::upsert_profile(
                    database.connection(),
                    store::A2aProfileInput {
                        profile_id: field_str("profile_id"),
                        revision: op
                            .get("revision")
                            .and_then(|value| value.as_u64())
                            .unwrap_or_default(),
                        display_name: field_str("display_name"),
                        protocol_kind: field_str("protocol_kind"),
                        endpoint_origin: field_str("endpoint_origin"),
                        allow_loopback: op
                            .get("allow_loopback")
                            .and_then(|value| value.as_bool())
                            .unwrap_or_default(),
                        allowed_ports_json: field_str("allowed_ports_json"),
                        auth_profile_ref: op
                            .get("auth_profile_ref")
                            .and_then(|value| value.as_str()),
                        skill_allowlist_json: field_str("skill_allowlist_json"),
                        capability_allowlist_json: field_str("capability_allowlist_json"),
                        privacy_ceiling: field_str("privacy_ceiling"),
                        concurrency_limit: op
                            .get("concurrency_limit")
                            .and_then(|value| value.as_u64())
                            .unwrap_or_default() as u32,
                        enabled: op
                            .get("enabled")
                            .and_then(|value| value.as_bool())
                            .unwrap_or_default(),
                        content_hash: field_str("content_hash"),
                        now_ms,
                    },
                );
            }
            Some("insert_card_snapshot") => {
                let _ = store::insert_card_snapshot(
                    database.connection(),
                    store::A2aCardSnapshotInput {
                        profile_id: field_str("profile_id"),
                        profile_revision: op
                            .get("profile_revision")
                            .and_then(|value| value.as_u64())
                            .unwrap_or_default(),
                        normalized_hash: field_str("normalized_hash"),
                        raw_hash: field_str("raw_hash"),
                        origin: field_str("origin"),
                        protocol_version: op
                            .get("protocol_version")
                            .and_then(|value| value.as_u64())
                            .unwrap_or_default() as u32,
                        fetched_at_ms: op
                            .get("fetched_at_ms")
                            .and_then(|value| value.as_i64())
                            .unwrap_or_default(),
                        expires_at_ms: op
                            .get("expires_at_ms")
                            .and_then(|value| value.as_i64())
                            .unwrap_or_default(),
                        supports_streaming: op
                            .get("supports_streaming")
                            .and_then(|value| value.as_bool())
                            .unwrap_or_default(),
                        skills_json: field_str("skills_json"),
                        schema_hashes_json: field_str("schema_hashes_json"),
                        auth_schemes_json: field_str("auth_schemes_json"),
                        now_ms,
                    },
                );
            }
            Some("upsert_task_binding") => {
                let _ = store::upsert_task_binding(
                    database.connection(),
                    store::A2aTaskBindingInput {
                        binding_id: field_str("binding_id"),
                        delegation_id: field_str("delegation_id"),
                        remote_task_id: op.get("remote_task_id").and_then(|value| value.as_str()),
                        state: field_str("state"),
                        reconciliation: field_str("reconciliation"),
                        attempt: op
                            .get("attempt")
                            .and_then(|value| value.as_u64())
                            .unwrap_or_default() as u32,
                        idempotency_key: field_str("idempotency_key"),
                        request_hash: field_str("request_hash"),
                        capsule_hash: field_str("capsule_hash"),
                        policy_hash: field_str("policy_hash"),
                        revision: op
                            .get("revision")
                            .and_then(|value| value.as_u64())
                            .unwrap_or_default(),
                        created_at_ms: op
                            .get("created_at_ms")
                            .and_then(|value| value.as_i64())
                            .unwrap_or_default(),
                        updated_at_ms: op
                            .get("updated_at_ms")
                            .and_then(|value| value.as_i64())
                            .unwrap_or_default(),
                        content_hash: field_str("content_hash"),
                    },
                );
            }
            _ => {}
        }
    }

    pub(crate) async fn write_external_coding_agent_adapter_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: IpcResponseFields = serde_json::from_slice(&payload)?;
        let projection = serde_json::to_vec(&value.projection_json)?;
        let result = generated::ExternalCodingAgentAdapterEvent {
            schema_version: 1,
            request_id: value.request_id,
            operation: value.operation,
            status: value.status,
            state: value.state,
            conversation_id: value.projection_json["conversation_id"]
                .as_str()
                .unwrap_or_default()
                .into(),
            run_id: value.projection_json["run_id"]
                .as_str()
                .unwrap_or_default()
                .into(),
            protocol: value.protocol,
            control_level: value.control_level,
            snapshot_hash: String::new(),
            error_code: value.error_code,
            projection_json: projection,
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: "external_coding_agent_adapter.result".into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(generated::event_envelope::Event::ExternalCodingAgentAdapter(result)),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn dispatch_agent_client_protocol_bridge(
        &self,
        request: generated::AgentClientProtocolBridgeCommand,
    ) -> serde_json::Value {
        let invalid = || serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"rejected","state":"failed","error_code":"invalid_request","projection_json":{"raw_payload":false}});
        if request.schema_version != 1
            || request.request_id.is_empty()
            || request.owner_scope != "external-agent-acp"
            || request.idempotency_key.is_empty()
            || request.payload.len() > 64 * 1024
        {
            return invalid();
        }
        let unavailable = || serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"unavailable","state":"interrupted","protocol":"acp","error_code":"service_module_unavailable:remote.acp_bridge_op","projection_json":{"raw_payload":false,"credentials":false,"backend_class":"external_agent_backend","control_level":"supervised_opaque"}});
        // ACP session state and frame validation live in the isolated
        // remote-a2a service; Core runs the two-phase supervisor handoff and
        // persists the resulting session projection in SQLite.
        let service_op = match request.operation.as_str() {
            "start" => "start_check",
            "cancel" => "cancel_check",
            other => other,
        };
        let service_payload = serde_json::json!({
            "operation": service_op,
            "request_id": request.request_id,
            "expected_revision": request.expected_revision,
            "now_ms": chrono::Utc::now().timestamp_millis(),
            "payload_bytes": request.payload,
        });
        let invocation = self
            .module_registry
            .invoke_if_ready(
                format!("acp-bridge-{}", request.request_id),
                "remote.acp_bridge_op",
                service_payload,
                None,
                |_| Ok(()),
            )
            .await;
        let mut response = match invocation {
            None => return unavailable(),
            Some(Err(error)) => {
                return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"rejected","state":"failed","protocol":"acp","error_code":error.to_string(),"projection_json":{"raw_payload":false,"credentials":false,"backend_class":"external_agent_backend","control_level":"supervised_opaque"}});
            }
            Some(Ok(value)) => value,
        };
        let needs_supervisor =
            response.get("status").and_then(|value| value.as_str()) == Some("needs_supervisor");
        if (request.operation == "start" || request.operation == "cancel") && needs_supervisor {
            let projection = response.get("projection_json").cloned().unwrap_or_default();
            let session_id = projection
                .get("session_id")
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_string();
            let commit_op = if request.operation == "start" {
                #[cfg(windows)]
                let supervisor_result = crate::analysis_kernel::supervisor_command(
                    serde_json::json!({
                        "op": "external_agent_start",
                        "run_id": &session_id,
                        "executable_ref": projection.get("preset_id").and_then(|value| value.as_str()).unwrap_or_default(),
                    }),
                )
                .await;
                #[cfg(not(windows))]
                let supervisor_result: Result<serde_json::Value, String> =
                    Err("unsupported_platform".into());
                let supervisor_accepted = supervisor_result
                    .ok()
                    .and_then(|value| value.get("accepted").and_then(serde_json::Value::as_bool))
                    .unwrap_or(false);
                serde_json::json!({
                    "operation": "start_commit",
                    "request_id": request.request_id,
                    "now_ms": chrono::Utc::now().timestamp_millis(),
                    "session_id": session_id,
                    "preset_id": projection.get("preset_id").and_then(|value| value.as_str()).unwrap_or_default(),
                    "preset_revision": projection.get("preset_revision").and_then(|value| value.as_u64()).unwrap_or_default(),
                    "supervisor_accepted": supervisor_accepted,
                })
            } else {
                #[cfg(windows)]
                let supervisor_result = crate::analysis_kernel::supervisor_command(
                    serde_json::json!({"op":"external_agent_cancel","run_id":&session_id}),
                )
                .await
                .ok()
                .and_then(|value| value.get("accepted").and_then(serde_json::Value::as_bool))
                .unwrap_or(false);
                #[cfg(not(windows))]
                let supervisor_result = false;
                serde_json::json!({
                    "operation": "cancel_commit",
                    "request_id": request.request_id,
                    "now_ms": chrono::Utc::now().timestamp_millis(),
                    "session_id": session_id,
                    "supervisor_accepted": supervisor_result,
                })
            };
            let commit = self
                .module_registry
                .invoke_if_ready(
                    format!("acp-bridge-commit-{}", request.request_id),
                    "remote.acp_bridge_op",
                    commit_op,
                    None,
                    |_| Ok(()),
                )
                .await;
            response = match commit {
                None => return unavailable(),
                Some(Err(error)) => {
                    return serde_json::json!({"schema_version":1,"request_id":request.request_id,"operation":request.operation,"status":"rejected","state":"failed","protocol":"acp","error_code":error.to_string(),"projection_json":{"raw_payload":false,"credentials":false,"backend_class":"external_agent_backend","control_level":"supervised_opaque"}});
                }
                Some(Ok(value)) => value,
            };
            if request.operation == "start"
                && response.get("state").and_then(|value| value.as_str()) == Some("initialize")
            {
                let projection = response.get("projection_json").cloned().unwrap_or_default();
                let now_ms = chrono::Utc::now().timestamp_millis();
                if let Ok(database) = self.journal.database().try_lock() {
                    let _ = evohime_local_storage::external_coding_agent_adapter_store::upsert_acp_session_projection(
                        database.connection(),
                        evohime_local_storage::external_coding_agent_adapter_store::AcpSessionProjectionInput {
                            session_id: projection.get("session_id").and_then(|value| value.as_str()).unwrap_or_default(),
                            preset_id: projection.get("preset_id").and_then(|value| value.as_str()).unwrap_or_default(),
                            preset_revision: projection.get("preset_revision").and_then(|value| value.as_u64()).unwrap_or_default(),
                            protocol_version: evohime_service_contract::ACP_PROTOCOL_VERSION,
                            agent_identity: "unknown",
                            capability_hash: "",
                            auth_state: "auth_unknown",
                            control_level: "supervised_opaque",
                            privacy_state: "unknown",
                            state: "initialize",
                            provenance_json: "{\"raw_payload\":false}",
                            expires_at_ms: now_ms + 3_600_000,
                            updated_at_ms: now_ms,
                        },
                    );
                }
            }
        }
        response
    }

    pub(crate) async fn write_agent_client_protocol_bridge_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: serde_json::Value = serde_json::from_slice(&payload)?;
        let projection = serde_json::to_vec(
            value
                .get("projection_json")
                .unwrap_or(&serde_json::json!({"raw_payload":false})),
        )?;
        let event = generated::AgentClientProtocolBridgeEvent {
            schema_version: 1,
            request_id: value["request_id"].as_str().unwrap_or_default().into(),
            operation: value["operation"].as_str().unwrap_or_default().into(),
            status: value["status"].as_str().unwrap_or_default().into(),
            state: value["state"].as_str().unwrap_or_default().into(),
            session_id: value["projection_json"]["session_id"]
                .as_str()
                .unwrap_or_default()
                .into(),
            preset_id: value["projection_json"]["preset_id"]
                .as_str()
                .unwrap_or_default()
                .into(),
            preset_revision: value["projection_json"]["preset_revision"]
                .as_u64()
                .unwrap_or_default(),
            protocol_version: value["protocol_version"]
                .as_u64()
                .unwrap_or_default()
                .to_string(),
            auth_state: value["projection_json"]["auth_state"]
                .as_str()
                .unwrap_or_default()
                .into(),
            backend_class: value["projection_json"]["backend_class"]
                .as_str()
                .unwrap_or_default()
                .into(),
            control_level: value["projection_json"]["control_level"]
                .as_str()
                .unwrap_or_default()
                .into(),
            capability_hash: value["projection_json"]["capability_hash"]
                .as_str()
                .unwrap_or_default()
                .into(),
            provenance_hash: String::new(),
            error_code: value["error_code"].as_str().unwrap_or_default().into(),
            projection_json: projection,
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: "agent_client_protocol_bridge.result".into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(generated::event_envelope::Event::AgentClientProtocolBridge(
                    event,
                )),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn write_execution_backend_registry_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: IpcResponseFields = serde_json::from_slice(&payload)?;
        let result = generated::ExecutionBackendRegistryEvent {
            schema_version: 1,
            request_id: value.request_id,
            operation: value.operation,
            status: value.projection_json["status"]
                .as_str()
                .unwrap_or(if value.status.is_empty() {
                    "rejected"
                } else {
                    &value.status
                })
                .into(),
            registry_version: value.registry_version,
            projection_json: serde_json::to_vec(&value.projection_json)?,
            error_code: value.error_code,
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: "execution_backend_registry.result".into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(generated::event_envelope::Event::ExecutionBackendRegistry(
                    result,
                )),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn write_model_resilience_policy_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: IpcResponseFields = serde_json::from_slice(&payload)?;
        let projection = serde_json::to_vec(&value.projection_json)?;
        let result = generated::ModelResiliencePolicyEvent {
            schema_version: 1,
            request_id: value.request_id,
            operation: value.operation,
            status: value.status,
            policy_id: value.policy_id,
            policy_hash: value.policy_hash,
            attempts: value.attempts,
            retries: value.retries,
            fallbacks: value.fallbacks,
            terminal_outcome: value.terminal_outcome,
            error_code: value.error_code,
            projection_json: projection,
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: "model_resilience_policy.result".into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(generated::event_envelope::Event::ModelResiliencePolicy(
                    result,
                )),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn write_execution_policy_profiles_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: IpcResponseFields = serde_json::from_slice(&payload)?;
        let result = generated::ExecutionPolicyProfilesEvent {
            schema_version: 1,
            request_id: value.request_id,
            operation: value.operation,
            status: value.status,
            profile_id: value.profile_id,
            version: value.version,
            profile_hash: value.profile_hash,
            backend: value.backend,
            network_policy: value.network_policy,
            environment_policy: value.environment_policy,
            timeout_ms: value.timeout_ms,
            max_output_bytes: value.max_output_bytes,
            error_code: value.error_code,
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: "execution_policy_profiles.result".into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(generated::event_envelope::Event::ExecutionPolicyProfiles(
                    result,
                )),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn write_structured_response_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: IpcResponseFields = serde_json::from_slice(&payload)?;
        let result = generated::StructuredResponseEvent {
            schema_version: 1,
            request_id: value.request_id,
            operation: value.operation,
            status: value.status,
            run_id: value.run_id,
            revision: value.revision,
            contract_hash: value.contract_hash,
            strategy: value.strategy,
            attempts: value.attempts,
            error_code: value.error_code,
            projection_json: payload.clone(),
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: "structured_response.result".into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(generated::event_envelope::Event::StructuredResponse(result)),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn write_agent_middleware_pipeline_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        event_type: &str,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: IpcResponseFields = serde_json::from_slice(&payload)?;
        let result = generated::AgentMiddlewarePipelineEvent {
            schema_version: 1,
            request_id: value.request_id,
            operation: value.operation,
            status: value.status,
            run_id: value.run_id,
            revision: value.revision,
            contract_hash: value.contract_hash,
            error_code: value.error_code,
            projection_json: serde_json::to_vec(&value.projection_json).unwrap_or_default(),
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: event_type.into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(generated::event_envelope::Event::AgentMiddlewarePipeline(
                    result,
                )),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn write_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        event_type: &str,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: event_type.into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: None,
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn write_task_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        event_type: &str,
        task_id: &str,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: task_id.to_owned(),
                event_type: event_type.into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: None,
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn write_persistent_agent_organization_registry_response<
        W: AsyncWrite + Unpin,
    >(
        &self,
        writer: &mut W,
        request_id: &str,
        agent_id: &str,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: PersistentAgentOrganizationResponse = serde_json::from_slice(&payload)?;
        let encoded = generated::PersistentAgentOrganizationRegistryEvent {
            schema_version: 1,
            request_id: request_id.to_owned(),
            agent_id: agent_id.to_owned(),
            operation: value.operation,
            revision: value.revision,
            status: value.status,
            error_code: String::new(),
            projection_json: payload.clone(),
            truncated: payload.len() > 64 * 1024,
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: "persistent_agent_organization_registry.result".into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(
                    generated::event_envelope::Event::PersistentAgentOrganizationRegistry(encoded),
                ),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn write_execution_environment_profile_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        request_id: &str,
        profile_id: &str,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: serde_json::Value = serde_json::from_slice(&payload)?;
        let revision = value
            .get("profile")
            .and_then(|p| p.get("revision"))
            .and_then(serde_json::Value::as_u64)
            .or_else(|| value.get("revision").and_then(serde_json::Value::as_u64))
            .unwrap_or(0);
        let operation = value
            .get("operation")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let status = value
            .get("preflight")
            .and_then(|p| p.get("state"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        let encoded = generated::ExecutionEnvironmentProfileEvent {
            schema_version: 1,
            request_id: request_id.to_owned(),
            profile_id: profile_id.to_owned(),
            operation,
            revision,
            status,
            error_code: String::new(),
            projection_json: payload.clone(),
            truncated: payload.len() > 64 * 1024,
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: "execution_environment_profile.result".into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(generated::event_envelope::Event::ExecutionEnvironmentProfile(encoded)),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn write_context_namespace_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        request_id: &str,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: serde_json::Value = serde_json::from_slice(&payload).unwrap_or_default();
        let status = value
            .get("status")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("error")
            .to_owned();
        let revision = value
            .get("revision")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or_default();
        let encoded = generated::ContextNamespaceEvent {
            schema_version: 1,
            revision,
            request_id: request_id.to_owned(),
            operation: value
                .get("operation")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("result")
                .to_owned(),
            status,
            projection_json: payload.clone(),
            error_code: value
                .get("error_code")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: "context_namespace.result".into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(generated::event_envelope::Event::ContextNamespace(encoded)),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn write_durable_background_execution_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        request_id: &str,
        run_id: &str,
        operation: &str,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: serde_json::Value = serde_json::from_slice(&payload).unwrap_or_default();
        let result = generated::BackgroundExecutionEvent {
            schema_version: crate::durable_background_execution::SCHEMA_VERSION,
            request_id: request_id.to_owned(),
            run_id: run_id.to_owned(),
            operation: operation.to_owned(),
            revision: value
                .get("revision")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or_default(),
            status: value
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
            error_code: value
                .get("error_code")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            projection_json: payload.clone(),
            truncated: payload.len() > 64 * 1024,
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: "background_execution.result".into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(generated::event_envelope::Event::BackgroundExecution(
                    result,
                )),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn write_invocation_preset_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        event_type: &str,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: InvocationPresetResponse = serde_json::from_slice(&payload)?;
        let projection = value
            .preview
            .or(value.presets)
            .unwrap_or(serde_json::Value::Null);
        let result = generated::InvocationPresetEvent {
            schema_version: 1,
            request_id: value.request_id,
            operation: value.operation,
            status: value.status,
            preset_id: value.preset_id,
            revision: value.revision,
            content_hash: value.content_hash,
            error_code: value.error_code,
            projection_json: serde_json::to_vec(&projection).unwrap_or_default(),
        };
        transport::write_frame(
            writer,
            &generated::EventEnvelope {
                protocol: Some(protocol()),
                sequence_id: 0,
                task_id: String::new(),
                event_type: event_type.into(),
                payload,
                core_instance_id: self.core_instance_id.clone(),
                session_epoch: self.session_epoch,
                event: Some(generated::event_envelope::Event::InvocationPreset(result)),
            }
            .encode_to_vec(),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn write_package_response<W: AsyncWrite + Unpin>(
        &self,
        writer: &mut W,
        operation: &str,
        payload: Vec<u8>,
    ) -> Result<(), IpcBridgeError> {
        let value: serde_json::Value = serde_json::from_slice(&payload)?;
        let result = generated::WorkflowPackageResult {
            schema_version: 1,
            operation: operation.into(),
            status: value["status"].as_str().unwrap_or("unknown").into(),
            package_hash: value["package_hash"].as_str().unwrap_or_default().into(),
            import_id: value["import_id"].as_str().unwrap_or_default().into(),
            local_workflow_id: value["local_workflow_id"]
                .as_str()
                .unwrap_or_default()
                .into(),
            error_code: value["error_code"].as_str().unwrap_or_default().into(),
        };
        let event = generated::EventEnvelope {
            protocol: Some(protocol()),
            sequence_id: 0,
            task_id: String::new(),
            event_type: format!("workflow.package.{operation}"),
            payload,
            core_instance_id: self.core_instance_id.clone(),
            session_epoch: self.session_epoch,
            event: Some(generated::event_envelope::Event::WorkflowPackage(result)),
        };
        transport::write_frame(writer, &event.encode_to_vec()).await?;
        Ok(())
    }
}

#[cfg(test)]
mod a2a_ipc_tests {
    use super::*;
    use evohime_model_gateway::PrivacyClass;
    use evohime_remote::external_agent_a2a::{
        build_profile, RemoteAgentEndpoint, RemoteAgentProfile, SCHEMA_VERSION,
    };
    use evohime_remote::external_coding_agent_adapter::{
        ExternalAgentProtocolKind, A2A_PROTOCOL_VERSION,
    };
    use evohime_service_contract::ServiceHandler as _;

    fn cmd(op: &str, payload: Vec<u8>, key: &str) -> generated::ExternalCodingAgentAdapterCommand {
        generated::ExternalCodingAgentAdapterCommand {
            schema_version: evohime_remote::external_coding_agent_adapter::CONTRACT_VERSION,
            request_id: format!("req-{key}"),
            owner_scope: "external-coding-agent-adapter".into(),
            operation: op.into(),
            payload,
            expected_version: 0,
            idempotency_key: key.into(),
        }
    }

    /// In-process transport backed by the real remote-a2a service handler.
    struct RemoteA2aInProcessTransport {
        service: std::sync::Arc<evohime_remote::service::RemoteA2aService>,
    }

    impl crate::module_registry::ServiceTransport for RemoteA2aInProcessTransport {
        fn send(
            &self,
            request: evohime_service_contract::ServiceRequest,
        ) -> crate::module_registry::ServiceFuture<
            '_,
            Result<
                evohime_service_contract::ServiceResponse,
                evohime_service_contract::ServiceContractError,
            >,
        > {
            Box::pin(async move {
                Ok(evohime_service_contract::dispatch_request(
                    &*self.service,
                    request,
                ))
            })
        }
    }

    fn register_remote_a2a_service(bridge: &IpcBridge) {
        let service = std::sync::Arc::new(evohime_remote::service::RemoteA2aService::new());
        bridge
            .module_registry()
            .register(
                service.descriptor(),
                std::sync::Arc::new(RemoteA2aInProcessTransport { service }),
            )
            .expect("register remote-a2a service");
    }

    #[tokio::test]
    async fn a2a_ipc_lifecycle_persists_redacted_metadata_and_recovers_on_restart() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("a2a-ipc.db");
        let bridge = IpcBridge::new(EventJournal::open(&db_path).unwrap());
        register_remote_a2a_service(&bridge);

        let profile = build_profile(RemoteAgentProfile {
            schema_version: SCHEMA_VERSION,
            id: "ipc.agent".into(),
            revision: 1,
            display_name: "IPC Agent".into(),
            protocol_kind: ExternalAgentProtocolKind::A2a {
                protocol_version: A2A_PROTOCOL_VERSION,
            },
            endpoint: RemoteAgentEndpoint {
                origin: "https://agents.example.com".into(),
                allow_loopback: false,
                allowed_ports: vec![],
            },
            auth_profile_ref: Some("auth.slot".into()),
            skill_allowlist: vec!["code.review".into()],
            capability_allowlist: vec!["agent.execute".into()],
            privacy_ceiling: PrivacyClass::Sensitive,
            concurrency_limit: 1,
            enabled: true,
            content_hash: String::new(),
        })
        .unwrap();

        let upsert = bridge
            .dispatch_external_coding_agent_adapter(cmd(
                "a2a_profile_upsert",
                serde_json::to_vec(&profile).unwrap(),
                "k1",
            ))
            .await;
        assert_eq!(upsert["status"], "ok");
        assert_eq!(upsert["projection_json"]["raw_payload"], false);
        assert_eq!(upsert["projection_json"]["credentials"], false);

        let card = bridge
            .dispatch_external_coding_agent_adapter(cmd(
                "a2a_refresh_card",
                serde_json::to_vec(&serde_json::json!({
                    "profile_id": "ipc.agent",
                    "card_json": r#"{"skills":[{"id":"code.review","capability":"agent.execute"}],"auth_schemes":["bearer"]}"#,
                    "ttl_ms": 60_000
                }))
                .unwrap(),
                "k2",
            ))
            .await;
        assert_eq!(card["status"], "ok");
        assert_eq!(card["projection_json"]["raw_payload"], false);

        let reg = bridge
            .dispatch_external_coding_agent_adapter(cmd(
                "a2a_register_task",
                serde_json::to_vec(&serde_json::json!({
                    "profile_id": "ipc.agent",
                    "delegation_id": "del-ipc-1",
                    "parent_grant_ref": "grant-1",
                    "capability": "agent.execute",
                    "objective": "top secret raw objective must not appear",
                    "required_privacy": "sensitive",
                    "idempotency_key": "idem-ipc-1",
                    "artifact_budget": 2,
                    "capsule_id": "cap-ipc-1",
                    "context_refs": ["ns.default"],
                    "parent_grant_hash": "a".repeat(64),
                    "policy_hash": "b".repeat(64)
                }))
                .unwrap(),
                "k3",
            ))
            .await;
        assert_eq!(reg["status"], "ok");
        let reg_text = reg.to_string();
        assert!(!reg_text.contains("top secret raw objective"));
        assert_eq!(reg["projection_json"]["raw_payload"], false);

        let trans = bridge
            .dispatch_external_coding_agent_adapter(cmd(
                "a2a_transition",
                serde_json::to_vec(&serde_json::json!({
                    "binding_id": "binding:del-ipc-1",
                    "state": "submitting",
                    "expected_revision": 1
                }))
                .unwrap(),
                "k4",
            ))
            .await;
        assert_eq!(trans["status"], "ok");

        let rec = bridge
            .dispatch_external_coding_agent_adapter(cmd(
                "a2a_reconcile",
                serde_json::to_vec(&serde_json::json!({
                    "binding_id": "binding:del-ipc-1",
                    "remote_task_id": "remote-task-1",
                    "expected_revision": 2
                }))
                .unwrap(),
                "k5",
            ))
            .await;
        assert_eq!(rec["status"], "ok");

        let status = bridge
            .dispatch_external_coding_agent_adapter(cmd("a2a_status", Vec::new(), "k6"))
            .await;
        assert_eq!(status["status"], "ok");
        assert_eq!(status["projection_json"]["profile_count"], 1);
        assert_eq!(status["projection_json"]["binding_count"], 1);

        // Simulate Core restart: reopening the journal transitions the nonterminal
        // known-ID binding to `unknown_outcome` in SQLite.
        drop(bridge);
        let restarted = IpcBridge::new(EventJournal::open(&db_path).unwrap());
        let db = restarted.journal.database().lock().await;
        let pending = evohime_local_storage::external_agent_a2a_store::list_nonterminal_bindings(
            db.connection(),
            10,
        )
        .unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].state, "unknown_outcome");
        assert_eq!(pending[0].remote_task_id.as_deref(), Some("remote-task-1"));
    }
}
