use super::*;

fn provider_catalog_doctor_check(result: Result<bool, &'static str>) -> crate::doctor::DoctorCheck {
    use crate::doctor::CheckStatus;
    let (status, summary, action, code) = match result {
        Ok(true) => (
            CheckStatus::Ok,
            "Каталог провайдера доступен, выбранная модель найдена",
            "Генерация ответа отдельно не проверялась",
            "provider_catalog_model_found",
        ),
        Ok(false) => (
            CheckStatus::Warn,
            "Выбранная модель отсутствует в каталоге провайдера",
            "Обнови каталог и выбери доступную модель",
            "provider_catalog_model_missing",
        ),
        Err(code @ ("provider_auth_rejected" | "provider_configuration")) => (
            CheckStatus::Warn,
            "Провайдер отклонил авторизацию или настройки",
            "Проверь ключ и параметры подключения",
            code,
        ),
        Err(code @ ("provider_rate_limited" | "provider_quota_exhausted")) => (
            CheckStatus::Warn,
            "Провайдер ограничил запросы или исчерпал квоту",
            "Проверь лимиты провайдера; не повторяй запрос без необходимости",
            code,
        ),
        Err(code) => (
            CheckStatus::Warn,
            "Не удалось получить каталог провайдера",
            "Проверь подключение, ключ и состояние провайдера",
            code,
        ),
    };
    crate::doctor::DoctorCheck {
        id: "provider".into(),
        status,
        summary: summary.into(),
        action: action.into(),
        details: Some(code.into()),
    }
}

impl IpcBridge {
    /// Collects bounded tool-registry facts for Doctor and support snapshots.
    ///
    /// The probe distinguishes registration from actual availability: retired
    /// ids stay registered, Core-gateway tools need the Core runtime, and
    /// platform tools need their external programs.
    fn tools_probe(&self, tools: &evohime_tool_runtime::ToolRegistry) -> crate::doctor::ToolsProbe {
        let configured_mcp_servers = tools
            .mcp_servers()
            .list()
            .iter()
            .filter(|server| server.enabled && server.tools.iter().any(|tool| tool.enabled))
            .count();
        let environment = evohime_tool_runtime::AvailabilityEnvironment::probe(
            true,
            tools.kernel_host().is_some(),
            configured_mcp_servers,
        );
        let diagnostics = evohime_tool_runtime::evaluate_registry(tools, &environment);
        crate::doctor::ToolsProbe {
            registered_tools: bounded_count(diagnostics.registered),
            expected_tools: EXPECTED_TOOL_COUNT,
            active_tools: bounded_count(diagnostics.active),
            available_tools: bounded_count(diagnostics.available),
            degraded_tools: bounded_count(diagnostics.degraded),
            degraded_tool_names: diagnostics
                .tools
                .iter()
                .filter(|tool| {
                    tool.status == evohime_tool_runtime::ToolAvailabilityStatus::Degraded
                })
                .map(|tool| tool.tool_id.clone())
                .collect(),
            unavailable_tools: diagnostics.unavailable,
            retired_tools: bounded_count(diagnostics.retired),
            missing_dependencies: diagnostics.missing_dependencies,
            manifest_issues: diagnostics.manifest_issues,
        }
    }

