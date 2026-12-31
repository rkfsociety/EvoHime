//! Owner-side manual specialist CRUD over the existing project and canonical agent stores.
//!
//! The authenticated Shell is the only caller. These operations do not start a
//! task, grant a capability, change provider configuration, or select a route.

use crate::{
    agent_role_profiles::{self as profiles, AgentRoleProfile, BudgetDefaults, ExecutionMode},
    hive_settings::{HiveProject, HiveSettings, HIVE_SETTINGS_SCOPE},
    persistent_agent_registry::{
        self as agents, LifecycleStatus, OrganizationScope, OrganizationScopeKind, PersistentAgent,
        RoleProfileRef,
    },
    EventJournal,
};
use evohime_hive_contract::{
    project_specialists::{
        MembershipState, ModelPolicy, ModelRouteRef, ProjectSpecialistMembership,
        ResolvedModelConfig, SpecialistInstruction, TrustedMembershipRefs, CONTRACT_VERSION,
    },
    settings::HiveExecutionBackend,
};
use evohime_local_storage::{
    hive_project_specialist_store::{
        self as store, AssignmentState, PinnedSpecialist, ProfileWrite, RevisionPin,
        SaveSpecialistInput, SpecialistMembership, SpecialistReceipt, SpecialistState,
        SpecialistStoreError,
    },
    schema_driven_agent_configuration_store,
};
use evohime_model_gateway::ModelGatewayConfig;
use serde::{Deserialize, Serialize};
use std::path::Path;

const MAX_REQUEST_BYTES: usize = 32 * 1024;
const MAX_PAGE: usize = 32;
const MAX_FUTURE_MS: i64 = 300_000;

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    List {
        project_id: String,
        after: Option<String>,
        limit: usize,
        #[serde(default)]
        include_route_catalog: bool,
    },
    Get {
        project_id: String,
        expected_binding_digest: String,
        specialist_id: String,
    },
    Save {
        project_id: String,
        expected_binding_digest: String,
        operation_id: String,
        requested_at_ms: i64,
        specialist_id: Option<String>,
        expected: Option<Expected>,
        draft: Box<Draft>,
    },
    SetState {
        project_id: String,
        expected_binding_digest: String,
        operation_id: String,
        requested_at_ms: i64,
        specialist_id: String,
        expected: Expected,
        state: MembershipState,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    binding_revision: u64,
    agent: RevisionPin,
    profile: RevisionPin,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    display_name: String,
    role_slug: String,
    priority: u8,
    state: MembershipState,
    instruction: String,
    model_policy: ModelPolicy,
}

#[derive(Serialize)]
struct Metadata {
    membership: ProjectSpecialistMembership,
    display_name: String,
    requested_tools: Vec<String>,
    assignment_state: Option<AssignmentState>,
    assignment_block_reason: Option<&'static str>,
}

#[derive(Serialize)]
struct EditView {
    metadata: Metadata,
    instruction: String,
}

#[derive(Serialize)]
struct Page {
    project_binding_digest: String,
    rows: Vec<Metadata>,
    next_after: Option<String>,
    configured_routes: Vec<ConfiguredRouteChoice>,
    inherited_runtime_unavailable_reason: Option<&'static str>,
}

#[derive(Serialize)]
struct ConfiguredRouteChoice {
    settings: ResolvedModelConfig,
    selectable: bool,
    unsupported_reason: Option<&'static str>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ResultView {
    List { page: Page },
    Get { specialist: Box<EditView> },
    Save { receipt: SpecialistReceipt },
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

fn valid_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= max
        && !value
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
}

/// Exact namespace reserved for owner-created specialist profiles.
pub(crate) fn is_specialist_profile_namespace(value: &str) -> bool {
    value
        .strip_prefix("specialist-profile-")
        .is_some_and(valid_operation_id)
}

fn valid_operation_id(value: &str) -> bool {
    uuid::Uuid::parse_str(value)
        .is_ok_and(|id| id.get_version_num() == 4 && id.to_string() == value)
}

#[cfg(windows)]
pub(crate) fn native_directory_identity(path: &Path) -> Result<String, &'static str> {
    use std::{
        mem::MaybeUninit,
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| "project_identity_unavailable")?;
    if !file
        .metadata()
        .map_err(|_| "project_identity_unavailable")?
        .is_dir()
    {
        return Err("project_identity_unavailable");
    }
    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // SAFETY: File owns the live directory handle; the output is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, info.as_mut_ptr()) } == 0 {
        return Err("project_identity_unavailable");
    }
    // SAFETY: successful GetFileInformationByHandle initialized the output.
    let info = unsafe { info.assume_init() };
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0)
        || (info.ftCreationTime.dwHighDateTime == 0 && info.ftCreationTime.dwLowDateTime == 0)
    {
        return Err("project_identity_unavailable");
    }
    Ok(format!(
        "windows:{}:{}:{}:{}:{}",
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        info.ftCreationTime.dwHighDateTime,
        info.ftCreationTime.dwLowDateTime
    ))
}

#[cfg(unix)]
pub(crate) fn native_directory_identity(path: &Path) -> Result<String, &'static str> {
    use std::os::unix::fs::MetadataExt;
    let file = std::fs::File::open(path).map_err(|_| "project_identity_unavailable")?;
    let metadata = file
        .metadata()
        .map_err(|_| "project_identity_unavailable")?;
    let named = std::fs::symlink_metadata(path).map_err(|_| "project_identity_unavailable")?;
    if !metadata.is_dir()
        || !named.is_dir()
        || named.file_type().is_symlink()
        || metadata.dev() != named.dev()
        || metadata.ino() != named.ino()
        || metadata.ino() == 0
    {
        return Err("project_identity_unavailable");
    }
    // Do not fall back to mutable directory timestamps or a mere path hash.
    // The creation time distinguishes a replacement after native ID reuse.
    let birth = metadata
        .created()
        .map_err(|_| "project_identity_unavailable")?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "project_identity_unavailable")?;
    Ok(format!(
        "unix:{}:{}:{}:{}",
        metadata.dev(),
        metadata.ino(),
        birth.as_secs(),
        birth.subsec_nanos()
    ))
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn native_directory_identity(_path: &Path) -> Result<String, &'static str> {
    Err("project_identity_unavailable")
}

/// Shared owner/runtime binding to the exact registered directory object.
/// A missing directory, moved root, symlink or replacement fails closed, and
/// a filesystem without a stable native identity cannot admit specialists.
pub(crate) fn project_binding_digest(project: &HiveProject) -> Result<String, &'static str> {
    if !valid_id(&project.project_id) || !Path::new(&project.path).is_absolute() {
        return Err("invalid_project_binding");
    }
    let canonical = std::fs::canonicalize(&project.path).map_err(|_| "project_unavailable")?;
    if !canonical.is_dir() {
        return Err("project_unavailable");
    }
    let rendered = canonical.to_str().ok_or("invalid_project_binding")?;
    let exact = if let Some(stripped) = rendered.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{stripped}")
    } else if let Some(stripped) = rendered.strip_prefix(r"\\?\") {
        stripped.to_owned()
    } else {
        rendered.to_owned()
    };
    if exact != project.path {
        return Err("project_binding_changed");
    }
    let native = native_directory_identity(&canonical)?;
    // Re-check the name after opening a native handle to reject observed races.
    if std::fs::canonicalize(&project.path).ok().as_ref() != Some(&canonical)
        || native_directory_identity(&canonical)? != native
    {
        return Err("project_binding_changed");
    }
    Ok(crate::sha256_hex(
        format!(
            "hive-specialist-project-v1\0{}:{}{}:{}:{}",
            project.project_id.len(),
            project.project_id,
            exact.len(),
            exact,
            native
        )
        .as_bytes(),
    ))
}

fn storage_error(error: SpecialistStoreError) -> &'static str {
    match error {
        SpecialistStoreError::Invalid(_) => "invalid_specialist_request",
        SpecialistStoreError::Missing(_) => "specialist_not_found",
        SpecialistStoreError::Stale(_) => "specialist_revision_conflict",
        SpecialistStoreError::HashMismatch(_) | SpecialistStoreError::Integrity(_) => {
            "specialist_integrity_mismatch"
        }
        SpecialistStoreError::ReplayConflict => "specialist_operation_conflict",
        SpecialistStoreError::AssignmentBusy => "specialist_assignment_busy_or_unknown",
        SpecialistStoreError::AssignmentConflict => "specialist_assignment_conflict",
        _ => "specialist_storage_unavailable",
    }
}

