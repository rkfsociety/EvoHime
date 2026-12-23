//! Platform declarations and live availability for builtin tools.
//!
//! A manifest states what the product supports. This module answers a
//! different question: whether a specific registered tool can actually run in
//! the current environment. It reads only bounded local facts (host platform,
//! Core gateway presence, configured MCP servers, and executables on `PATH`)
//! and never dispatches a tool or touches workspace content.

use crate::manifest::{
    ExecutionRoute, HeadlessSupport, HostPlatform, PlatformBackend, PlatformSupport, ToolManifest,
};
use crate::ToolRegistry;
use evohime_permissions::Permission;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Availability state of one registered tool in the current environment.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolAvailabilityStatus {
    /// The tool can run with its declared behaviour.
    Available,
    /// The tool can run, but at least one declared capability is missing.
    Degraded,
    /// The tool cannot run in this environment.
    Unavailable,
    /// The id is kept only for legacy refusal and is not offered to the model.
    Retired,
}

/// Bounded availability facts for one tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolAvailability {
    /// Canonical tool id.
    pub tool_id: String,
    /// Evaluated state.
    pub status: ToolAvailabilityStatus,
    /// Stable reason codes, never raw error payloads.
    pub reasons: Vec<String>,
    /// Required executables that were not found.
    pub missing_programs: Vec<String>,
    /// Whether a headless-only limitation applies.
    pub headless_limited: bool,
}

/// Registry-wide availability and manifest-consistency summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolRegistryDiagnostics {
    /// Host platform used for the evaluation.
    pub platform: HostPlatform,
    /// Whether the evaluation assumed headless Core.
    pub headless: bool,
    /// Number of registered manifests, including retired ids.
    pub registered: usize,
    /// Number of active (non-retired) ids.
    pub active: usize,
    /// Active tools evaluated as available.
    pub available: usize,
    /// Active tools evaluated as degraded.
    pub degraded: usize,
    /// Retired ids kept only for legacy refusal.
    pub retired: usize,
    /// Active tools that cannot run, in name order.
    pub unavailable: Vec<String>,
    /// Required programs missing across unavailable tools, deduplicated.
    pub missing_dependencies: Vec<String>,
    /// Manifest self-consistency issues, bounded by the caller when rendered.
    pub manifest_issues: Vec<String>,
    /// Per-tool evaluation in stable name order.
    pub tools: Vec<ToolAvailability>,
}

/// Local facts used to evaluate tool availability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailabilityEnvironment {
    /// Host platform of the running Core.
    pub platform: HostPlatform,
    /// Whether the running surface is headless Core rather than the desktop shell.
    pub headless: bool,
    /// Whether Core intercepts gateway tools before the registry dispatcher.
    pub core_gateway: bool,
    /// Whether a Core-owned analysis kernel host is attached.
    pub kernel_host: bool,
    /// Number of configured MCP servers with at least one enabled tool.
    pub configured_mcp_servers: usize,
    /// Executable names found on `PATH` (or injected by a test).
    pub available_programs: BTreeSet<String>,
}

/// Programs probed once when an environment is built from the live host.
const PROBED_PROGRAMS: &[&str] = &[
    "git",
    "cargo",
    "tar",
    "zip",
    "unzip",
    "rg",
    "pwsh",
    "powershell",
    "sh",
    "python",
    "python3",
    "py",
    "node",
];

/// Returns the host platform this binary was compiled for.
pub fn current_platform() -> HostPlatform {
    #[cfg(windows)]
    {
        HostPlatform::Windows
    }
    #[cfg(target_os = "linux")]
    {
        HostPlatform::Linux
    }
    #[cfg(target_os = "macos")]
    {
        HostPlatform::Macos
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        HostPlatform::Linux
    }
}

/// Returns whether the current product surface is headless Core.
///
/// The packaged desktop shell exists only on Windows; every other platform is
/// the documented headless Core CLI surface.
pub fn current_headless_surface() -> bool {
    !cfg!(windows)
}