    pub(crate) async fn dispatch_run_doctor(
        &self,
        project_id: String,
        detail_level: i32,
        protocol: Option<generated::ProtocolVersion>,
    ) -> Result<Vec<u8>, IpcBridgeError> {
        let coordinator = self
            .coordinator
            .as_ref()
            .ok_or_else(|| FrameError::Io("core command queue is not configured".into()))?;
        let approval_required = match &self.tools {
            Some(tools) => !matches!(
                tools.permissions().mode(Permission::FilesystemWrite).await,
                PermissionMode::Allow
            ),
            None => true,
        };
        let tools_probe = match &self.tools {
            Some(tools) => self.tools_probe(tools.as_ref()),
            None => crate::doctor::ToolsProbe {
                expected_tools: EXPECTED_TOOL_COUNT,
                ..Default::default()
            },
        };
        let detail_level = if detail_level == 1 {
            crate::doctor::DetailLevel::Detailed
        } else {
            crate::doctor::DetailLevel::Summary
        };
        let provider = self.provider_probe();
        let catalog_check = if detail_level == crate::doctor::DetailLevel::Detailed
            && provider.configured
            && provider.key_present
            && provider.metadata_valid
        {
            match self.gateway_config_snapshot() {
                Some(config) => match config.routes.get(&config.default_route) {
                    Some(route) => Some(
                        match tokio::time::timeout(
                            std::time::Duration::from_secs(8),
                            evohime_model_gateway::fetch_model_catalog(route),
                        )
                        .await
                        {
                            Ok(Ok(entries)) => {
                                Ok(entries.iter().any(|entry| entry.id == provider.model_id))
                            }
                            Ok(Err(error)) => Err(error.failure_code()),
                            Err(_) => Err("provider_catalog_timeout"),
                        },
                    ),
                    None => None,
                },
                None => None,
            }
        } else {
            None
        };
        let (reply, response) = oneshot::channel();
        coordinator
            .dispatch(CoreCommand::RunDoctor {
                project_id,
                protocol_major: protocol.map(|version| version.major),
                expected_protocol_major: PROTOCOL_MAJOR,
                provider,
                approval_required,
                tools: tools_probe,
                detail_level,
                reply,
            })
            .await
            .map_err(|error| FrameError::Io(error.to_string()))?;
        let payload = response
            .await
            .map_err(|_| FrameError::Io("core command queue dropped the response".into()))?
            .map_err(FrameError::Io)?;
        let Some(catalog_check) = catalog_check else {
            return Ok(payload);
        };
        let mut report: crate::doctor::DoctorReport =
            serde_json::from_slice(&payload).map_err(|error| FrameError::Io(error.to_string()))?;
        if let Some(check) = report
            .checks
            .iter_mut()
            .find(|check| check.id == "provider")
        {
            *check = provider_catalog_doctor_check(catalog_check);
        }
        report
            .to_bounded_json()
            .map(String::into_bytes)
            .map_err(|error| FrameError::Io(error.to_string()).into())
    }

    pub(crate) async fn dispatch_create_diagnostics_snapshot(
        &self,
        request: generated::CreateDiagnosticsSnapshot,
        protocol: Option<generated::ProtocolVersion>,
    ) -> Result<Vec<u8>, IpcBridgeError> {
        let coordinator = self
            .coordinator
            .as_ref()
            .ok_or_else(|| FrameError::Io("core command queue is not configured".into()))?;
        let approval_required = match &self.tools {
            Some(tools) => !matches!(
                tools.permissions().mode(Permission::FilesystemWrite).await,
                PermissionMode::Allow
            ),
            None => true,
        };
        let tools_probe = match &self.tools {
            Some(tools) => self.tools_probe(tools.as_ref()),
            None => crate::doctor::ToolsProbe {
                expected_tools: EXPECTED_TOOL_COUNT,
                ..Default::default()
            },
        };
        let (reply, response) = oneshot::channel();
        coordinator
            .dispatch(CoreCommand::CreateDiagnosticsSnapshot {
                project_id: request.project_id,
                conversation_id: request.conversation_id,
                run_id: request.run_id,
                max_event_count: request.max_event_count,
                max_log_bytes: request.max_log_bytes,
                protocol_major: protocol.map(|version| version.major),
                expected_protocol_major: PROTOCOL_MAJOR,
                provider: self.provider_probe(),
                approval_required,
                tools: tools_probe,
                reply,
            })
            .await
            .map_err(|error| FrameError::Io(error.to_string()))?;
        response
            .await
            .map_err(|_| FrameError::Io("core command queue dropped the response".into()))?
            .map_err(FrameError::Io)
            .map_err(IpcBridgeError::from)
    }

    pub(crate) async fn dispatch_export_doctor_logs(
        &self,
        destination_path: String,
    ) -> Result<Vec<u8>, IpcBridgeError> {
        let coordinator = self
            .coordinator
            .as_ref()
            .ok_or_else(|| FrameError::Io("core command queue is not configured".into()))?;
        let (reply, response) = oneshot::channel();
        coordinator
            .dispatch(CoreCommand::ExportDoctorLogs {
                destination_path,
                reply,
            })
            .await
            .map_err(|error| FrameError::Io(error.to_string()))?;
        response
            .await
            .map_err(|_| FrameError::Io("core command queue dropped the response".into()))?
            .map_err(FrameError::Io)
            .map_err(IpcBridgeError::from)
    }

