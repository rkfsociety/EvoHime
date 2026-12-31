#![allow(dead_code, unused_imports)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
//! Rust Core agent runtime, task orchestration, persistence, and tool execution.
//!
//! The Core owns runtime state and communicates with the desktop shell through
//! the versioned IPC contract. The crate root re-exports both runtime entry
//! points and internal command types; external desktop clients must use the
//! versioned IPC contract rather than depend on internal channel messages.
//!
//! Read the package version through [`CoreVersion`]:
//!
//! ```
//! use evohime_core::CoreVersion;
//!
//! assert!(!CoreVersion::current().is_empty());
//! ```

mod activity_observation;
mod core_prelude;
mod local_observation;
mod markdown_observation;
mod window_snapshot;
pub(crate) use core_prelude::*;
pub use core_prelude::{
    CoreVersion, EventSink, AGENT_IDENTITY_PROMPT, DEFAULT_TASK_TIMEOUT_SECONDS,
};

pub(crate) mod adaptive_tool_catalog;
/// Validates and evaluates content-addressed agent programs.
pub mod agent_program_optimizer;
pub(crate) mod approval_policy_profiles;
/// Models authorization state for security assessments.
pub mod authorized_security_assessment;
/// Provides a safe Core-owned catalog of guided capability recipes.
pub mod capability_recipes;
pub mod capability_workbenches;
pub(crate) mod checkpoint_forking_and_replay;
pub mod command_center;
pub mod contextual_next_step_suggestions;
pub(crate) mod conversation_bridge_adapters;
pub mod core_topic_subscription_event_bus;
pub(crate) mod customization_inventory;
pub mod declarative_agent_component_registry;
pub mod declarative_runtime_components;
pub(crate) mod event_visualizer_registry;
pub mod free_access_probe;
/// Models guarded publication operations for Git remotes.
pub mod git_remote_publication_protocol;
pub mod headless_core_cli;
/// Core-owned image-generation contracts and output validation.
pub mod image_generation;
/// Knowledge source registry contract re-exported from `evohime-rag-memory`.
pub use evohime_rag_memory::knowledge_source_registry_project_role;
mod antigravity_acp_probe;
#[cfg(any(windows, test))]
mod antigravity_acp_transport;
mod hive_codex_process;
mod hive_codex_protocol;
mod hive_codex_session;
pub(crate) mod hive_project_instruction;
pub(crate) mod hive_project_specialists;
pub mod local_model_adaptation;
pub mod minimal_change_policy;
pub(crate) mod privacy_and_telemetry_governance;
pub mod project_execution_board;
pub mod project_instruction_stack;
/// Describes Core runtime services and their dependency graph.
pub mod runtime_service_graph;
pub(crate) mod safe_ui_extension_framework;
pub mod schema_driven_agent_configuration;
pub mod semantic_activity_motion_system;
pub mod sensitive_data_guardrails;
pub(crate) mod standing_approval_profiles;
pub mod task_ownership_lease_fencing;
/// Bounded team coordinator contract re-exported from `evohime-hive-contract`.
pub use evohime_hive_contract::team_coordinator;
pub(crate) use evohime_hive_contract::team_sop_protocols;
pub(crate) mod typed_context_references;
pub mod verified_technical_diagram_artifacts;
pub mod workflow_optimization_lab;
pub mod workspace_bootstrap_manifest;
pub(crate) mod workspace_sets;

mod ipc_bridge;
pub use evohime_model_adapters::legacy_parser::visible_agent_text;
#[cfg(test)]
pub(crate) use evohime_model_adapters::legacy_parser::LEGACY_TOOL_NAMES;
use evohime_model_adapters::legacy_parser::{
    parse_legacy_function_calls, parse_natural_tool_intent, parse_plain_tool_call,
    parse_tagged_tool_call, parse_xml_named_tool_call, strip_legacy_function_blocks,
};
pub(crate) use ipc_bridge::ipc_bridge_ambient_workflow::local_assistant_selected_write_policy_receipt_matches;
pub(crate) use ipc_bridge::ipc_bridge_ambient_workflow::proposals as ipc_bridge_ambient_proposals;
pub use ipc_bridge::{IpcBridge, IpcBridgeError, ModelConfigSnapshot};
mod logging;
pub(crate) use logging::write_model_trace;
use logging::{
    append_audit_line, redact_boundary_text, redact_tool_output_text, write_observability_hook,
};
pub use logging::{now_unix_millis, prune_old_logs, StructuredLogger};
pub(crate) mod paths;
pub use paths::get_data_directory;
mod routing_trace;
use routing_trace::{
    classify_routing_task, routing_failure_trace, routing_success_trace, RoutingSuccessInput,
};