/// Returns whether the current evaluation surface is the Windows desktop.
pub fn current_desktop_surface() -> bool {
    cfg!(windows)
}

impl AvailabilityEnvironment {
    /// Probes the live host and the supplied Core services.
    pub fn probe(core_gateway: bool, kernel_host: bool, configured_mcp_servers: usize) -> Self {
        let mut available_programs = BTreeSet::new();
        for program in PROBED_PROGRAMS {
            if executable_on_path(program).is_some() {
                available_programs.insert((*program).to_owned());
            }
        }
        Self {
            platform: current_platform(),
            headless: current_headless_surface(),
            core_gateway,
            kernel_host,
            configured_mcp_servers,
            available_programs,
        }
    }

    /// Builds an empty environment for tests or offline diagnostics.
    pub fn for_platform(platform: HostPlatform, headless: bool) -> Self {
        Self {
            platform,
            headless,
            core_gateway: true,
            kernel_host: true,
            configured_mcp_servers: 1,
            available_programs: BTreeSet::new(),
        }
    }

    /// Adds executable names that should count as present.
    pub fn with_programs(mut self, programs: &[&str]) -> Self {
        for program in programs {
            self.available_programs.insert((*program).to_owned());
        }
        self
    }

    /// Returns whether an executable name is present in this environment.
    pub fn has_program(&self, program: &str) -> bool {
        self.available_programs.contains(program)
    }
}

