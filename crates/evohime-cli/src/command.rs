/// Mode for `eva bridge ui-snapshot-request`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeUiSnapshotTarget {
    /// Requests an explicitly authorized application-only image, with protected regions masked.
    AppWindow,
    /// Consumes the matching independently authorized window operation receipt.
    AppWindowReceipt,
    /// Requests the legacy appearance theme-card region bound to a prior navigation.
    Appearance {
        /// Exact navigation operation UUID.
        navigation_operation_id: String,
        /// Exact navigation view generation UUID.
        view_generation: String,
    },
}

/// Typed headless CLI operation returned by [`crate::parse_args`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Starts an agent task.
    Run {
        /// Prompt to execute.
        prompt: String,
        /// Workspace path selected for the task.
        workspace: String,
        /// Optional named workflow to execute.
        workflow: Option<String>,
        /// Emit structured JSON events.
        json: bool,
        /// Return after the task has been detached.
        detach: bool,
    },
    /// Reads the terminal status of a task.
    Status {
        /// Task identifier.
        task_id: String,
        /// Emit structured JSON output.
        json: bool,
    },
    /// Streams events for a task until a terminal event arrives.
    Watch {
        /// Task identifier.
        task_id: String,
        /// Emit structured JSON events.
        json: bool,
    },
    /// Requests cancellation of a running task.
    Cancel {
        /// Task identifier.
        task_id: String,
        /// Emit structured JSON output.
        json: bool,
    },
    /// Resumes a task with an unknown external outcome.
    Resume {
        /// Task identifier.
        task_id: String,
        /// Emit structured JSON events.
        json: bool,
    },
    /// Requests local assistant pairing; public key arrives only via stdin.
    BridgeRequest,
    /// Reads the paired project's status with a private key supplied via stdin.
    BridgeStatus {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Explicit registered Hive project target for a full-Hive grant.
        project_id: Option<String>,
    },
    /// Reads registered Hive metadata with an explicitly approved inventory grant.
    BridgeInventory {
        /// Exact owner-approved connection identifier.
        connection_id: String,
    },
    /// Submits one bounded proposal as owner-reviewed data only. Credential and goal arrive via stdin.
    BridgeSubmitProposal {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Stable caller-generated proposal identifier.
        proposal_id: String,
        /// Explicit registered Hive project target for a full-Hive grant.
        project_id: Option<String>,
    },
    /// Reads the status of an own proposal, with the credential supplied via stdin.
    BridgeProposalStatus {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Previously submitted proposal identifier.
        proposal_id: String,
        /// Explicit registered Hive project target for a full-Hive grant.
        project_id: Option<String>,
    },
    /// Cancels an own pending proposal, with the credential supplied via stdin.
    BridgeCancelProposal {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Previously submitted proposal identifier.
        proposal_id: String,
        /// Explicit registered Hive project target for a full-Hive grant.
        project_id: Option<String>,
    },
    /// Requests an owner-authorized fixed Hive pause or resume action.
    BridgeHiveLifecycle {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Registered Hive project target.
        project_id: String,
        /// Stable operation identity, reused only for an identical uncertain request.
        operation_id: String,
        /// Either pause or resume.
        action: String,
    },
    /// Performs one exact-project owner-signed manual specialist operation.
    BridgeHiveProjectSpecialists {
        /// Exact owner-approved connection.
        connection_id: String,
        /// Registered Hive project identity.
        project_id: String,
        /// Stable operation UUID, reused only for identical intent.
        operation_id: String,
        /// One of list, create, revise, pause, or retire.
        action: String,
    },
    /// Reads or changes global Hive autonomy using a separately granted scope.
    BridgeHiveAutonomy {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Stable operation UUID. Reuse only with identical action and revision.
        operation_id: String,
        /// One of status, run, drain, or stop.
        action: String,
        /// Exact Hive settings revision; zero is a read-current sentinel for status only.
        expected_settings_revision: u64,
    },
    /// Queue a read-only ordinary task request; only the owner Shell can admit it.
    BridgeTaskSubmit {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Registered ordinary Shell project identity.
        project_id: String,
        /// Stable operation UUID, reused for an identical uncertain request.
        operation_id: String,
    },
    /// Queue one selected read-only ordinary task request, with settings in stdin.
    BridgeTaskSubmitSelected {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Registered ordinary Shell project identity.
        project_id: String,
        /// Stable operation UUID, reused for an identical uncertain request.
        operation_id: String,
    },
    /// Read bounded status of the caller's ordinary task operation.
    BridgeTaskStatus {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Registered ordinary Shell project identity.
        project_id: String,
        /// Previously used operation UUID.
        operation_id: String,
    },
    /// Enqueues one signed exact-chat follow-up or reads its receipt.
    BridgeTaskFollowup {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Registered ordinary Shell project identity.
        project_id: String,
        /// Exact own previously admitted chat identity.
        chat_id: String,
        /// Stable operation UUID.
        operation_id: String,
        /// True for enqueue; false for receipt-only status.
        enqueue: bool,
        /// Exact selected seed model for the separate selected follow-up command.
        expected_model: Option<String>,
    },
    /// Lists registered ordinary projects without workspace paths.
    BridgeProjectInventory {
        /// Exact owner-approved connection identifier.
        connection_id: String,
    },
    /// Reads content-free ordinary chat metadata under an explicit owner grant.
    BridgeOrdinaryChatReadback {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Exact registered project identifier.
        project_id: String,
        /// Either inventory or snapshot.
        mode: String,
        /// Exact chat identifier for snapshot mode.
        chat_id: Option<String>,
        /// Exact task identifier for snapshot mode.
        task_id: Option<String>,
    },
    /// Creates one owner-authorized ordinary Shell project from a path intent.
    BridgeOrdinaryProjectCreate {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Stable operation UUID.
        operation_id: String,
    },
    /// Reads an exact ordinary creation receipt without repeating its mutation.
    BridgeOrdinaryCreateStatus {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Stable operation UUID.
        operation_id: String,
    },
    /// Reads exact project-bound schedule metadata.
    BridgeScheduleInventory {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Registered Hive project identifier.
        project_id: String,
    },
    /// Changes only future firings of one existing bound schedule.
    BridgeScheduleSetEnabled {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Registered Hive project identifier.
        project_id: String,
        /// Stable operation identity.
        operation_id: String,
        /// Existing schedule identifier.
        schedule_id: String,
        /// Exact previously observed schedule revision digest.
        expected_revision: String,
        /// Requested enabled state.
        enabled: bool,
    },
    /// Requests a trusted local updater status snapshot or check; never applies/restarts.
    BridgeUpdateRequest {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Stable operation identity.
        operation_id: String,
        /// Either status or check.
        action: String,
    },
    /// Reads the own updater operation receipt by exact identity.
    BridgeUpdateReceipt {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Previously requested operation identity.
        operation_id: String,
    },
    /// Requests an independently authorized Eva application image or appearance image, or reads its receipt.
    BridgeUiSnapshot {
        /// Approved connection.
        connection_id: String,
        /// Operation UUID.
        operation_id: String,
        /// Snapshot target, absent when reading a receipt.
        target: Option<BridgeUiSnapshotTarget>,
    },
    /// Requests one typed existing owner UI view, without changing settings or starting work.
    BridgeUiViewRequest {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Stable operation identity.
        operation_id: String,
        /// One allowlisted UI destination.
        view: String,
        /// Exact previously admitted chat identity, only for chat views.
        chat_id: Option<String>,
    },
    /// Reads the own UI view operation receipt by exact identity.
    BridgeUiViewReceipt {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Previously requested operation identity.
        operation_id: String,
    },
    /// Requests or reads the receipt of a typed lifecycle operation on an own disposable chat.
    BridgeChatLifecycle {
        /// Exact owner-approved connection identifier.
        connection_id: String,
        /// Stable operation identity.
        operation_id: String,
        /// Exact registered ordinary project.
        project_id: String,
        /// Exact own previously admitted chat.
        chat_id: String,
        /// Inspect/archive/unarchive/delete for requests; absent for receipt only.
        action: Option<String>,
    },
    /// Reports local Core/client diagnostics.
    Doctor {
        /// Emit structured JSON output.
        json: bool,
    },
}