#[cfg(windows)]
mod pipe_server;
#[cfg(target_os = "linux")]
mod unix_pipe_server;
#[cfg(windows)]
pub use listener_pipe::run_windows_listener_pipe;
#[cfg(windows)]
pub use pipe_server::{run_windows_pipe, PipeServerConfig};
#[cfg(target_os = "linux")]
pub use unix_pipe_server::{run_unix_pipe, UnixPipeServerConfig};
impl CoreVersion {
    /// Returns the package version embedded at compile time.
    pub const fn current() -> &'static str {
        env!("CARGO_PKG_VERSION")
    }
}

use base64::Engine;
use evohime_local_storage::{
    BackupPreview, BackupProgress, BackupResult, EventRecord, ImportedTask, LocalDatabase,
    ProjectPolicyRecord, RecoveryState, RestoreResult, RunCheckpointRecord, RunEffectRecord,
    RunRecord, RunRecoveryRecord, StorageError, ToolMetricRecord, WorkItemRecord,
};
use evohime_model_gateway::{
    providers::{ChatMessage, ChatRole, ProviderError},
    ModelGateway, PreparedRouteAttempt, PrivacyClass, ProviderCapabilitySnapshot, RouteAttemptHook,
    RoutingMode, RoutingRequest, ToolSpec,
};
use evohime_receipts::{
    key_lifecycle::ReceiptKeyManager,
    runtime::{
        ActionRequest as ReceiptActionRequest, PolicyDecision as ReceiptPolicyDecision,
        PrepareOutcome as ReceiptPrepareOutcome, ProtectedActionRow, ReceiptRuntime, ReceiptSigner,
        RuntimeError as ReceiptRuntimeError,
    },
};
use evohime_tool_runtime::{ToolContext, ToolRegistry};
use futures_util::future::BoxFuture;
use futures_util::StreamExt;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::{broadcast, mpsc, oneshot, Mutex};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub mod agent_benchmark_matrix;
pub mod agent_middleware_pipeline;
pub mod agent_role_profiles;
pub(crate) mod agentic_browser_session;
pub mod ambient_policy_store;
pub mod ambient_registry;
pub(crate) mod analysis_kernel;
pub(crate) mod analysis_kernel_host;
pub use analysis_kernel_host::CoreKernelHost;
pub(crate) mod artifact_handoff_registry;
pub(crate) mod audit;
pub(crate) mod browser_backend;
pub(crate) mod browser_session_runtime;
pub(crate) mod build;
pub mod capability_registry;
pub mod capability_selection;
pub(crate) mod causal_collaboration_bus;
pub mod child_contracts;
mod child_execution_context;
pub mod child_executor;
pub mod child_roles;
pub mod child_runtime;
pub mod child_workflow;
pub mod code_anchored_intent_markers;
pub mod content_aware_context_compression;
pub(crate) mod context_budget;
/// Defines named context configurations for agent runs.
pub mod context_loadouts;
pub mod context_namespace;
pub(crate) mod continuation;
pub(crate) mod conversation_event_log;
pub(crate) mod conversation_workbench;
/// Transitional re-export: the conversational workflow composer lives in the
/// isolated `workflow-engine` service crate.
pub mod conversational_workflow_composer {
    pub use evohime_workflow::conversational_workflow_composer::*;
}
/// Safe local device registry, contracts, grants, and fail-closed dispatch gate (plan 210.1).
pub mod device_hub;
/// Core diagnostics report contract consumed by the doctor and eval surfaces.
pub mod doctor;
/// Defines the bounded typed boundary between EvaPulse and the Hive.
pub use evohime_hive_contract::pulse_boundary as eva_pulse_boundary;
/// Transitional re-export: the event trigger runtime lives in the isolated
/// `workflow-engine` service crate.
pub mod event_trigger_runtime {
    pub use evohime_workflow::event_trigger_runtime::*;
}
pub(crate) mod execution_backend_registry;
pub mod execution_environment_profiles;
pub(crate) mod export;
pub mod external_pulse;
pub mod free_provider_reliability_routing;
pub(crate) mod github_public_repository;
pub mod goal;
pub mod guided_calibration_sessions;
pub mod hardware_fit_evidence;
pub use evohime_hive_contract::settings as hive_settings;
/// Read-only aggregated hive visualization snapshot for the operations panel.
pub use evohime_hive_contract::state as hive_state;
pub mod host_resource_telemetry;
pub mod human_work_items;
pub(crate) mod incremental_change_protocol;
pub(crate) mod integration_provider_runtime;
pub(crate) mod integration_provider_sdk;
pub(crate) mod invocation_presets;
/// Exposes the kernel's capability registry facade.
pub mod kernel_capability_facade;
pub mod language_intelligence_runtime;
pub mod lazy_delegation;
#[cfg(windows)]
mod listener_pipe;
/// Local calibration contracts, implemented by the model-router.
pub use evohime_model_router::local_model_performance_calibration;
pub(crate) mod local_model_runtime_manager;
pub(crate) mod memory_api;
/// Bounded workspace memory contract exercised by the eval suite.
pub mod memory_domain;
pub(crate) use evohime_rag_memory::memory_extraction;
pub(crate) mod memory_governance;
pub mod memory_views_and_adaptive_recall;
pub mod message_intervention_policies;
pub mod model_edit_protocol_registry;
pub mod model_purpose_routing;
pub mod model_resilience_policy;
pub(crate) mod observability;
/// Defines rules that constrain tool and capability permissions.
pub mod permission_rules;
pub(crate) mod persistent_agent_registry;
/// Models plans and their lifecycle within the Core.
pub mod plan;
pub mod plan_artifact;
pub(crate) mod policy_gate;
pub(crate) mod prd;
pub mod project_quality_contract;
pub mod prompt_cache_planner;
pub(crate) mod provider_resilience;
pub(crate) mod retained_child;
/// Models trust and lifecycle for skill sources.
pub mod skill_source_lifecycle;
pub(crate) mod structured_response_contract;
pub(crate) mod support_bundle;
pub mod tool_simulation_runtime;
pub mod workspace_state_checkpoints;
pub use provider_resilience::{
    default_tool_specs, filter_readonly_tools, handle_provider_error, is_retriable_error,
    ProviderResilienceConfig,
};
mod agent_evidence;
pub(crate) mod receipt_trace;
pub(crate) mod recovery;
pub mod run_policy;
/// Replay-safe termination condition algebra re-exported from `evohime-hive-contract`.
pub use evohime_hive_contract::composable_termination_conditions;
pub use recovery::{classify_tool_outcome, DenialSource, ToolFailureKind, ToolOutcome};
pub(crate) mod refinement;
pub(crate) mod scope;
pub mod skill_registry;
pub mod skill_trust_pipeline;
/// Provides task-scoped memory identifiers and operations.
pub mod task_memory;
pub(crate) mod task_worktree_isolation;
/// Bounded team coordination policies re-exported from `evohime-hive-contract`.
pub use evohime_hive_contract::team_coordination_policies;
/// Bounded team resource budget contracts re-exported from `evohime-hive-contract`.
pub use evohime_hive_contract::team_resource_budget;
mod trace_diagnostics;
pub mod typed_agent_handoff_contract;
pub use task_memory::project_scope_id;
pub(crate) mod agent_git_change_sets;
/// Read-only integration preflight for verified isolated child drafts.
pub use agent_git_change_sets::isolated_children;
pub(crate) mod architect_editor_model_pipeline;
mod core_protocol;
mod local_assistant_chat_lifecycle;
mod local_assistant_followup;
mod local_assistant_read_only;
mod local_assistant_selected_seed;
mod ordinary_chat_turn_queue;
pub mod plan_context;
/// Read-only multi-model plan review re-exported from `evohime-receipts`.
pub use evohime_receipts::plan_review;
pub(crate) mod file_effect_recovery;
pub mod prompt_strategy;
pub(crate) mod resume_conversation;
pub(crate) mod task_checkpoint;
pub(crate) mod task_resume;
pub(crate) mod telemetry;
/// Transitional re-export: the visual workflow builder lives in the isolated
/// `workflow-engine` service crate.
pub mod visual_workflow_builder {
    pub use evohime_workflow::visual_workflow_builder::*;
}
/// Transitional re-export: the typed `workflow/v1` contract lives in the
/// isolated `workflow-engine` service crate.
pub mod workflow {
    pub use evohime_workflow::workflow::*;
}
pub(crate) mod workflow_adapters;
/// Transitional re-export: the workflow execution runner lives in the isolated
/// `workflow-engine` service crate.
pub mod workflow_execution {
    pub use evohime_workflow::workflow_execution::*;
}
pub(crate) mod workflow_package;
/// Bounded workflow block registry contract exercised by the eval suite.
pub mod workflow_registry {
    pub use evohime_workflow::workflow_registry::*;
}
/// Deterministic workflow execution planner exercised by the eval suite.
pub mod workflow_runner {
    pub use evohime_workflow::workflow_runner::*;
}
/// Workflow runtime stepping primitives exercised by the eval suite.
pub mod workflow_runtime;
mod workflow_trace;
/// Bounded built-in workflow templates exercised by the eval suite.
pub mod workflow_templates {
    pub use evohime_workflow::workflow_templates::*;
}
/// Models workspace operations available to the Core.
pub mod workspace;
pub(crate) mod workspace_rag;
pub use core_protocol::*;
mod core_journal;
mod core_journal_device_hub;
mod core_journal_hive_codex;
pub(crate) mod owner_effect_coordinator;
pub use core_journal::*;
/// Ambient persistence port of the durable journal (episodes, utterances,
/// proposals, retention passes).
pub mod core_journal_ambient;
mod core_lifecycle;
pub use core_lifecycle::{
    attach_permission_audit_sink, spawn_ambient_retention, spawn_approval_gc,
    spawn_model_provenance_retention, spawn_receipt_retention, spawn_workspace_index_maintenance,
};
mod core_agent;
pub(crate) use core_agent::*;
mod sqlite_inspection_tool;
pub use core_agent::{
    AgentRunError, ApprovalCoordinator, ModelAgent, RoutingApprovalRegistry, SelectedCodexModel,
    SelectedModel, SharedModelGateway, TaskExecutor, ToolAgent, WorkflowRuntimeState,
};
mod core_coordinator;
pub use core_coordinator::TaskCoordinator;
mod bounded_tasks;
mod chat_worktree;
mod core_domains;
pub(crate) use core_domains::*;
pub(crate) mod adapter_contract;
/// Transitional re-export: automation trigger contracts live in the isolated
/// `workflow-engine` service crate.
pub mod automation {
    pub use evohime_workflow::automation::*;
}
/// Transitional re-export: automation acceptance fixtures live in the isolated
/// `workflow-engine` service crate.
pub mod automation_acceptance {
    pub use evohime_workflow::automation_acceptance::*;
}
/// Transitional re-export: automation runtime primitives live in the isolated
/// `workflow-engine` service crate.
pub mod automation_runtime {
    pub use evohime_workflow::automation_runtime::*;
}
pub mod core_assets;
#[cfg(test)]
mod core_tests;
/// Transitional re-export: the durable background execution contract lives in
/// the isolated `workflow-engine` service crate.
pub mod durable_background_execution {
    pub use evohime_workflow::durable_background_execution::*;
}
pub(crate) mod durable_background_execution_runtime;
pub mod module_registry;
/// Bounded model and tool coordination for embedded platform clients.
pub mod portable_agent;
/// Portable recurring agent authorization and durable outcomes.
pub mod portable_background;
/// Scoped user-controlled memory and retrieval for embedded runtimes.
pub mod portable_memory;
/// Shared model dispatch and usage journaling for embedded platform runtimes.
pub mod portable_model_session;
/// Durable foreground turn lifecycle for embedded runtimes.
pub mod portable_task;
pub mod target_contract;
pub mod user_chat_image;