    pub(crate) async fn dispatch_create_database_backup<W: AsyncWrite + Unpin>(
        &self,
        operation_id: String,
        destination_path: String,
        writer: &mut W,
    ) -> Result<(), IpcBridgeError> {
        let coordinator = self
            .coordinator
            .as_ref()
            .ok_or_else(|| FrameError::Io("core command queue is not configured".into()))?;
        let (progress, _progress_rx) = mpsc::unbounded_channel();
        let (reply, _response) = oneshot::channel();
        coordinator
            .dispatch(CoreCommand::CreateDatabaseBackup {
                operation_id,
                destination_path,
                progress,
                reply,
            })
            .await
            .map_err(|error| FrameError::Io(error.to_string()))?;
        let payload = serde_json::to_vec(&serde_json::json!({"accepted": true}))?;
        self.write_response(writer, "storage.backup.started", payload)
            .await?;
        Ok(())
    }

    pub(crate) async fn dispatch_prepare_database_restore(
        &self,
        operation_id: String,
        backup_path: String,
    ) -> Result<Vec<u8>, IpcBridgeError> {
        let coordinator = self
            .coordinator
            .as_ref()
            .ok_or_else(|| FrameError::Io("core command queue is not configured".into()))?;
        let (reply, response) = oneshot::channel();
        coordinator
            .dispatch(CoreCommand::PrepareDatabaseRestore {
                operation_id,
                backup_path,
                reply,
            })
            .await
            .map_err(|error| FrameError::Io(error.to_string()))?;
        response
            .await
            .map_err(|_| FrameError::Io("core command queue dropped the response".into()))?
            .map_err(FrameError::Io)
            .map_err(IpcBridgeError::from)
    }

    pub(crate) async fn dispatch_restore_database<W: AsyncWrite + Unpin>(
        &self,
        operation_id: String,
        backup_path: String,
        approval_id: String,
        writer: &mut W,
    ) -> Result<(), IpcBridgeError> {
        let coordinator = self
            .coordinator
            .as_ref()
            .ok_or_else(|| FrameError::Io("core command queue is not configured".into()))?;
        let (progress, _progress_rx) = mpsc::unbounded_channel();
        let (reply, _response) = oneshot::channel();
        coordinator
            .dispatch(CoreCommand::RestoreDatabase {
                operation_id,
                backup_path,
                approval_id,
                progress,
                reply,
            })
            .await
            .map_err(|error| FrameError::Io(error.to_string()))?;
        let payload = serde_json::to_vec(&serde_json::json!({"accepted": true}))?;
        self.write_response(writer, "storage.restore.started", payload)
            .await?;
        Ok(())
    }

    pub(crate) async fn dispatch_cancel_database_operation(
        &self,
        operation_id: String,
    ) -> Result<Vec<u8>, IpcBridgeError> {
        let coordinator = self
            .coordinator
            .as_ref()
            .ok_or_else(|| FrameError::Io("core command queue is not configured".into()))?;
        let (reply, response) = oneshot::channel();
        coordinator
            .dispatch(CoreCommand::CancelDatabaseOperation {
                operation_id,
                reply,
            })
            .await
            .map_err(|error| FrameError::Io(error.to_string()))?;
        response
            .await
            .map_err(|_| FrameError::Io("core command queue dropped the response".into()))?
            .map_err(FrameError::Io)
            .map_err(IpcBridgeError::from)
    }