fn state_to_store(value: MembershipState) -> SpecialistState {
    match value {
        MembershipState::Active => SpecialistState::Active,
        MembershipState::Paused => SpecialistState::Paused,
        MembershipState::Archived => SpecialistState::Archived,
    }
}

fn state_from_store(value: SpecialistState) -> MembershipState {
    match value {
        SpecialistState::Active => MembershipState::Active,
        SpecialistState::Paused => MembershipState::Paused,
        SpecialistState::Archived => MembershipState::Archived,
    }
}

fn agent_status(value: MembershipState) -> LifecycleStatus {
    match value {
        MembershipState::Active => LifecycleStatus::Active,
        MembershipState::Paused | MembershipState::Archived => LifecycleStatus::Paused,
    }
}

fn configured_routes(
    settings: &HiveSettings,
    gateway: Option<&ModelGatewayConfig>,
) -> Vec<ResolvedModelConfig> {
    let mut result = Vec::new();
    if let Some(gateway) = gateway {
        for (name, profile, model, effort) in [
            (
                "hive",
                settings.hive_provider_profile.as_deref(),
                settings.hive_model.as_deref(),
                settings.hive_reasoning_effort.clone(),
            ),
            (
                "hive_fallback",
                settings.hive_fallback_provider_profile.as_deref(),
                settings.hive_fallback_model.as_deref(),
                settings.hive_reasoning_effort.clone(),
            ),
        ] {
            let (Some(route), Some(configured_profile), Some(configured_model)) =
                (gateway.routes.get(name), profile, model)
            else {
                continue;
            };
            let route_profile = route.provider_profile_id.map(|p| p.as_str());
            if route_profile.unwrap_or(route.provider.as_str()) != configured_profile
                || route.literouter.model != configured_model
            {
                continue;
            }
            let value = ResolvedModelConfig {
                route: ModelRouteRef {
                    backend: HiveExecutionBackend::ModelGateway,
                    route_ref: name.to_owned(),
                    provider: Some(route.provider.as_str().to_owned()),
                    provider_profile: route_profile.map(str::to_owned),
                },
                model: configured_model.to_owned(),
                reasoning_effort: effort,
            };
            if value.validate().is_ok() {
                result.push(value);
            }
        }
    }
    if let Some(model) = &settings.hive_codex_model {
        let value = ResolvedModelConfig {
            route: ModelRouteRef {
                backend: HiveExecutionBackend::CodexCli,
                route_ref: "codex_cli".into(),
                provider: None,
                provider_profile: None,
            },
            model: model.clone(),
            reasoning_effort: settings.hive_codex_reasoning_effort.clone(),
        };
        if value.validate().is_ok() {
            result.push(value);
        }
    }
    result
}

fn route_support(route: &ResolvedModelConfig) -> Result<(), &'static str> {
    if route.route.backend != HiveExecutionBackend::ModelGateway
        || route.route.route_ref != "hive"
        || !matches!(
            route.route.provider.as_deref(),
            Some("literouter" | "openai_compatible" | "openai_responses")
        )
        || route.route.provider_profile.as_deref() == Some("cloudflare_workers_ai")
    {
        return Err("specialist_backend_or_route_unavailable");
    }
    if route.reasoning_effort.as_deref().is_some_and(|effort| {
        let provider = route
            .route
            .provider
            .as_deref()
            .and_then(evohime_model_gateway::providers::ProviderKind::parse);
        let effort = evohime_model_gateway::ReasoningEffort::from_str_opt(effort);
        !provider.zip(effort).is_some_and(|(provider, effort)| {
            crate::core_agent::specialist_reasoning_effort_supported(provider, &route.model, effort)
        })
    }) {
        return Err("specialist_reasoning_unavailable");
    }
    Ok(())
}

fn inherited_runtime_unavailable_reason(
    settings: &HiveSettings,
    routes: &[ResolvedModelConfig],
) -> Option<&'static str> {
    if settings.hive_execution_backend != HiveExecutionBackend::ModelGateway {
        return Some("specialist_backend_or_route_unavailable");
    }
    match routes.iter().find(|r| r.route.route_ref == "hive") {
        Some(route) => route_support(route).err(),
        None => Some("specialist_route_not_configured"),
    }
}

fn route_choices(routes: Vec<ResolvedModelConfig>) -> Vec<ConfiguredRouteChoice> {
    routes
        .into_iter()
        .map(|settings| {
            let support = route_support(&settings);
            ConfiguredRouteChoice {
                settings,
                selectable: support.is_ok(),
                unsupported_reason: support.err(),
            }
        })
        .collect()
}

fn validate_policy(
    policy: &ModelPolicy,
    routes: &[ResolvedModelConfig],
) -> Result<(), &'static str> {
    policy
        .validate()
        .map_err(|_| "invalid_specialist_model_policy")?;
    if let ModelPolicy::Pinned { route, .. } = policy {
        let configured = routes
            .iter()
            .find(|candidate| candidate.route == *route)
            .ok_or("specialist_route_not_configured")?;
        let resolved = policy
            .resolve(configured)
            .map_err(|_| "invalid_specialist_model_policy")?;
        if resolved != *configured {
            return Err("specialist_model_or_effort_not_configured");
        }
        route_support(&resolved)?;
    }
    Ok(())
}

fn role_tools(role: &str) -> Vec<String> {
    crate::core_agent::hive_delegation::builtin_role_allowed_tools(role)
        .or_else(|| crate::core_agent::hive_delegation::builtin_role_allowed_tools("researcher"))
        .unwrap_or_default()
}

fn decoded(
    pinned: &PinnedSpecialist,
) -> Result<(Metadata, PersistentAgent, AgentRoleProfile), &'static str> {
    let m = &pinned.membership;
    let agent: PersistentAgent =
        serde_json::from_slice(&pinned.agent_json).map_err(|_| "specialist_integrity_mismatch")?;
    let profile: AgentRoleProfile = serde_json::from_slice(&pinned.profile_json)
        .map_err(|_| "specialist_integrity_mismatch")?;
    agents::normalize_and_validate_agent(&agent).map_err(|_| "specialist_integrity_mismatch")?;
    let profile_hash =
        profiles::canonical_hash(&profile).map_err(|_| "specialist_integrity_mismatch")?;
    let policy: ModelPolicy =
        serde_json::from_str(&m.model_policy_json).map_err(|_| "specialist_integrity_mismatch")?;
    let state = state_from_store(m.state);
    let membership = ProjectSpecialistMembership {
        schema_version: CONTRACT_VERSION,
        project_id: m.project_id.clone(),
        project_binding_digest: m.project_binding_digest.clone(),
        specialist_id: m.specialist_id.clone(),
        binding_revision: m.binding_revision,
        agent_revision: m.agent.revision,
        agent_hash: m.agent.hash.clone(),
        profile_id: m.profile_id.clone(),
        profile_revision: m.profile.revision,
        profile_hash: m.profile.hash.clone(),
        role_slug: m.role_slug.clone(),
        priority: m.priority,
        state,
        model_policy: policy,
    };
    membership
        .validate_against(&TrustedMembershipRefs {
            project_id: &agent.organization_scope.id,
            project_binding_digest: &m.project_binding_digest,
            specialist_id: &agent.id,
            agent_revision: agent.revision,
            agent_hash: &agent.content_hash,
            profile_id: &profile.id,
            profile_revision: profile.revision,
            profile_hash: &profile_hash,
        })
        .map_err(|_| "specialist_integrity_mismatch")?;
    if agent.organization_scope.kind != OrganizationScopeKind::Project
        || agent.status != agent_status(state)
        || agent.role_profile_ref.id != profile.id
        || agent.role_profile_ref.revision != profile.revision
        || agent.role_profile_ref.content_hash != profile_hash
        || agent.execution_policy_refs != profile.tools
        || profile
            .tools
            .iter()
            .any(|tool| !role_tools(&m.role_slug).contains(tool))
        || agent.reporting_to_agent_id.is_some()
        || !agent.default_goal_bindings.is_empty()
        || !agent.responsibility_scope.is_empty()
        || profile.execution_mode != ExecutionMode::Ai
        || !profile.skills.is_empty()
        || !profile.constraints.is_empty()
        || !profile.input_contract.is_empty()
        || !profile.output_contract.is_empty()
        || SpecialistInstruction::new(profile.objective.clone()).is_err()
        || !valid_text(&profile.objective, 8192)
    {
        return Err("specialist_integrity_mismatch");
    }
    Ok((
        Metadata {
            membership,
            display_name: agent.display_name.clone(),
            requested_tools: profile.tools.clone(),
            assignment_state: None,
            assignment_block_reason: None,
        },
        agent,
        profile,
    ))
}

