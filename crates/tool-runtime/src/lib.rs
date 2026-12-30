#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]
//! Tool manifests, execution policy, registries, and built-in tool adapters.
//!
//! The crate exposes capability checks and metadata used by Core to prepare,
//! authorize, and run tools. Concrete adapters are grouped by tool category.

/// Action lifecycle contracts and console-facing requests.
pub mod action;
/// Installed application catalog and executable resolution.
pub mod app_catalog;
/// Platform declarations and live tool availability.
pub mod availability;
/// Developer-oriented utility tools.
pub mod developer_utilities;
/// Named execution policy profiles and their resolution.
pub mod execution_policy_profiles;
/// Structural input-schema enforcement at the registry boundary.
mod input_schema;
/// Core-owned kernel host contract used by the `run_analysis` tool.
pub mod kernel_host;
/// Tool manifest schema and validation contracts.
pub mod manifest;
pub mod mcp_server_registry;
/// Network access capability and host allow-list controls.
pub mod network_capability;
/// Closed owner-authorized existing-file effect worker.
pub mod owner_file_effect;
mod project_validation_policy;
mod registry;
/// Workspace file operations guarded against revision races.
pub mod revision_safe_workspace_files;
mod risk;
mod sandbox;
mod shell_command;
mod shell_env;
mod ssrf;
/// Bounded tool lifecycle telemetry.
pub mod telemetry;
/// Catalog and status for available toolkits.
pub mod toolkit;
mod tools;

/// Input adapters for Core-owned tool catalog and skill meta-tools.
pub use tools::meta::{
    not_found as meta_tool_not_found, parse_describe as parse_tool_describe,
    parse_search as parse_tool_search, parse_skill_load, SKILL_LOAD_NAME,
};

/// Public action execution contracts.
pub use action::{ActionConsole, ActionRequest, ActionStatus};
/// Application catalog types and catalog filename.
pub use app_catalog::{AppCatalog, AppEntry, Resolution as AppResolution, CATALOG_FILE_NAME};
/// Platform declarations and live availability evaluation.
pub use availability::{
    current_desktop_surface, current_headless_surface, current_platform, evaluate_manifest,
    evaluate_registry, executable_on_path, AvailabilityEnvironment, ToolAvailability,
    ToolAvailabilityStatus, ToolRegistryDiagnostics,
};
/// Execution policy profile types and errors.
pub use execution_policy_profiles::{
    ExecutionPolicyError, ExecutionPolicyProfile, ResolvedExecutionProfile,
};
/// Kernel host contract for the declared `run_analysis` tool.
pub use kernel_host::{
    AnalysisOperation, AnalysisSensitivity, KernelHost, KernelTaskBinding, KernelToolError,
    KernelToolObjectRef, KernelToolRequest, KernelToolResult,
};
/// Manifest validation, side effect, and origin contracts.
pub use manifest::{
    builtin_input_schema, builtin_output_schema, canonical_tool_id, tool_namespace, ApprovalMode,
    ExecutionRoute, ExternalDependency, HeadlessSupport, HostPlatform, ManifestError,
    NetworkAccess, PlatformBackend, PlatformDeclaration, PlatformSupport, SideEffectClass,
    ToolLifecycleState, ToolManifest, ToolOrigin, MANIFEST_KIND,
};
/// Registry, tool context, preflight, and result contracts.
pub use registry::{
    local_assistant_read_only_tool_allowed, local_assistant_scoped_write_project_policy_allows,
    local_assistant_scoped_write_tool_allowed, ApprovalRequired, LocalAssistantReadOnlyGuard,
    LocalAssistantScopedWriteGuard, ToolContext, ToolDefinition, ToolError, ToolPreflightDecision,
    ToolProgress, ToolRegistry, ToolResult, BUILTIN_TOOL_COUNT, BUILTIN_TOOL_VERSION,
    DEFAULT_TOOL_RESULT_BYTES, LOCAL_ASSISTANT_READ_ONLY_TOOL_IDS,
};
/// Tool risk classification API.
pub use risk::{classify_call_risk, ToolRiskLevel};
/// Workspace sandbox used to scope filesystem access.
pub use sandbox::WorkspaceSandbox;
/// SSRF defenses and process-wide network capability controls.
pub use ssrf::{
    allow_private_targets, assert_safe_http_url, effective_host_allowlist, host_allowlist_from_env,
    lock_host_allowlist, lock_private_override, HostAllowlistGuard, PrivateOverrideGuard,
};
/// Tool lifecycle telemetry API.
pub use telemetry::{TelemetryBuffer, TelemetrySummary, ToolLifecycle, ToolTelemetryEvent};
/// Toolkit catalog types and status.
pub use toolkit::{ToolkitCatalog, ToolkitEntry, ToolkitError, ToolkitStatus};
/// Built-in agent tool adapter.
pub use tools::agent;
/// Declared analysis kernel tool adapter.
pub use tools::analysis;
/// Built-in archive tool adapter.
pub use tools::archive;
/// Built-in browser tool adapter.
pub use tools::browser;
/// Typed Core-owned browser session tool contract.
pub mod browser_session {
    pub use crate::tools::browser_session::{DESCRIPTION, NAME, PERMISSIONS, TIMEOUT};
}
/// Built-in Cargo tool adapter.
pub use tools::cargo;
/// Built-in filesystem tool adapter.
pub use tools::filesystem;
/// Extended filesystem tool adapter.
pub use tools::filesystem_advanced;
/// Built-in Git tool adapter.
pub use tools::git;
/// Git co-author trailer helper for EvoHime commits.
pub use tools::git::{with_evohime_co_author, EVOHIME_CO_AUTHOR_TRAILER};
/// Extended Git tool adapter.
pub use tools::git_advanced;
/// Core goal verification tool adapter.
pub use tools::goal;
/// Core-owned chat image-generation tool contract.
pub use tools::image_generation;
/// Core-owned local observation tool contract.
pub use tools::local_observation;
/// Log inspection tool adapter.
pub use tools::logs;
/// Model Context Protocol tool adapter.
pub use tools::mcp;
/// Project memory tool adapter.
pub use tools::memory;
/// Queen self-development tools and their safety gates.
pub use tools::self_development;
/// Read-only SQLite database inspection tool adapter.
pub use tools::sqlite_inspect;
/// Patch, search, shell, and file-writing adapters.
pub use tools::{patch, search, shell, write};

/// Registered tool ids that exist only for compatibility diagnostics and must
/// never be offered to the model.
pub use tools::browser_session::RETIRED_NAMES as RETIRED_TOOL_IDS;

/// Classifies direct publication calls for Core authorization checks.
pub use project_validation_policy::{
    is_git_push_call, is_publication_call, is_release_publication_call,
};