    pub(crate) async fn dispatch_save_research_evidence(
        &self,
        request: generated::SaveResearchEvidence,
    ) -> Result<Vec<u8>, IpcBridgeError> {
        let captured_at_ms = crate::task_memory::now_millis();
        let captured = self
            .invoke_required_service(
                "research.capture_evidence",
                serde_json::json!({
                    "url": request.source_ref,
                    "title": request.title,
                    "publisher": request.publisher,
                    "content_type": request.content_type,
                    "retrieved_at_ms": request.retrieved_at_ms,
                    "raw_excerpt": request.raw_excerpt,
                    "captured_at_ms": captured_at_ms,
                    "ttl_ms": request.ttl_ms,
                }),
            )
            .await?;
        let redacted_excerpt = captured["evidence"]["excerpt"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let coordinator = self
            .coordinator
            .as_ref()
            .ok_or_else(|| FrameError::Io("core command queue is not configured".into()))?;
        let (reply, response) = oneshot::channel();
        coordinator
            .dispatch(CoreCommand::SaveResearchEvidence {
                work_item_id: request.work_item_id,
                source_kind: request.source_kind,
                source_ref: request.source_ref,
                title: request.title,
                publisher: request.publisher,
                content_type: request.content_type,
                raw_excerpt: redacted_excerpt,
                retrieved_at_ms: request.retrieved_at_ms,
                ttl_ms: request.ttl_ms,
                reply,
            })
            .await
            .map_err(|error| FrameError::Io(error.to_string()))?;
        response
            .await
            .map_err(|_| FrameError::Io("core command queue dropped the response".into()))?
            .map_err(FrameError::Io)
            .map_err(IpcBridgeError::from)
    }

    pub(crate) async fn dispatch_list_research_evidence(
        &self,
        work_item_id: String,
    ) -> Result<Vec<u8>, IpcBridgeError> {
        let coordinator = self
            .coordinator
            .as_ref()
            .ok_or_else(|| FrameError::Io("core command queue is not configured".into()))?;
        let (reply, response) = oneshot::channel();
        coordinator
            .dispatch(CoreCommand::ListResearchEvidence {
                work_item_id,
                reply,
            })
            .await
            .map_err(|error| FrameError::Io(error.to_string()))?;
        response
            .await
            .map_err(|_| FrameError::Io("core command queue dropped the response".into()))?
            .map_err(FrameError::Io)
            .map_err(IpcBridgeError::from)
    }

    pub(crate) async fn dispatch_run_research_fetch(
        &self,
        request: generated::RunResearchFetch,
    ) -> Result<Vec<u8>, IpcBridgeError> {
        let outcome_json = self
            .invoke_required_service(
                "research.fetch_url",
                serde_json::json!({
                    "work_item_id": request.work_item_id,
                    "url": request.url,
                    "title": request.title,
                    "allowed_domains": request.allowed_domains,
                    "max_bytes": request.max_bytes,
                    "max_latency_ms": request.max_latency_ms,
                    "max_cost_micros": request.max_cost_micros,
                    "ttl_ms": request.ttl_ms,
                }),
            )
            .await?;
        let coordinator = self
            .coordinator
            .as_ref()
            .ok_or_else(|| FrameError::Io("core command queue is not configured".into()))?;
        let (reply, response) = oneshot::channel();
        coordinator
            .dispatch(CoreCommand::PersistResearchFetchOutcome {
                work_item_id: request.work_item_id,
                outcome_json,
                reply,
            })
            .await
            .map_err(|error| FrameError::Io(error.to_string()))?;
        response
            .await
            .map_err(|_| FrameError::Io("core command queue dropped the response".into()))?
            .map_err(FrameError::Io)
            .map_err(IpcBridgeError::from)
    }
}

/// Converts a bounded registry count to the Doctor probe width.
fn bounded_count(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod provider_catalog_doctor_tests {
    use super::*;
    use crate::doctor::CheckStatus;

    #[test]
    fn distinguishes_available_missing_and_unreachable_catalog() {
        assert_eq!(
            provider_catalog_doctor_check(Ok(true)).status,
            CheckStatus::Ok
        );
        assert_eq!(
            provider_catalog_doctor_check(Ok(false)).status,
            CheckStatus::Warn
        );
        let timeout = provider_catalog_doctor_check(Err("provider_catalog_timeout"));
        assert_eq!(timeout.status, CheckStatus::Warn);
        assert_eq!(timeout.details.as_deref(), Some("provider_catalog_timeout"));
        for code in [
            "provider_auth_rejected",
            "provider_configuration",
            "provider_rate_limited",
            "provider_quota_exhausted",
        ] {
            let check = provider_catalog_doctor_check(Err(code));
            assert_eq!(check.status, CheckStatus::Warn);
            assert_eq!(check.details.as_deref(), Some(code));
        }
    }
}