fn assignment_block_reason(state: Option<AssignmentState>) -> Option<&'static str> {
    match state {
        Some(AssignmentState::Reserved) => Some("assignment_reserved"),
        Some(AssignmentState::Running) => Some("assignment_execution_not_confirmed_stopped"),
        Some(AssignmentState::Unknown) => Some("assignment_unknown_recovery_required"),
        _ => None,
    }
}

fn next_revision(value: u64) -> Result<u64, &'static str> {
    value
        .checked_add(1)
        .filter(|v| *v <= i64::MAX as u64)
        .ok_or("specialist_revision_conflict")
}

fn make_profile(
    id: String,
    revision: u64,
    instruction: String,
    tools: Vec<String>,
) -> AgentRoleProfile {
    AgentRoleProfile {
        schema_version: profiles::CONTRACT_VERSION,
        id,
        revision,
        objective: instruction,
        constraints: Vec::new(),
        skills: Vec::new(),
        tools,
        strategy: "Follow the manual specialist instruction within existing project policy.".into(),
        input_contract: Vec::new(),
        output_contract: Vec::new(),
        budget_defaults: BudgetDefaults {
            timeout_ms: 300_000,
            max_steps: 32,
            max_output_bytes: 32 * 1024,
        },
        execution_mode: ExecutionMode::Ai,
    }
}

struct SaveContext<'a> {
    project: &'a HiveProject,
    digest: &'a str,
    routes: &'a [ResolvedModelConfig],
    now_ms: i64,
    owner_request_hash: &'a str,
}

struct SaveDraft {
    operation_id: String,
    requested_at_ms: i64,
    specialist_id: Option<String>,
    expected: Option<Expected>,
    draft: Draft,
}

// Verify the decoded committed result against the *parsed original* request.
// The separately stored receipt digest detects corruption, while exact target
// and draft checks prevent a swapped valid historical receipt from being used
// as this request's answer even if its JSON and digest are both replaced.
fn verify_replayed_owner_receipt(
    connection: &rusqlite::Connection,
    request: &SaveDraft,
    receipt: &SpecialistReceipt,
    pinned: &PinnedSpecialist,
) -> Result<(), &'static str> {
    let (metadata, agent, profile) = decoded(pinned)?;
    let m = &metadata.membership;
    let draft = &request.draft;
    if receipt.operation_id != request.operation_id
        || metadata.display_name != draft.display_name
        || m.role_slug != draft.role_slug
        || m.priority != draft.priority
        || m.state != draft.state
        || m.model_policy != draft.model_policy
        || profile.objective != draft.instruction
        || agent.updated_at_ms != request.requested_at_ms
    {
        return Err("specialist_integrity_mismatch");
    }
    match (request.specialist_id.as_deref(), request.expected.as_ref()) {
        (None, None) => {
            if m.specialist_id != format!("specialist-{}", request.operation_id)
                || m.profile_id != format!("specialist-profile-{}", request.operation_id)
                || m.binding_revision != 1
                || m.agent_revision != 1
                || m.profile_revision != 1
                || agent.created_at_ms != request.requested_at_ms
            {
                return Err("specialist_integrity_mismatch");
            }
        }
        (Some(id), Some(expected)) => {
            if m.specialist_id != id
                || m.binding_revision != next_revision(expected.binding_revision)?
                || m.agent_revision != next_revision(expected.agent.revision)?
            {
                return Err("specialist_integrity_mismatch");
            }
            let previous = store::load_historical(
                connection,
                &receipt.project_id,
                &receipt.project_binding_digest,
                id,
                expected.binding_revision,
            )
            .map_err(storage_error)?
            .ok_or("specialist_integrity_mismatch")?;
            if previous.membership.agent != expected.agent
                || previous.membership.profile != expected.profile
            {
                return Err("specialist_integrity_mismatch");
            }
            let (_, previous_agent, previous_profile) = decoded(&previous)?;
            let changed = profile.objective != previous_profile.objective
                || profile.tools != previous_profile.tools;
            let expected_profile_revision = if changed {
                next_revision(expected.profile.revision)?
            } else {
                expected.profile.revision
            };
            if m.profile_id != previous_profile.id
                || m.profile_revision != expected_profile_revision
                || (!changed && m.profile_hash != expected.profile.hash)
                || agent.created_at_ms != previous_agent.created_at_ms
                || agent.updated_at_ms < previous_agent.updated_at_ms
            {
                return Err("specialist_integrity_mismatch");
            }
        }
        _ => return Err("specialist_integrity_mismatch"),
    }
    Ok(())
}