impl Command {
    /// Identifies the narrow Windows-only local assistant bridge operations.
    pub fn is_local_bridge(&self) -> bool {
        matches!(
            self,
            Self::BridgeRequest
                | Self::BridgeStatus { .. }
                | Self::BridgeInventory { .. }
                | Self::BridgeSubmitProposal { .. }
                | Self::BridgeProposalStatus { .. }
                | Self::BridgeCancelProposal { .. }
                | Self::BridgeHiveLifecycle { .. }
                | Self::BridgeHiveProjectSpecialists { .. }
                | Self::BridgeHiveAutonomy { .. }
                | Self::BridgeTaskSubmit { .. }
                | Self::BridgeTaskSubmitSelected { .. }
                | Self::BridgeTaskStatus { .. }
                | Self::BridgeTaskFollowup { .. }
                | Self::BridgeProjectInventory { .. }
                | Self::BridgeOrdinaryChatReadback { .. }
                | Self::BridgeOrdinaryProjectCreate { .. }
                | Self::BridgeOrdinaryCreateStatus { .. }
                | Self::BridgeScheduleInventory { .. }
                | Self::BridgeScheduleSetEnabled { .. }
                | Self::BridgeUpdateRequest { .. }
                | Self::BridgeUpdateReceipt { .. }
                | Self::BridgeUiSnapshot { .. }
                | Self::BridgeUiViewRequest { .. }
                | Self::BridgeUiViewReceipt { .. }
                | Self::BridgeChatLifecycle { .. }
        )
    }
}

/// Argument parsing failures safe to show as CLI usage diagnostics.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ParseError {
    /// Arguments do not match a supported command form.
    #[error(
        "usage: eva run [<prompt>] [--workflow <id>] [--workspace <path>] [--stdin] [--json] [--detach]"
    )]
    Usage,
    /// Command or option name is not supported.
    #[error("unknown command or option")]
    UnknownOption,
    /// A required option value is absent or violates a configured bound.
    #[error("value is missing or exceeds the CLI bound")]
    InvalidValue,
}