/// Resolves an executable name against `PATH` without spawning it.
///
/// Absolute or relative paths are checked directly. Bare names are resolved
/// with `PATHEXT` on Windows and the executable bit on Unix. A missing `PATH`
/// is not an error: the caller simply gets `None`.
pub fn executable_on_path(program: &str) -> Option<PathBuf> {
    if program.trim().is_empty() {
        return None;
    }
    let candidate = Path::new(program);
    if candidate.components().count() > 1 {
        return candidate.is_file().then_some(candidate.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path_var) {
        if let Some(found) = resolve_in_directory(&directory, program) {
            return Some(found);
        }
    }
    None
}

#[cfg(windows)]
fn resolve_in_directory(directory: &Path, program: &str) -> Option<PathBuf> {
    let extensions = std::env::var_os("PATHEXT")
        .map(|value| {
            value
                .to_string_lossy()
                .split(';')
                .filter(|extension| !extension.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter(|extensions| !extensions.is_empty())
        .unwrap_or_else(|| vec![".EXE".into(), ".CMD".into(), ".BAT".into(), ".COM".into()]);
    let direct = directory.join(program);
    if direct.is_file() {
        return Some(direct);
    }
    for extension in extensions {
        let full = directory.join(format!("{program}{extension}"));
        if full.is_file() {
            return Some(full);
        }
    }
    None
}

#[cfg(not(windows))]
fn resolve_in_directory(directory: &Path, program: &str) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let full = directory.join(program);
    let metadata = std::fs::metadata(&full).ok()?;
    if metadata.is_file() && metadata.permissions().mode() & 0o111 != 0 {
        Some(full)
    } else {
        None
    }
}

/// Evaluates one manifest against local environment facts.
pub fn evaluate_manifest(
    manifest: &ToolManifest,
    environment: &AvailabilityEnvironment,
) -> ToolAvailability {
    let mut evaluation = ToolAvailability {
        tool_id: manifest.tool_id.clone(),
        status: ToolAvailabilityStatus::Available,
        reasons: Vec::new(),
        missing_programs: Vec::new(),
        headless_limited: false,
    };
    if !manifest.is_active() {
        evaluation.status = ToolAvailabilityStatus::Retired;
        evaluation.reasons.push("retired".into());
        return evaluation;
    }

    match manifest
        .platforms
        .iter()
        .find(|declaration| declaration.platform == environment.platform)
    {
        None => degrade(
            &mut evaluation,
            ToolAvailabilityStatus::Unavailable,
            "platform_undeclared",
        ),
        Some(declaration) => match declaration.support {
            PlatformSupport::Supported | PlatformSupport::HeadlessOnly => {}
            PlatformSupport::Unverified => {
                merge_status(&mut evaluation.status, ToolAvailabilityStatus::Degraded);
                evaluation.reasons.push("platform_unverified".into());
            }
            PlatformSupport::Unsupported => degrade(
                &mut evaluation,
                ToolAvailabilityStatus::Unavailable,
                "platform_unsupported",
            ),
        },
    }

    if environment.headless {
        match manifest.headless_support {
            HeadlessSupport::Full => {}
            HeadlessSupport::Limited => {
                evaluation.headless_limited = true;
                merge_status(&mut evaluation.status, ToolAvailabilityStatus::Degraded);
                evaluation.reasons.push("headless_limited".into());
            }
            HeadlessSupport::Unsupported => degrade(
                &mut evaluation,
                ToolAvailabilityStatus::Unavailable,
                "headless_unsupported",
            ),
        }
    }

    if manifest.execution_route == ExecutionRoute::CoreGateway && !environment.core_gateway {
        degrade(
            &mut evaluation,
            ToolAvailabilityStatus::Unavailable,
            "core_gateway_unavailable",
        );
    }

    match manifest.platform_backend {
        PlatformBackend::WindowsAppCatalog if environment.platform != HostPlatform::Windows => {
            degrade(
                &mut evaluation,
                ToolAvailabilityStatus::Unavailable,
                "backend_unavailable",
            );
        }
        PlatformBackend::CoreKernelHost if !environment.kernel_host => {
            degrade(
                &mut evaluation,
                ToolAvailabilityStatus::Unavailable,
                "kernel_host_unavailable",
            );
        }
        PlatformBackend::McpCall if environment.configured_mcp_servers == 0 => {
            degrade(
                &mut evaluation,
                ToolAvailabilityStatus::Unavailable,
                "no_mcp_servers_configured",
            );
        }
        PlatformBackend::PlatformShell if !platform_shell_available(environment) => {
            evaluation.reasons.push("platform_shell_missing".into());
            missing_program(
                &mut evaluation,
                crate::tools::command_shell::platform_shell_candidates(),
            );
            merge_status(&mut evaluation.status, ToolAvailabilityStatus::Unavailable);
        }
        PlatformBackend::ScriptInterpreters if !script_interpreter_available(environment) => {
            evaluation
                .reasons
                .push("script_interpreters_missing".into());
            missing_program(
                &mut evaluation,
                &crate::tools::script::interpreter_candidates(),
            );
            merge_status(&mut evaluation.status, ToolAvailabilityStatus::Unavailable);
        }
        _ => {}
    }

    let mut missing_required = false;
    for dependency in &manifest.external_dependencies {
        let present = environment.has_program(&dependency.program);
        if present {
            continue;
        }
        if dependency.optional && manifest.tool_id != crate::tools::search::NAME {
            // `grep` has a built-in fallback, so a missing ripgrep is not a
            // degradation. Every other optional dependency is a real gap when
            // the caller needs that format.
            merge_status(&mut evaluation.status, ToolAvailabilityStatus::Degraded);
            evaluation.reasons.push(format!(
                "optional_dependency_missing:{}",
                dependency.program
            ));
        } else if !dependency.optional {
            missing_required = true;
            evaluation.missing_programs.push(dependency.program.clone());
            evaluation
                .reasons
                .push(format!("dependency_missing:{}", dependency.program));
        }
    }
    if missing_required {
        merge_status(&mut evaluation.status, ToolAvailabilityStatus::Unavailable);
    }

    evaluation.missing_programs.sort_unstable();
    evaluation.missing_programs.dedup();
    evaluation.reasons.sort_unstable();
    evaluation.reasons.dedup();
    evaluation
}
/// Evaluates every registered manifest and checks manifest consistency.
pub fn evaluate_registry(
    registry: &ToolRegistry,
    environment: &AvailabilityEnvironment,
) -> ToolRegistryDiagnostics {
    let manifests = registry.manifests();
    let mut diagnostics = ToolRegistryDiagnostics {
        platform: environment.platform,
        headless: environment.headless,
        registered: manifests.len(),
        active: 0,
        available: 0,
        degraded: 0,
        retired: 0,
        unavailable: Vec::new(),
        missing_dependencies: Vec::new(),
        manifest_issues: Vec::new(),
        tools: Vec::with_capacity(manifests.len()),
    };
    let mut missing = BTreeSet::new();
    for manifest in &manifests {
        if let Err(error) = manifest.validate() {
            diagnostics
                .manifest_issues
                .push(format!("{}: {error}", manifest.tool_id));
        }
        // app_inspect only samples UI metadata; ShellExecute is a conservative
        // access gate, not evidence of mutation. Never weaken the permission.
        let protected_inspection = manifest.tool_id == "app_inspect"
            && manifest.platform_backend == PlatformBackend::WindowsAppCatalog
            && manifest.required_permissions == [Permission::ShellExecute];
        if manifest.side_effect == crate::SideEffectClass::ReadOnly
            && !protected_inspection
            && manifest
                .required_permissions
                .iter()
                .any(|permission| is_write_permission(*permission))
        {
            diagnostics.manifest_issues.push(format!(
                "{}: read-only effect with write permission",
                manifest.tool_id
            ));
        }
        if manifest.retry_class == "idempotent"
            && manifest.side_effect != crate::SideEffectClass::ReadOnly
        {
            diagnostics.manifest_issues.push(format!(
                "{}: idempotent retry class on a mutating tool",
                manifest.tool_id
            ));
        }
        let evaluation = evaluate_manifest(manifest, environment);
        match evaluation.status {
            ToolAvailabilityStatus::Retired => diagnostics.retired += 1,
            ToolAvailabilityStatus::Available => {
                diagnostics.active += 1;
                diagnostics.available += 1;
            }
            ToolAvailabilityStatus::Degraded => {
                diagnostics.active += 1;
                diagnostics.degraded += 1;
            }
            ToolAvailabilityStatus::Unavailable => {
                diagnostics.active += 1;
                diagnostics.unavailable.push(evaluation.tool_id.clone());
                missing.extend(evaluation.missing_programs.iter().cloned());
            }
        }
        diagnostics.tools.push(evaluation);
    }
    diagnostics.unavailable.sort_unstable();
    diagnostics.missing_dependencies = missing.into_iter().collect();
    diagnostics
        .tools
        .sort_by(|left, right| left.tool_id.cmp(&right.tool_id));
    diagnostics
}

fn is_write_permission(permission: Permission) -> bool {
    matches!(
        permission,
        Permission::FilesystemWrite
            | Permission::ShellExecute
            | Permission::ScriptExecute
            | Permission::GitWrite
    )
}

fn platform_shell_available(environment: &AvailabilityEnvironment) -> bool {
    crate::tools::command_shell::platform_shell_candidates()
        .iter()
        .any(|program| environment.has_program(program))
}

fn script_interpreter_available(environment: &AvailabilityEnvironment) -> bool {
    crate::tools::script::interpreter_candidates()
        .iter()
        .any(|program| environment.has_program(program))
}

fn missing_program(evaluation: &mut ToolAvailability, candidates: &[&str]) {
    for candidate in candidates {
        if !evaluation
            .missing_programs
            .iter()
            .any(|known| known.as_str() == *candidate)
        {
            evaluation.missing_programs.push((*candidate).to_owned());
        }
    }
}

fn degrade(evaluation: &mut ToolAvailability, status: ToolAvailabilityStatus, reason: &str) {
    merge_status(&mut evaluation.status, status);
    evaluation.reasons.push(reason.into());
}

fn merge_status(current: &mut ToolAvailabilityStatus, incoming: ToolAvailabilityStatus) {
    let rank = |status: ToolAvailabilityStatus| match status {
        ToolAvailabilityStatus::Available => 0_u8,
        ToolAvailabilityStatus::Degraded => 1,
        ToolAvailabilityStatus::Unavailable => 2,
        ToolAvailabilityStatus::Retired => 3,
    };
    if rank(incoming) > rank(*current) {
        *current = incoming;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PlatformDeclaration, ToolLifecycleState, ToolManifest, MANIFEST_KIND};

    fn manifest(tool_id: &str) -> ToolManifest {
        ToolManifest {
            kind: MANIFEST_KIND.into(),
            tool_id: tool_id.into(),
            version: "1.0.0".into(),
            display_name: tool_id.into(),
            description: tool_id.into(),
            input_schema: serde_json::json!({"type":"object","properties":{},"required":[],"additionalProperties":false}),
            output_schema: serde_json::json!({"type":"object"}),
            capability_class: "filesystem".into(),
            side_effect: crate::SideEffectClass::ReadOnly,
            provider_identity: "builtin".into(),
            required_permissions: vec![Permission::FilesystemRead],
            approval: crate::ApprovalMode::OnPermission,
            workspace_scope: "workspace".into(),
            lifecycle: ToolLifecycleState::Active,
            execution_route: ExecutionRoute::Registry,
            platforms: vec![
                PlatformDeclaration {
                    platform: HostPlatform::Windows,
                    support: PlatformSupport::Supported,
                },
                PlatformDeclaration {
                    platform: HostPlatform::Macos,
                    support: PlatformSupport::Unsupported,
                },
            ],
            platform_backend: PlatformBackend::None,
            external_dependencies: vec![],
            headless_support: HeadlessSupport::Full,
            network_access: crate::NetworkAccess::None,
            network_domains: vec![],
            secret_references: vec![],
            timeout_ms: 1000,
            output_size_limit: 1024,
            retry_class: "idempotent".into(),
            supports_cancellation: false,
            origin: crate::ToolOrigin::Builtin,
            source_reference: "test".into(),
            package_hash: None,
            license: None,
            compatible_core: ">=0.1".into(),
            protocol_version: "1".into(),
        }
    }

    #[test]
    fn absolute_program_paths_are_resolved_without_path_lookup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let program = dir.path().join("probe-tool");
        std::fs::write(&program, b"").expect("write probe");
        assert_eq!(
            executable_on_path(program.to_str().expect("utf8 path")),
            Some(program)
        );
        assert_eq!(executable_on_path(""), None);
    }

    #[test]
    fn retired_ids_are_never_reported_as_available() {
        let mut value = manifest("browser_session_read");
        value.lifecycle = ToolLifecycleState::Retired;
        let evaluation = evaluate_manifest(
            &value,
            &AvailabilityEnvironment::for_platform(HostPlatform::Windows, false),
        );
        assert_eq!(evaluation.status, ToolAvailabilityStatus::Retired);
    }

    #[test]
    fn unsupported_platform_is_unavailable_even_with_programs() {
        let environment = AvailabilityEnvironment::for_platform(HostPlatform::Macos, true)
            .with_programs(&["git", "cargo", "sh"]);
        let evaluation = evaluate_manifest(&manifest("read"), &environment);
        assert_eq!(evaluation.status, ToolAvailabilityStatus::Unavailable);
        assert!(evaluation.reasons.contains(&"platform_unsupported".into()));
    }

    #[test]
    fn unverified_platform_is_degraded_not_available() {
        let mut value = manifest("read");
        value.platforms = vec![PlatformDeclaration {
            platform: HostPlatform::Linux,
            support: PlatformSupport::Unverified,
        }];
        let environment = AvailabilityEnvironment::for_platform(HostPlatform::Linux, true);
        let evaluation = evaluate_manifest(&value, &environment);
        assert_eq!(evaluation.status, ToolAvailabilityStatus::Degraded);
        assert!(evaluation.reasons.contains(&"platform_unverified".into()));
    }

    #[test]
    fn core_gateway_and_kernel_host_presence_are_explicit() {
        let mut value = manifest("run_analysis");
        value.execution_route = ExecutionRoute::CoreGateway;
        value.platform_backend = PlatformBackend::CoreKernelHost;
        let mut environment = AvailabilityEnvironment::for_platform(HostPlatform::Windows, false);
        environment.core_gateway = false;
        environment.kernel_host = false;
        let evaluation = evaluate_manifest(&value, &environment);
        assert_eq!(evaluation.status, ToolAvailabilityStatus::Unavailable);
        assert!(evaluation
            .reasons
            .contains(&"core_gateway_unavailable".into()));
        assert!(evaluation
            .reasons
            .contains(&"kernel_host_unavailable".into()));
    }

    #[test]
    fn missing_required_program_is_unavailable_and_optional_is_degraded() {
        let mut git = manifest("git_status");
        git.external_dependencies = vec![crate::ExternalDependency {
            program: "git".into(),
            purpose: "Git".into(),
            optional: false,
        }];
        let evaluation = evaluate_manifest(
            &git,
            &AvailabilityEnvironment::for_platform(HostPlatform::Windows, false),
        );
        assert_eq!(evaluation.status, ToolAvailabilityStatus::Unavailable);
        assert_eq!(evaluation.missing_programs, vec!["git".to_owned()]);

        let mut archive = manifest("archive_create");
        archive.external_dependencies = vec![
            crate::ExternalDependency {
                program: "tar".into(),
                purpose: "TAR".into(),
                optional: false,
            },
            crate::ExternalDependency {
                program: "zip".into(),
                purpose: "ZIP".into(),
                optional: true,
            },
        ];
        let mut environment = AvailabilityEnvironment::for_platform(HostPlatform::Windows, false);
        environment.available_programs.insert("tar".into());
        let evaluation = evaluate_manifest(&archive, &environment);
        assert_eq!(evaluation.status, ToolAvailabilityStatus::Degraded);
        assert!(evaluation
            .reasons
            .contains(&"optional_dependency_missing:zip".into()));
    }

    #[test]
    fn native_zip_availability_and_protected_inspection_are_consistent() {
        let registry =
            ToolRegistry::bootstrap_with_permissions(evohime_permissions::PermissionEngine::new())
                .with_app_inspector(|_| async { Ok(serde_json::json!({})) });
        let environment = AvailabilityEnvironment::for_platform(HostPlatform::Windows, false)
            .with_programs(&["tar"]);
        let diagnostics = evaluate_registry(&registry, &environment);
        assert!(!diagnostics
            .manifest_issues
            .iter()
            .any(|issue| issue.starts_with("app_inspect:")));
        for name in ["archive_create", "archive_list"] {
            let item = registry.manifest_for(name).expect("archive manifest");
            assert_eq!(
                evaluate_manifest(&item, &environment).status,
                ToolAvailabilityStatus::Available
            );
            let no_tar = AvailabilityEnvironment::for_platform(HostPlatform::Windows, false);
            assert_eq!(
                evaluate_manifest(&item, &no_tar).status,
                ToolAvailabilityStatus::Degraded
            );
        }
    }

    #[test]
    fn mcp_call_requires_a_configured_server_but_discovery_does_not() {
        let mut call = manifest("mcp_call");
        call.platform_backend = PlatformBackend::McpCall;
        let mut environment = AvailabilityEnvironment::for_platform(HostPlatform::Windows, false);
        environment.configured_mcp_servers = 0;
        assert_eq!(
            evaluate_manifest(&call, &environment).status,
            ToolAvailabilityStatus::Unavailable
        );
        call.platform_backend = PlatformBackend::McpRegistry;
        assert_eq!(
            evaluate_manifest(&call, &environment).status,
            ToolAvailabilityStatus::Available
        );
    }

    #[test]
    fn windows_app_backend_is_unavailable_off_windows() {
        let mut value = manifest("app_open");
        value.platforms = vec![PlatformDeclaration {
            platform: HostPlatform::Linux,
            support: PlatformSupport::HeadlessOnly,
        }];
        value.platform_backend = PlatformBackend::WindowsAppCatalog;
        let evaluation = evaluate_manifest(
            &value,
            &AvailabilityEnvironment::for_platform(HostPlatform::Linux, true),
        );
        assert_eq!(evaluation.status, ToolAvailabilityStatus::Unavailable);
        assert!(evaluation.reasons.contains(&"backend_unavailable".into()));
    }
}