fn save(
    connection: &mut rusqlite::Connection,
    context: SaveContext<'_>,
    request: SaveDraft,
) -> Result<SpecialistReceipt, &'static str> {
    let SaveDraft {
        operation_id,
        requested_at_ms,
        specialist_id,
        expected,
        draft,
    } = request;
    if !valid_operation_id(&operation_id)
        || requested_at_ms < 0
        || requested_at_ms > context.now_ms.saturating_add(MAX_FUTURE_MS)
        || !valid_text(&draft.display_name, agents::MAX_NAME_BYTES)
        || draft.display_name.chars().any(char::is_control)
        || SpecialistInstruction::new(draft.instruction.clone()).is_err()
        || !valid_text(&draft.instruction, profiles::MAX_TEXT_BYTES)
        || !(1..=100).contains(&draft.priority)
    {
        return Err("invalid_specialist_request");
    }
    if draft.state == MembershipState::Active && !context.project.permissions.read {
        return Err("specialist_project_read_denied");
    }
    // Reconstruct from the exact immutable previous revision, not the latest
    // mutable row. This also lets storage recognize an exact retry after a
    // successful operation whose response was lost. An unrelated newer
    // update with a different operation ID still fails storage CAS.
    let old = match (specialist_id.as_deref(), expected.as_ref()) {
        (None, None) => None,
        (Some(id), Some(expected)) => {
            let pinned = store::load_historical(
                connection,
                &context.project.project_id,
                context.digest,
                id,
                expected.binding_revision,
            )
            .map_err(storage_error)?
            .ok_or("specialist_revision_conflict")?;
            if pinned.membership.agent != expected.agent
                || pinned.membership.profile != expected.profile
            {
                return Err("specialist_revision_conflict");
            }
            Some(decoded(&pinned)?)
        }
        _ => return Err("invalid_specialist_request"),
    };
    // A pure Pause/Archive transition must remain available when a pinned
    // route disappears. It changes no instruction, priority, identity, model
    // policy or requested capability, and storage still enforces current CAS.
    let inactive_state_only = old.as_ref().is_some_and(|(metadata, _, profile)| {
        draft.state != MembershipState::Active
            && draft.state != metadata.membership.state
            && draft.display_name == metadata.display_name
            && draft.role_slug == metadata.membership.role_slug
            && draft.priority == metadata.membership.priority
            && draft.model_policy == metadata.membership.model_policy
            && draft.instruction == profile.objective
    });
    if !inactive_state_only {
        validate_policy(&draft.model_policy, context.routes)?;
    }
    let requested_tools = if inactive_state_only {
        old.as_ref()
            .map(|(_, _, profile)| profile.tools.clone())
            .ok_or("specialist_integrity_mismatch")?
    } else {
        role_tools(&draft.role_slug)
    };
    let (
        id,
        profile_id,
        binding_revision,
        agent_revision,
        created_at_ms,
        profile_revision,
        profile_changed,
    ) = if let Some((metadata, agent, profile)) = &old {
        if requested_at_ms < agent.updated_at_ms {
            return Err("specialist_revision_conflict");
        }
        let changed = profile.objective != draft.instruction || profile.tools != requested_tools;
        (
            agent.id.clone(),
            profile.id.clone(),
            next_revision(metadata.membership.binding_revision)?,
            next_revision(agent.revision)?,
            agent.created_at_ms,
            if changed {
                next_revision(profile.revision)?
            } else {
                profile.revision
            },
            changed,
        )
    } else {
        (
            format!("specialist-{operation_id}"),
            format!("specialist-profile-{operation_id}"),
            1,
            1,
            requested_at_ms,
            1,
            true,
        )
    };
    let profile = if profile_changed {
        make_profile(
            profile_id.clone(),
            profile_revision,
            draft.instruction,
            requested_tools,
        )
    } else {
        old.as_ref()
            .map(|(_, _, profile)| profile.clone())
            .ok_or("specialist_integrity_mismatch")?
    };
    let profile_hash =
        profiles::canonical_hash(&profile).map_err(|_| "invalid_specialist_instruction")?;
    let profile_json =
        serde_json::to_vec(&profile).map_err(|_| "invalid_specialist_instruction")?;
    let profile_pin = RevisionPin {
        revision: profile_revision,
        hash: profile_hash.clone(),
    };
    let mut agent = PersistentAgent {
        schema_version: agents::CONTRACT_VERSION,
        id: id.clone(),
        revision: agent_revision,
        display_name: draft.display_name,
        role_profile_ref: RoleProfileRef {
            id: profile_id.clone(),
            revision: profile_revision,
            content_hash: profile_hash,
        },
        organization_scope: OrganizationScope {
            kind: OrganizationScopeKind::Project,
            id: context.project.project_id.clone(),
        },
        reporting_to_agent_id: None,
        responsibility_scope: Vec::new(),
        default_goal_bindings: Vec::new(),
        execution_policy_refs: profile.tools.clone(),
        status: agent_status(draft.state),
        created_at_ms,
        updated_at_ms: requested_at_ms,
        content_hash: String::new(),
    };
    agent.content_hash = agents::canonical_hash(&agent).map_err(|_| "invalid_specialist_agent")?;
    agents::normalize_and_validate_agent(&agent).map_err(|_| "invalid_specialist_agent")?;
    let agent_pin = RevisionPin {
        revision: agent_revision,
        hash: agent.content_hash.clone(),
    };
    let agent_json = serde_json::to_vec(&agent).map_err(|_| "invalid_specialist_agent")?;
    let model_policy_json = serde_json::to_string(&draft.model_policy)
        .map_err(|_| "invalid_specialist_model_policy")?;
    let membership = SpecialistMembership {
        project_id: context.project.project_id.clone(),
        project_binding_digest: context.digest.to_owned(),
        specialist_id: id,
        binding_revision,
        agent: agent_pin,
        profile_id,
        profile: profile_pin,
        role_slug: draft.role_slug,
        priority: draft.priority,
        state: state_to_store(draft.state),
        model_policy_hash: crate::sha256_hex(model_policy_json.as_bytes()),
        model_policy_json,
    };
    // Validate the same typed projection used by the runtime before any
    // canonical record, CAS history or receipt is committed.
    decoded(&PinnedSpecialist {
        membership: membership.clone(),
        agent_json: agent_json.clone(),
        profile_json: profile_json.clone(),
    })?;
    store::save_bundle(
        connection,
        &SaveSpecialistInput {
            operation_id: &operation_id,
            owner_request_hash: Some(context.owner_request_hash),
            expected_binding_revision: expected.as_ref().map(|value| value.binding_revision),
            expected_agent: expected.as_ref().map(|value| &value.agent),
            membership: &membership,
            agent_json: &agent_json,
            profile: if profile_changed {
                ProfileWrite::NewRevision {
                    expected_current: expected.as_ref().map(|value| &value.profile),
                    profile_json: &profile_json,
                }
            } else {
                ProfileWrite::ExistingRevision
            },
            actor: "owner_shell",
            now_ms: context.now_ms,
        },
    )
    .map_err(storage_error)
}

fn operate(
    connection: &mut rusqlite::Connection,
    settings: &HiveSettings,
    gateway: Option<&ModelGatewayConfig>,
    request: Request,
    now_ms: i64,
    owner_request_hash: &str,
) -> Result<ResultView, &'static str> {
    let project_id = match &request {
        Request::List { project_id, .. }
        | Request::Get { project_id, .. }
        | Request::Save { project_id, .. }
        | Request::SetState { project_id, .. } => project_id,
    };
    let project = settings
        .project_by_id(project_id)
        .ok_or("project_not_registered")?;
    if project.project_id.as_str() != project_id.as_str() {
        return Err("project_not_registered");
    }
    let project_id = project.project_id.as_str();
    let digest = project_binding_digest(project)?;
    let routes = configured_routes(settings, gateway);
    match request {
        Request::List { after, limit, .. } => {
            if !(1..=MAX_PAGE).contains(&limit) {
                return Err("invalid_specialist_page");
            }
            let page =
                store::list_project(connection, project_id, &digest, after.as_deref(), limit)
                    .map_err(storage_error)?;
            let mut rows = Vec::with_capacity(page.rows.len());
            for row in page.rows {
                let pinned =
                    store::load_current(connection, project_id, &digest, &row.specialist_id)
                        .map_err(storage_error)?
                        .ok_or("specialist_integrity_mismatch")?;
                let mut metadata = decoded(&pinned)?.0;
                metadata.assignment_state = store::assignment_status_for_specialist(
                    connection,
                    project_id,
                    &digest,
                    &row.specialist_id,
                )
                .map_err(storage_error)?
                .map(|record| record.state);
                metadata.assignment_block_reason =
                    assignment_block_reason(metadata.assignment_state);
                rows.push(metadata);
            }
            let inherited_runtime_unavailable_reason =
                inherited_runtime_unavailable_reason(settings, &routes);
            Ok(ResultView::List {
                page: Page {
                    project_binding_digest: digest,
                    rows,
                    next_after: page.next_after,
                    configured_routes: route_choices(routes),
                    inherited_runtime_unavailable_reason,
                },
            })
        }
        Request::Get {
            expected_binding_digest,
            specialist_id,
            ..
        } => {
            if expected_binding_digest != digest {
                return Err("project_binding_changed");
            }
            let pinned = store::load_current(connection, project_id, &digest, &specialist_id)
                .map_err(storage_error)?
                .ok_or("specialist_not_found")?;
            let (mut metadata, _, profile) = decoded(&pinned)?;
            metadata.assignment_state = store::assignment_status_for_specialist(
                connection,
                project_id,
                &digest,
                &specialist_id,
            )
            .map_err(storage_error)?
            .map(|record| record.state);
            metadata.assignment_block_reason = assignment_block_reason(metadata.assignment_state);
            Ok(ResultView::Get {
                specialist: Box::new(EditView {
                    metadata,
                    instruction: profile.objective,
                }),
            })
        }
        Request::Save {
            expected_binding_digest,
            operation_id,
            requested_at_ms,
            specialist_id,
            expected,
            draft,
            ..
        } => {
            if expected_binding_digest != digest {
                return Err("project_binding_changed");
            }
            if !valid_operation_id(&operation_id) {
                return Err("invalid_specialist_request");
            }
            // Recover only the exact authenticated request whose original owner
            // receipt committed. Current route/access/time checks apply to new
            // mutations, not retrieval of already committed metadata.
            let request = SaveDraft {
                operation_id,
                requested_at_ms,
                specialist_id,
                expected,
                draft: *draft,
            };
            if let Some((receipt, pinned)) = store::lookup_owner_receipt(
                connection,
                project_id,
                &digest,
                &request.operation_id,
                owner_request_hash,
            )
            .map_err(storage_error)?
            {
                verify_replayed_owner_receipt(connection, &request, &receipt, &pinned)?;
                return Ok(ResultView::Save { receipt });
            }
            let receipt = save(
                connection,
                SaveContext {
                    project,
                    digest: &digest,
                    routes: &routes,
                    now_ms,
                    owner_request_hash,
                },
                request,
            )?;
            Ok(ResultView::Save { receipt })
        }
        Request::SetState {
            expected_binding_digest,
            operation_id,
            requested_at_ms,
            specialist_id,
            expected,
            state,
            ..
        } => {
            if expected_binding_digest != digest
                || !valid_operation_id(&operation_id)
                || !matches!(state, MembershipState::Paused | MembershipState::Archived)
            {
                return Err("invalid_specialist_request");
            }
            let pinned = store::load_historical(
                connection,
                project_id,
                &digest,
                &specialist_id,
                expected.binding_revision,
            )
            .map_err(storage_error)?
            .ok_or("specialist_revision_conflict")?;
            if pinned.membership.agent != expected.agent
                || pinned.membership.profile != expected.profile
            {
                return Err("specialist_revision_conflict");
            }
            let (metadata, agent, profile) = decoded(&pinned)?;
            let model_policy = serde_json::from_str(&pinned.membership.model_policy_json)
                .map_err(|_| "specialist_integrity_mismatch")?;
            let draft = Draft {
                display_name: agent.display_name,
                role_slug: metadata.membership.role_slug,
                priority: metadata.membership.priority,
                state,
                instruction: profile.objective,
                model_policy,
            };
            let request = SaveDraft {
                operation_id,
                requested_at_ms,
                specialist_id: Some(specialist_id),
                expected: Some(expected),
                draft,
            };
            if let Some((receipt, pinned)) = store::lookup_owner_receipt(
                connection,
                project_id,
                &digest,
                &request.operation_id,
                owner_request_hash,
            )
            .map_err(storage_error)?
            {
                verify_replayed_owner_receipt(connection, &request, &receipt, &pinned)?;
                return Ok(ResultView::Save { receipt });
            }
            let receipt = save(
                connection,
                SaveContext {
                    project,
                    digest: &digest,
                    routes: &routes,
                    now_ms,
                    owner_request_hash,
                },
                request,
            )?;
            Ok(ResultView::Save { receipt })
        }
    }
}

