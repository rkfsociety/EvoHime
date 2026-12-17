#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
#![warn(missing_docs)]

//! Isolated `computer-use` service module implementing `evohime-service-contract`.

pub mod cross_modal_ui_grounding;
pub mod ide_companion_bridge;
pub mod mobile_device_automation_runtime;
pub mod native_computer_use_runtime;
mod window_target;
mod windows_observation;
mod windows_uia;

use evohime_service_contract::{
    ServiceCapabilityDescriptor, ServiceContractError, ServiceDescriptor, ServiceHandler,
    ServiceHealthReport, ServiceHealthStatus, SERVICE_CONTRACT_VERSION,
};

/// Service handler for native GUI automation, mobile device automation, and IDE bridge.
#[derive(Debug, Default)]
pub struct ComputerUseService;

impl ComputerUseService {
    /// Creates a new [`ComputerUseService`] instance.
    pub fn new() -> Self {
        Self
    }
}

impl ServiceHandler for ComputerUseService {
    fn descriptor(&self) -> ServiceDescriptor {
        ServiceDescriptor {
            service_id: "computer-use".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            contract_version: SERVICE_CONTRACT_VERSION,
            capabilities: vec![
                ServiceCapabilityDescriptor {
                    name: "computer_use.screen_info".to_owned(),
                    description: "Reads display geometry; does not authorize input.".to_owned(),
                    input_schema: serde_json::json!({ "type": "object", "properties": {} }),
                    required_permissions: vec!["computer_use.read".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "computer_use.window_candidates".to_owned(),
                    description: "Lists visible Windows window candidates; not action authority."
                        .to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object", "properties": {}, "additionalProperties": false
                    }),
                    required_permissions: vec!["computer_use.read".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "computer_use.observe_window".to_owned(),
                    description: "Reads selected window UI Automation nodes; no action authority."
                        .to_owned(),
                    input_schema: window_target::observation_schema(),
                    required_permissions: vec!["computer_use.read".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "computer_use.ide_bridge".to_owned(),
                    description: "Sends a bounded command to an attached IDE companion.".to_owned(),
                    input_schema: serde_json::json!({
                        "type": "object",
                        "required": ["action"],
                        "properties": { "action": { "type": "string" } }
                    }),
                    required_permissions: vec!["computer_use.execute".to_owned()],
                    supports_streaming: false,
                },
                ServiceCapabilityDescriptor {
                    name: "computer_use.mobile_status".to_owned(),
                    description: "Queries attached mobile device automation targets.".to_owned(),
                    input_schema: serde_json::json!({ "type": "object", "properties": {} }),
                    required_permissions: vec!["computer_use.read".to_owned()],
                    supports_streaming: false,
                },
            ],
        }
    }

    fn health(&self) -> ServiceHealthReport {
        ServiceHealthReport {
            service_id: "computer-use".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
            status: ServiceHealthStatus::Ready,
            active_requests: 0,
            detail: None,
        }
    }

    fn invoke(
        &self,
        capability: &str,
        payload: serde_json::Value,
        _caller_session_id: Option<&str>,
    ) -> Result<serde_json::Value, ServiceContractError> {
        match capability {
            "computer_use.screen_info" => {
                windows_observation::validate_empty_request(&payload)?;
                windows_observation::screen_info()
            }
            "computer_use.window_candidates" => {
                windows_observation::validate_empty_request(&payload)?;
                windows_observation::window_candidates()
            }
            "computer_use.observe_window" => {
                let target = window_target::WindowTarget::parse(payload)?;
                windows_uia::observe(&target)
            }
            "computer_use.mobile_status" => Ok(serde_json::json!({ "devices": [] })),
            "computer_use.ide_bridge" => {
                let action = payload
                    .get("action")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| {
                        ServiceContractError::invalid_input("action must be a non-empty string")
                    })?;
                Ok(serde_json::json!({ "action": action, "status": "accepted" }))
            }
            other => Err(ServiceContractError::not_found(format!(
                "unknown computer-use capability: {other}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evohime_service_contract::{
        dispatch_request, validate_descriptor, ServiceRequest, ServiceResponse,
    };

    #[test]
    fn descriptor_and_dispatch_work() {
        let svc = ComputerUseService::new();
        validate_descriptor(&svc.descriptor()).expect("valid descriptor");
        let resp = dispatch_request(
            &svc,
            ServiceRequest::Invoke {
                request_id: "c1".to_owned(),
                capability: "computer_use.screen_info".to_owned(),
                payload: serde_json::json!({}),
                caller_session_id: None,
            },
        );
        // CI may run without an interactive desktop, or on another OS.
        match resp {
            ServiceResponse::InvokeResult { payload, .. } => {
                assert!(!payload["displays"]
                    .as_array()
                    .expect("display list")
                    .is_empty());
                assert_eq!(payload["action_authority"], false);
            }
            ServiceResponse::Error { error, .. } => {
                assert_eq!(
                    error.code,
                    evohime_service_contract::ServiceErrorCode::Unavailable
                );
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn observation_rejects_unexpected_arguments_before_platform_access() {
        let svc = ComputerUseService::new();
        for capability in ["computer_use.screen_info", "computer_use.window_candidates"] {
            let error = svc
                .invoke(capability, serde_json::json!({"click": true}), None)
                .expect_err("unexpected fields must fail closed");
            assert_eq!(
                error.code,
                evohime_service_contract::ServiceErrorCode::InvalidInput
            );
        }
    }
}
