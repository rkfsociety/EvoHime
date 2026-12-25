use super::client::CoreClient;
use evohime_desktop_ipc::generated;
use tokio::io::{AsyncRead, AsyncWrite};

impl<S> CoreClient<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Starts a Core task using a validated request and returns its first event.
    pub async fn start(
        &mut self,
        task_id: String,
        prompt: String,
        workspace: String,
    ) -> Result<(), String> {
        self.write(
            self.command_envelope(generated::command_envelope::Command::StartTask(
                generated::StartTask {
                    task_id,
                    prompt,
                    workspace_path: workspace,
                    preferred_route_hint: String::new(),
                    execution_kind: "agent".into(),
                    conversation_id: String::new(),
                    client_message_id: String::new(),
                    goal_id: String::new(),
                    provider: String::new(),
                    profile_id: String::new(),
                    model: String::new(),
                    permission_mode: String::new(),
                    isolation_mode: String::new(),
                    reasoning_effort: String::new(),
                    workspace_selection: None,
                    hive_project_root: String::new(),
                    hive_project_id: String::new(),
                },
            )),
        )
        .await
    }

    /// Requests cancellation of the specified running task.
    pub async fn stop(&mut self, task_id: String) -> Result<(), String> {
        self.write(
            self.command_envelope(generated::command_envelope::Command::StopTask(
                generated::StopTask { task_id },
            )),
        )
        .await
    }

    /// Resolves a Core tool approval from an interactive headless client.
    pub async fn resolve_approval(
        &mut self,
        approval_id: String,
        granted: bool,
    ) -> Result<(), String> {
        self.write(
            self.command_envelope(generated::command_envelope::Command::ResolveApproval(
                generated::ResolveApproval {
                    approval_id,
                    granted,
                    idempotency_key: uuid::Uuid::new_v4().to_string(),
                    rejection_reason: if granted {
                        String::new()
                    } else {
                        "cli_user_denied".into()
                    },
                    cancel: false,
                },
            )),
        )
        .await
    }
}