/// Executes one already authenticated owner operation against the held Core
/// database lock, preserving the grant's serialization with revoke/update.
pub(crate) fn execute_signed(
    connection: &mut rusqlite::Connection,
    settings: &HiveSettings,
    gateway: Option<&ModelGatewayConfig>,
    payload: &str,
    now_ms: i64,
    authenticated_request_hash: &str,
) -> serde_json::Value {
    if payload.len() > MAX_REQUEST_BYTES {
        return serde_json::json!({"accepted":false,"error_code":"invalid_specialist_request"});
    }
    let request = match serde_json::from_str::<Request>(payload) {
        Ok(request) => request,
        Err(_) => {
            return serde_json::json!({"accepted":false,"error_code":"invalid_specialist_request"})
        }
    };
    if matches!(&request, Request::Get { .. }) {
        return serde_json::json!({"accepted":false,"error_code":"permission_denied"});
    }
    // The route catalog is opt-in so installed older clients retain their
    // closed legacy list response and need no new pairing.
    let include_route_catalog = matches!(
        &request,
        Request::List {
            include_route_catalog: true,
            ..
        }
    );
    // The signed caller authenticates a distinct grant/revision/target/intent
    // domain. Never reuse the native owner's raw payload hash for replay.
    match operate(
        connection,
        settings,
        gateway,
        request,
        now_ms,
        authenticated_request_hash,
    ) {
        Ok(ResultView::List { page }) => {
            let configured_routes: Vec<_> = page
                .configured_routes
                .into_iter()
                .filter(|choice| {
                    choice.settings.route.backend == HiveExecutionBackend::ModelGateway
                        && choice.settings.route.route_ref == "hive"
                })
                .collect();
            let rows: Vec<_> = page
                .rows
                .into_iter()
                .map(|row| {
                    let member = row.membership;
                    serde_json::json!({
                        "specialist_id":member.specialist_id,
                        "binding_revision":member.binding_revision,
                        "agent":{"revision":member.agent_revision,"hash":member.agent_hash},
                        "profile_id":member.profile_id,
                        "profile":{"revision":member.profile_revision,"hash":member.profile_hash},
                        "display_name":row.display_name,
                        "role_slug":member.role_slug,
                        "priority":member.priority,
                        "state":member.state,
                        "assignment_state":row.assignment_state,
                    })
                })
                .collect();
            // Existing model policies and owner profile configuration remain private.
            // The optional catalog exposes only closed primary-route metadata.
            let mut projection = serde_json::json!({
                "project_binding_digest":page.project_binding_digest,
                "rows":rows,"next_after":page.next_after,
            });
            if include_route_catalog {
                // Only an explicitly requested primary route; never credentials or fallback.
                projection["configured_routes"] = serde_json::json!(configured_routes);
                projection["inherited_runtime_unavailable_reason"] =
                    serde_json::json!(page.inherited_runtime_unavailable_reason);
            }
            serde_json::json!({"accepted":true,"result":{"kind":"list","page":projection}})
        }
        Ok(ResultView::Save { receipt }) => serde_json::json!({"accepted":true,"result":{
            "kind":"save","receipt":{
                "operation_id":receipt.operation_id,"project_id":receipt.project_id,
                "project_binding_digest":receipt.project_binding_digest,
                "specialist_id":receipt.specialist_id,
                "binding_revision":receipt.binding_revision,
                "agent":{"revision":receipt.agent.revision,"hash":receipt.agent.hash},
                "profile_id":receipt.profile_id,
                "profile":{"revision":receipt.profile.revision,"hash":receipt.profile.hash},
                "state":receipt.state,"committed_at_ms":receipt.committed_at_ms,
            }
        }}),
        Ok(ResultView::Get { .. }) => {
            serde_json::json!({"accepted":false,"error_code":"permission_denied"})
        }
        Err(code) => serde_json::json!({"accepted":false,"error_code":code}),
    }
}

/// Direct, correlated owner response; instructions are only returned for one
/// explicitly requested member, never list/receipt/broadcast or trace.
pub(crate) async fn handle(
    journal: &EventJournal,
    gateway: Option<&ModelGatewayConfig>,
    payload: &str,
    request_id: &str,
    owner_shell: bool,
) -> serde_json::Value {
    let result = async {
        if !owner_shell {
            return Err("unauthorized");
        }
        if payload.len() > MAX_REQUEST_BYTES {
            return Err("invalid_specialist_request");
        }
        let request: Request =
            serde_json::from_str(payload).map_err(|_| "invalid_specialist_request")?;
        // Same lock order as the settings owner: settings first, then journal.
        // Do not call async journal settings helpers (which re-lock) while
        // holding either guard. The registered project cannot change between
        // validation and the atomic specialist transaction.
        let settings_db = journal.settings_database.lock().await;
        let (_, snapshot, _) = schema_driven_agent_configuration_store::load(
            settings_db.connection(),
            HIVE_SETTINGS_SCOPE,
        )
        .map_err(|_| "specialist_storage_unavailable")?
        .ok_or("project_not_registered")?;
        let settings =
            HiveSettings::from_json(&snapshot).map_err(|_| "invalid_project_settings")?;
        let mut database = journal.database.lock().await;
        let owner_request_hash = crate::sha256_hex(payload.as_bytes());
        let outcome = operate(
            database.connection_mut(),
            &settings,
            gateway,
            request,
            crate::task_memory::now_millis() as i64,
            &owner_request_hash,
        );
        drop(database);
        drop(settings_db);
        outcome
    }
    .await;
    match result {
        Ok(view) => serde_json::json!({"request_id":request_id,"accepted":true,"result":view}),
        Err(code) => {
            serde_json::json!({"request_id":request_id,"accepted":false,"error_code":code})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn draft(instruction: &str, state: &str) -> Value {
        json!({
            "display_name":"Project reviewer",
            "role_slug":"reviewer",
            "priority":1,
            "state":state,
            "instruction":instruction,
            "model_policy":{"kind":"inherit"}
        })
    }

    async fn call(journal: &EventJournal, request: &Value, owner: bool) -> Value {
        handle(
            journal,
            None,
            &request.to_string(),
            "request-fixture",
            owner,
        )
        .await
    }

    fn expected(receipt: &Value) -> Value {
        json!({"binding_revision":receipt["binding_revision"],"agent":receipt["agent"],"profile":receipt["profile"]})
    }

    #[tokio::test]
    async fn signed_specialist_metadata_and_receipt_replay_remain_isolated() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let journal = EventJournal::open(dir.path().join("journal.db")).unwrap();
        let mut settings = HiveSettings::default();
        let project_id = settings
            .register_project(&root.to_string_lossy(), Some("A"), Default::default())
            .unwrap()
            .project_id
            .clone();
        journal.save_hive_settings(&settings).await.unwrap();
        let digest = project_binding_digest(settings.project_by_id(&project_id).unwrap()).unwrap();
        let now = crate::task_memory::now_millis() as i64;
        let op = uuid::Uuid::new_v4().to_string();
        let create = json!({
            "operation":"save","project_id":project_id,"expected_binding_digest":digest,
            "operation_id":op,"requested_at_ms":now,
            "draft":draft("Private instruction fixture", "active")
        });
        let payload = create.to_string();
        let grant_a = crate::sha256_hex(b"grant-a:revision-1");
        let grant_b = crate::sha256_hex(b"grant-b:revision-1");
        let revised_grant = crate::sha256_hex(b"grant-a:revision-2");
        {
            let mut db = journal.database().lock().await;
            let first = execute_signed(
                db.connection_mut(),
                &settings,
                None,
                &payload,
                now,
                &grant_a,
            );
            assert_eq!(first["accepted"], true);
            assert_eq!(
                execute_signed(
                    db.connection_mut(),
                    &settings,
                    None,
                    &payload,
                    now,
                    &grant_a
                ),
                first
            );
            for hash in [
                &grant_b,
                &revised_grant,
                &crate::sha256_hex(payload.as_bytes()),
            ] {
                assert_eq!(
                    execute_signed(db.connection_mut(), &settings, None, &payload, now, hash)
                        ["accepted"],
                    false
                );
            }
            let list = json!({"operation":"list","project_id":project_id,"limit":1}).to_string();
            let result = execute_signed(db.connection_mut(), &settings, None, &list, now, &grant_a);
            assert_eq!(result["accepted"], true);
            let page = &result["result"]["page"];
            assert_eq!(page["rows"].as_array().unwrap().len(), 1);
            assert!(page.get("configured_routes").is_none());
            assert!(page.get("inherited_runtime_unavailable_reason").is_none());
            let catalog_list = json!({"operation":"list","project_id":project_id,"limit":1,
                "include_route_catalog":true})
            .to_string();
            let catalog_result = execute_signed(
                db.connection_mut(),
                &settings,
                None,
                &catalog_list,
                now,
                &grant_a,
            );
            assert_eq!(catalog_result["accepted"], true);
            assert_eq!(
                catalog_result["result"]["page"]["configured_routes"],
                json!([])
            );
            assert!(catalog_result["result"]["page"]
                .get("inherited_runtime_unavailable_reason")
                .is_some());
            assert!(page["rows"][0].get("model_policy").is_none());
            assert!(page["rows"][0].get("membership").is_none());
            assert!(!result.to_string().contains("Private instruction fixture"));
        }
        // Native owner path must not recover a signed receipt by sharing the
        // exact payload and operation identifier.
        assert_eq!(call(&journal, &create, true).await["accepted"], false);
    }

    #[tokio::test]
    async fn owner_crud_exact_scope_canonical_pin_and_replay() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("private-root-a-fixture");
        let b = dir.path().join("b");
        std::fs::create_dir(&a).unwrap();
        std::fs::create_dir(&b).unwrap();
        let journal = EventJournal::open(dir.path().join("journal.db")).unwrap();
        let mut settings = HiveSettings::default();
        let a_id = settings
            .register_project(&a.to_string_lossy(), Some("A"), Default::default())
            .unwrap()
            .project_id
            .clone();
        let b_id = settings
            .register_project(&b.to_string_lossy(), Some("B"), Default::default())
            .unwrap()
            .project_id
            .clone();
        journal.save_hive_settings(&settings).await.unwrap();
        let digest = project_binding_digest(settings.project_by_id(&a_id).unwrap()).unwrap();
        let list = json!({"operation":"list","project_id":a_id,"limit":1});
        assert_eq!(
            call(&journal, &list, false).await["error_code"],
            "unauthorized"
        );
        assert_eq!(
            call(&journal, &list, true).await["result"]["page"]["rows"],
            json!([])
        );
        let now = crate::task_memory::now_millis() as i64;
        let op = uuid::Uuid::new_v4().to_string();
        let create = json!({
            "operation":"save","project_id":a_id,"expected_binding_digest":digest,
            "operation_id":op,"requested_at_ms":now,
            "draft":draft("Private project instruction fixture", "active")
        });
        assert_eq!(
            call(&journal, &create, false).await["error_code"],
            "unauthorized"
        );
        let first = call(&journal, &create, true).await;
        assert_eq!(first["accepted"], true);
        let receipt = first["result"]["receipt"].clone();
        assert_eq!(receipt["binding_revision"], 1);
        assert!(!first
            .to_string()
            .contains("Private project instruction fixture"));
        let id = receipt["specialist_id"].as_str().unwrap();
        assert_eq!(call(&journal, &create, true).await, first);
        // Generic registry paths cannot independently revise, resolve or
        // assign this canonical specialist even with application scope.
        for operation in [
            "revise",
            "pause",
            "retire",
            "reporting_set",
            "resolve",
            "assignment_create",
        ] {
            let error = journal
                .persistent_agent_registry_command(agents::RegistryCommand {
                    operation: operation.into(),
                    agent_id: id.to_owned(),
                    owner_scope: "application:application".into(),
                    actor: "user".into(),
                    payload: b"{}".to_vec(),
                    expected_revision: 1,
                    idempotency_key: uuid::Uuid::new_v4().to_string(),
                })
                .await
                .unwrap_err();
            assert!(error
                .to_string()
                .contains("managed_specialist_owner_required"));
        }
        let page = call(&journal, &list, true).await;
        assert_eq!(page["result"]["page"]["rows"].as_array().unwrap().len(), 1);
        assert!(!page
            .to_string()
            .contains("Private project instruction fixture"));
        assert!(!page.to_string().contains("private-root-a-fixture"));
        assert_eq!(
            page["result"]["page"]["rows"][0]["membership"]["profile_hash"],
            receipt["profile"]["hash"]
        );
        assert!(page["result"]["page"]["rows"][0]["requested_tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool == "read"));
        assert!(!page["result"]["page"]["rows"][0]["requested_tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool == "write"));
        let get = json!({"operation":"get","project_id":a_id,"expected_binding_digest":digest,"specialist_id":id});
        assert_eq!(
            call(&journal, &get, false).await["error_code"],
            "unauthorized"
        );
        assert_eq!(
            call(&journal, &get, true).await["result"]["specialist"]["instruction"],
            "Private project instruction fixture"
        );
        let wrong_project = json!({"operation":"get","project_id":b_id,"expected_binding_digest":digest,"specialist_id":id});
        assert_eq!(
            call(&journal, &wrong_project, true).await["error_code"],
            "project_binding_changed"
        );
        let foreign = json!({"operation":"get","project_id":b_id,"expected_binding_digest":project_binding_digest(settings.project_by_id(&b_id).unwrap()).unwrap(),"specialist_id":id});
        assert_eq!(
            call(&journal, &foreign, true).await["error_code"],
            "specialist_not_found"
        );
        let mut changed_replay = create.clone();
        changed_replay["draft"]["instruction"] = json!("different");
        assert_eq!(
            call(&journal, &changed_replay, true).await["error_code"],
            "specialist_operation_conflict"
        );
        let update = json!({
            "operation":"save","project_id":a_id,"expected_binding_digest":digest,
            "operation_id":uuid::Uuid::new_v4().to_string(),"requested_at_ms":now,
            "specialist_id":id,"expected":expected(&receipt),
            "draft":draft("Private project instruction fixture", "archived")
        });
        let archived = call(&journal, &update, true).await;
        assert_eq!(archived["accepted"], true);
        let archive_receipt = &archived["result"]["receipt"];
        assert_eq!(archive_receipt["binding_revision"], 2);
        assert_eq!(archive_receipt["profile"], receipt["profile"]);
        assert_eq!(call(&journal, &create, true).await, first);
        let mut stale = update.clone();
        stale["operation_id"] = json!(uuid::Uuid::new_v4().to_string());
        assert_eq!(
            call(&journal, &stale, true).await["error_code"],
            "specialist_revision_conflict"
        );
        let restore = json!({
            "operation":"save","project_id":a_id,"expected_binding_digest":digest,
            "operation_id":uuid::Uuid::new_v4().to_string(),"requested_at_ms":now,
            "specialist_id":id,"expected":expected(archive_receipt),
            "draft":draft("New instruction fixture", "active")
        });
        let restored = call(&journal, &restore, true).await;
        assert_eq!(restored["accepted"], true);
        assert_eq!(restored["result"]["receipt"]["profile"]["revision"], 2);
        assert_eq!(
            call(&journal, &get, true).await["result"]["specialist"]["instruction"],
            "New instruction fixture"
        );
        // Lost ACK replay still retrieves historical metadata after permission
        // and provider settings change; new mutations do not bypass read policy.
        settings
            .projects
            .iter_mut()
            .find(|p| p.project_id == a_id)
            .unwrap()
            .permissions
            .read = false;
        journal.save_hive_settings(&settings).await.unwrap();
        assert_eq!(call(&journal, &create, true).await, first);
        assert_eq!(
            call(&journal, &create, false).await["error_code"],
            "unauthorized"
        );
        // Replacing a directory at the same registered path is a distinct
        // native identity even though the path string has not changed.
        let retired = dir.path().join("retired-original");
        std::fs::rename(&a, &retired).unwrap();
        std::fs::create_dir(&a).unwrap();
        assert_ne!(
            project_binding_digest(settings.project_by_id(&a_id).unwrap()).unwrap(),
            digest
        );
        assert_eq!(
            call(&journal, &get, true).await["error_code"],
            "project_binding_changed"
        );
        assert_eq!(
            call(&journal, &list, true).await["error_code"],
            "specialist_integrity_mismatch"
        );
        // Project relocation never reveals or reattaches old membership.
        let moved = dir.path().join("moved");
        std::fs::create_dir(&moved).unwrap();
        settings
            .update_project(&a_id, Some(&moved.to_string_lossy()), None, None)
            .unwrap();
        journal.save_hive_settings(&settings).await.unwrap();
        assert_eq!(
            call(&journal, &get, true).await["error_code"],
            "project_binding_changed"
        );
        assert_eq!(
            call(&journal, &list, true).await["error_code"],
            "specialist_integrity_mismatch"
        );
    }

    #[test]
    fn exact_configured_route_and_model_policy_only() {
        use evohime_hive_contract::project_specialists::{ModelSelection, ReasoningPolicy};
        let configured = ResolvedModelConfig {
            route: ModelRouteRef {
                backend: HiveExecutionBackend::ModelGateway,
                route_ref: "hive".into(),
                provider: Some("openai_compatible".into()),
                provider_profile: Some("rout".into()),
            },
            model: "vendor/model".into(),
            reasoning_effort: None,
        };
        let routes = vec![configured.clone()];
        let allowed = ModelPolicy::Pinned {
            route: configured.route.clone(),
            model: ModelSelection::Pinned {
                model: configured.model.clone(),
            },
            reasoning_effort: ReasoningPolicy::Inherit,
        };
        assert_eq!(validate_policy(&allowed, &routes), Ok(()));
        assert_eq!(validate_policy(&ModelPolicy::Inherit, &[]), Ok(()));
        let mut fallback = configured.clone();
        fallback.route.route_ref = "hive_fallback".into();
        assert_eq!(
            route_support(&fallback),
            Err("specialist_backend_or_route_unavailable")
        );
        let mut reasoning = configured.clone();
        reasoning.reasoning_effort = Some("medium".into());
        assert_eq!(route_support(&reasoning), Ok(()));
        reasoning.reasoning_effort = Some("xhigh".into());
        assert_eq!(
            route_support(&reasoning),
            Err("specialist_reasoning_unavailable")
        );
        for (provider, profile) in [
            ("ollama", None),
            ("local", None),
            ("openai_compatible", Some("cloudflare_workers_ai")),
        ] {
            let mut unsupported = configured.clone();
            unsupported.route.provider = Some(provider.into());
            unsupported.route.provider_profile = profile.map(str::to_owned);
            assert_eq!(
                route_support(&unsupported),
                Err("specialist_backend_or_route_unavailable")
            );
            assert_eq!(
                inherited_runtime_unavailable_reason(&HiveSettings::default(), &[unsupported]),
                Some("specialist_backend_or_route_unavailable")
            );
        }
        assert_eq!(
            inherited_runtime_unavailable_reason(&HiveSettings::default(), &[]),
            Some("specialist_route_not_configured")
        );
        let wrong_model = ModelPolicy::Pinned {
            route: configured.route.clone(),
            model: ModelSelection::Pinned {
                model: "other/model".into(),
            },
            reasoning_effort: ReasoningPolicy::Inherit,
        };
        assert_eq!(
            validate_policy(&wrong_model, &routes),
            Err("specialist_model_or_effort_not_configured")
        );
        let mut wrong_route = configured.route;
        wrong_route.route_ref = "default".into();
        let wrong = ModelPolicy::Pinned {
            route: wrong_route,
            model: ModelSelection::Inherit,
            reasoning_effort: ReasoningPolicy::Inherit,
        };
        assert_eq!(
            validate_policy(&wrong, &routes),
            Err("specialist_route_not_configured")
        );
    }

    #[test]
    fn configured_route_catalog_matches_exact_model_and_effort_without_credentials() {
        use evohime_hive_contract::project_specialists::{ModelSelection, ReasoningPolicy};
        use evohime_model_gateway::{ModelRouteConfig, ProviderProfileId};
        let settings = HiveSettings {
            hive_provider_profile: Some("rout".into()),
            hive_model: Some("qwen/qwen4-35b".into()),
            hive_reasoning_effort: None,
            ..HiveSettings::default()
        };
        let route = ModelRouteConfig::openai_compatible(
            "test-secret-never-export-this",
            "https://example.invalid/v1",
            "qwen/qwen4-35b",
        )
        .with_provider_profile(ProviderProfileId::Rout, None);
        let gateway = ModelGatewayConfig {
            default_route: "hive".into(),
            routes: [("hive".into(), route)].into_iter().collect(),
        };
        let configured = configured_routes(&settings, Some(&gateway));
        assert_eq!(configured.len(), 1);
        assert_eq!(configured[0].route.route_ref, "hive");
        assert_eq!(
            configured[0].route.provider.as_deref(),
            Some("openai_compatible")
        );
        assert_eq!(
            configured[0].route.provider_profile.as_deref(),
            Some("rout")
        );
        assert_eq!(configured[0].model, "qwen/qwen4-35b");
        assert_eq!(configured[0].reasoning_effort, None);
        let serialized = serde_json::to_string(&route_choices(configured.clone())).unwrap();
        assert!(!serialized.contains("test-secret-never-export-this"));

        let exact = ModelPolicy::Pinned {
            route: configured[0].route.clone(),
            model: ModelSelection::Pinned {
                model: "qwen/qwen4-35b".into(),
            },
            reasoning_effort: ReasoningPolicy::Inherit,
        };
        assert_eq!(validate_policy(&exact, &configured), Ok(()));
        let wrong_model = ModelPolicy::Pinned {
            route: configured[0].route.clone(),
            model: ModelSelection::Pinned {
                model: "qwen/other".into(),
            },
            reasoning_effort: ReasoningPolicy::Inherit,
        };
        assert_eq!(
            validate_policy(&wrong_model, &configured),
            Err("specialist_model_or_effort_not_configured")
        );
        let wrong_effort_pin = ModelPolicy::Pinned {
            route: configured[0].route.clone(),
            model: ModelSelection::Pinned {
                model: "qwen/qwen4-35b".into(),
            },
            reasoning_effort: ReasoningPolicy::Pinned {
                effort: "low".into(),
            },
        };
        assert_eq!(
            validate_policy(&wrong_effort_pin, &configured),
            Err("specialist_model_or_effort_not_configured")
        );
        let mut effort_settings = settings;
        effort_settings.hive_reasoning_effort = Some("medium".into());
        let configured_effort = configured_routes(&effort_settings, Some(&gateway));
        assert_eq!(configured_effort.len(), 1);
        assert_eq!(validate_policy(&exact, &configured_effort), Ok(()));
        assert!(route_choices(configured_effort)[0].selectable);
    }

    #[tokio::test]
    async fn malformed_requests_and_project_permissions_do_not_change_settings() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("project");
        std::fs::create_dir(&a).unwrap();
        let journal = EventJournal::open(dir.path().join("journal.db")).unwrap();
        let mut settings = HiveSettings::default();
        let id = settings
            .register_project(
                &a.to_string_lossy(),
                Some("A"),
                crate::hive_settings::HiveProjectPermissions {
                    read: false,
                    ..Default::default()
                },
            )
            .unwrap()
            .project_id
            .clone();
        journal.save_hive_settings(&settings).await.unwrap();
        let digest = project_binding_digest(settings.project_by_id(&id).unwrap()).unwrap();
        let create = json!({
            "operation":"save","project_id":id,"expected_binding_digest":digest,
            "operation_id":uuid::Uuid::new_v4().to_string(),"requested_at_ms":crate::task_memory::now_millis() as i64,
            "draft":draft("fixture", "active")
        });
        assert_eq!(
            call(&journal, &create, true).await["error_code"],
            "specialist_project_read_denied"
        );
        let mut unknown = create.clone();
        unknown["draft"]["permissions"] = json!({"edit":true});
        assert_eq!(
            call(&journal, &unknown, true).await["error_code"],
            "invalid_specialist_request"
        );
        let mut stale = create.clone();
        stale["expected_binding_digest"] = json!("0".repeat(64));
        assert_eq!(
            call(&journal, &stale, true).await["error_code"],
            "project_binding_changed"
        );
        let oversized = json!({"operation":"list","project_id":id,"limit":33});
        assert_eq!(
            call(&journal, &oversized, true).await["error_code"],
            "invalid_specialist_page"
        );
        assert_eq!(
            journal
                .hive_settings()
                .await
                .unwrap()
                .project_by_id(&id)
                .unwrap()
                .permissions,
            settings.project_by_id(&id).unwrap().permissions
        );
    }
    #[tokio::test]
    async fn same_project_valid_receipt_swap_cannot_answer_original_request() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("project");
        std::fs::create_dir(&a).unwrap();
        let journal = EventJournal::open(dir.path().join("journal.db")).unwrap();
        let mut settings = HiveSettings::default();
        let id = settings
            .register_project(&a.to_string_lossy(), Some("A"), Default::default())
            .unwrap()
            .project_id
            .clone();
        journal.save_hive_settings(&settings).await.unwrap();
        let digest = project_binding_digest(settings.project_by_id(&id).unwrap()).unwrap();
        let now = crate::task_memory::now_millis() as i64;
        let first = json!({
            "operation":"save","project_id":id,"expected_binding_digest":digest,
            "operation_id":uuid::Uuid::new_v4().to_string(),"requested_at_ms":now,
            "draft":draft("same canonical draft", "active")
        });
        let mut second = first.clone();
        second["operation_id"] = json!(uuid::Uuid::new_v4().to_string());
        assert_eq!(call(&journal, &first, true).await["accepted"], true);
        let another = call(&journal, &second, true).await;
        assert_eq!(another["accepted"], true);
        let mut swapped: SpecialistReceipt =
            serde_json::from_value(another["result"]["receipt"].clone()).unwrap();
        swapped.operation_id = first["operation_id"].as_str().unwrap().to_owned();
        let bytes = serde_json::to_vec(&swapped).unwrap();
        // Simulate corruption of the receipt and its digest, while the
        // independent original request fingerprint remains correct. Both
        // historical records and the swapped draft are otherwise valid.
        {
            let database = journal.database.lock().await;
            database.connection().execute(
                "UPDATE hive_project_specialist_operations SET receipt_json=?1,receipt_digest=?2 WHERE operation_id=?3",
                rusqlite::params![bytes,crate::sha256_hex(&bytes),swapped.operation_id],
            ).unwrap();
        }
        let rejected = call(&journal, &first, true).await;
        assert_eq!(rejected["accepted"], false);
        assert_eq!(rejected["error_code"], "specialist_integrity_mismatch");
        assert!(rejected.get("result").is_none());
        let database = journal.database.lock().await;
        let count: i64 = database
            .connection()
            .query_row("SELECT COUNT(*) FROM hive_project_specialists", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 2);
    }

    #[tokio::test]
    async fn vanished_pinned_route_allows_only_state_only_inactive_transition() {
        use evohime_model_gateway::ModelRouteConfig;
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("project");
        std::fs::create_dir(&a).unwrap();
        let journal = EventJournal::open(dir.path().join("journal.db")).unwrap();
        let mut settings = HiveSettings::default();
        let id = settings
            .register_project(&a.to_string_lossy(), Some("A"), Default::default())
            .unwrap()
            .project_id
            .clone();
        settings.hive_provider_profile = Some("openai_responses".into());
        settings.hive_model = Some("fixture-model".into());
        settings.hive_reasoning_effort = None;
        journal.save_hive_settings(&settings).await.unwrap();
        let gateway = ModelGatewayConfig {
            default_route: "hive".into(),
            routes: [(
                "hive".into(),
                ModelRouteConfig::openai_responses(
                    "fixture-key",
                    "https://example.invalid/v1",
                    "fixture-model",
                ),
            )]
            .into_iter()
            .collect(),
        };
        let digest = project_binding_digest(settings.project_by_id(&id).unwrap()).unwrap();
        let now = crate::task_memory::now_millis() as i64;
        let mut create = json!({
            "operation":"save","project_id":id,"expected_binding_digest":digest,
            "operation_id":uuid::Uuid::new_v4().to_string(),"requested_at_ms":now,
            "draft":draft("fixture instruction", "active")
        });
        create["draft"]["model_policy"] = json!({
            "kind":"pinned",
            "route":{"backend":"model_gateway","route_ref":"hive","provider":"openai_responses","provider_profile":null},
            "model":{"kind":"inherit"},"reasoning_effort":{"kind":"inherit"}
        });
        let first = handle(
            &journal,
            Some(&gateway),
            &create.to_string(),
            "request-fixture",
            true,
        )
        .await;
        assert_eq!(first["accepted"], true);
        let receipt = &first["result"]["receipt"];
        let mut pause = create.clone();
        pause["operation_id"] = json!(uuid::Uuid::new_v4().to_string());
        pause["specialist_id"] = receipt["specialist_id"].clone();
        pause["expected"] = expected(receipt);
        pause["draft"]["state"] = json!("paused");
        let mut changed = pause.clone();
        changed["draft"]["instruction"] = json!("changed instruction");
        assert_eq!(
            call(&journal, &changed, true).await["error_code"],
            "specialist_route_not_configured"
        );
        // No gateway: pinned policy is no longer available, but a pure
        // safety transition does not create a new policy/profile.
        let paused = call(&journal, &pause, true).await;
        assert_eq!(paused["accepted"], true);
        assert_eq!(paused["result"]["receipt"]["profile"], receipt["profile"]);
        let mut archive = pause.clone();
        archive["operation_id"] = json!(uuid::Uuid::new_v4().to_string());
        archive["expected"] = expected(&paused["result"]["receipt"]);
        archive["draft"]["state"] = json!("archived");
        let archived = call(&journal, &archive, true).await;
        assert_eq!(archived["accepted"], true);
        assert_eq!(archived["result"]["receipt"]["profile"], receipt["profile"]);
        let mut activate = archive.clone();
        activate["operation_id"] = json!(uuid::Uuid::new_v4().to_string());
        activate["expected"] = expected(&archived["result"]["receipt"]);
        activate["draft"]["state"] = json!("active");
        assert_eq!(
            call(&journal, &activate, true).await["error_code"],
            "specialist_route_not_configured"
        );
        // Lost original ACK remains retrievable with no current route.
        assert_eq!(call(&journal, &create, true).await, first);
    }
}
