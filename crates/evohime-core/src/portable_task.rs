//! Common durable foreground task admission and terminal result handling.
//! Workflow validates transitions; Core owns the existing event journal.

use crate::module_registry::ModuleRegistry;
use crate::EventJournal;
use evohime_workflow::durable_background_execution::RunState;
use serde_json::json;

/// Result of admitting an explicitly submitted task.
pub enum Admission {
    /// A new or explicitly retried task can execute.
    Ready,
    /// The same turn already has a durable answer; do not bill or publish again.
    Completed(String),
}

/// Scoped task reference. Does not contain prompts, tokens or tool outputs.
pub struct PortableTask<'a> {
    /// Conversation identifier.
    pub chat: &'a str,
    /// Workspace owning the conversation.
    pub workspace: &'a str,
    /// Stable client turn identifier.
    pub turn: &'a str,
}

impl PortableTask<'_> {
    async fn state(&self, journal: &EventJournal) -> Result<RunState, String> {
        let value = journal
            .portable_turn_payload(self.chat, self.workspace, self.turn, "portable_task_state")
            .await
            .map_err(|_| "Не удалось прочитать состояние задачи")?;
        match value {
            Some(value) => serde_json::from_value(value["state"].clone())
                .map_err(|_| "Некорректное состояние задачи".into()),
            None => Ok(RunState::Accepted),
        }
    }

    async fn transition(
        &self,
        journal: &EventJournal,
        registry: &ModuleRegistry,
        states: &[RunState],
    ) -> Result<(), String> {
        let value = registry
            .invoke(
                uuid::Uuid::new_v4().to_string(),
                "workflow.run_transition_validate",
                json!({"states": states}),
                None,
                |permissions| {
                    if permissions.len() == 1 && permissions[0] == "workflow.execute" {
                        Ok(())
                    } else {
                        Err("Unsupported workflow permission".into())
                    }
                },
            )
            .await
            .map_err(|_| "Модуль задач отклонил переход")?;
        let state: RunState = serde_json::from_value(value["state"].clone())
            .map_err(|_| "Некорректное состояние задачи")?;
        if states.last() != Some(&state) {
            return Err("Некорректный переход задачи".into());
        }
        journal
            .record_portable_turn_state(
                self.chat,
                self.workspace,
                self.turn,
                &json!({"state": state, "transitions": states}),
            )
            .await
            .map_err(|_| "Не удалось сохранить состояние задачи".into())
    }

    /// Accepts the prompt exactly once and admits only explicit user retries.
    ///
    /// The host serializes execution of a turn. An interrupted attempt is
    /// blocked before a new attempt starts; no persisted action is replayed.
    pub async fn begin(
        &self,
        journal: &EventJournal,
        registry: &ModuleRegistry,
        prompt: &str,
    ) -> Result<Admission, String> {
        self.begin_bound(journal, registry, prompt, None).await
    }

    /// Accepts an explicitly selected image and binds it to this user turn.
    ///
    /// # Errors
    /// Rejects conflicting turn identity or failed lifecycle admission.
    pub async fn begin_with_image(
        &self,
        journal: &EventJournal,
        registry: &ModuleRegistry,
        prompt: &str,
        image: &crate::user_chat_image::UserChatImage,
    ) -> Result<Admission, String> {
        self.begin_bound(journal, registry, prompt, Some(image.binding()))
            .await
    }

    async fn begin_bound(
        &self,
        journal: &EventJournal,
        registry: &ModuleRegistry,
        prompt: &str,
        image: Option<&crate::user_chat_image::UserImageBinding>,
    ) -> Result<Admission, String> {
        use RunState::*;
        journal
            .accept_hive_agent_turn_bound(self.chat, self.workspace, self.turn, prompt, image)
            .await
            .map_err(|_| "Не удалось сохранить сообщение")?;
        if let Some(answer) = journal
            .portable_turn_payload(
                self.chat,
                self.workspace,
                self.turn,
                "assistant_message_finalized",
            )
            .await
            .map_err(|_| "Не удалось прочитать ответ")?
        {
            let text = answer["content"]
                .as_str()
                .filter(|text| !text.trim().is_empty())
                .ok_or("Некорректный сохранённый ответ")?;
            return Ok(Admission::Completed(text.to_owned()));
        }
        let state = self.state(journal).await?;
        let path: &[RunState] = match state {
            Accepted => &[Accepted, Queued, Dispatching, Running],
            Blocked => &[Blocked, Queued, Dispatching, Running],
            Running => &[Running, Blocked, Queued, Dispatching, Running],
            _ => return Err("Задача не может быть повторно запущена".into()),
        };
        self.transition(journal, registry, path).await?;
        Ok(Admission::Ready)
    }

    /// Marks a failed attempt as blocked until the user explicitly retries.
    pub async fn block(
        &self,
        journal: &EventJournal,
        registry: &ModuleRegistry,
    ) -> Result<(), String> {
        if self.state(journal).await? == RunState::Running {
            self.transition(journal, registry, &[RunState::Running, RunState::Blocked])
                .await?;
        }
        Ok(())
    }

    /// Cancels an admitted or blocked task; it cannot be replayed automatically.
    pub async fn cancel(
        &self,
        journal: &EventJournal,
        registry: &ModuleRegistry,
    ) -> Result<(), String> {
        use RunState::*;
        match self.state(journal).await? {
            Accepted => {
                self.transition(journal, registry, &[Accepted, Cancelled])
                    .await
            }
            Running => {
                self.transition(journal, registry, &[Running, Cancelling, Cancelled])
                    .await
            }
            Blocked => {
                self.transition(journal, registry, &[Blocked, Cancelled])
                    .await
            }
            Cancelled => Ok(()),
            _ => Err("Задача уже завершена".into()),
        }
    }

    /// Commits the final answer before the completed lifecycle marker.
    ///
    /// If marking the state fails after the answer was saved, a subsequent
    /// admission still returns that answer instead of invoking the model.
    pub async fn complete(
        &self,
        journal: &EventJournal,
        registry: &ModuleRegistry,
        text: &str,
    ) -> Result<(), String> {
        if text.trim().is_empty() || self.state(journal).await? != RunState::Running {
            return Err("Некорректное завершение задачи".into());
        }
        journal
            .append_hive_agent_result(self.chat, self.workspace, self.turn, text)
            .await
            .map_err(|_| "Не удалось сохранить ответ")?;
        self.transition(journal, registry, &[RunState::Running, RunState::Completed])
            .await
    }

    /// Saves a useful partial or prepared answer while keeping the task blocked.
    pub async fn report_blocked(
        &self,
        journal: &EventJournal,
        registry: &ModuleRegistry,
        text: &str,
    ) -> Result<(), String> {
        if text.trim().is_empty() || self.state(journal).await? != RunState::Running {
            return Err("Некорректное завершение задачи".into());
        }
        self.block(journal, registry).await?;
        journal
            .append_hive_agent_partial(self.chat, self.workspace, self.turn, text)
            .await
            .map_err(|_| "Не удалось сохранить ответ")?;
        Ok(())
    }

    /// Records a deterministic final response only after the platform has
    /// independently verified the publication and any required CI. It never
    /// admits another model run or repeats a remote mutation.
    pub async fn confirm_verified_publication(
        &self,
        journal: &EventJournal,
        registry: &ModuleRegistry,
        text: &str,
    ) -> Result<(), String> {
        if text.trim().is_empty() {
            return Err("Некорректное завершение задачи".into());
        }
        let state = self.state(journal).await?;
        if state == RunState::Completed {
            return Ok(());
        }
        if state != RunState::Blocked {
            return Err("Задача не ожидает публикации".into());
        }
        if journal
            .portable_turn_payload(self.chat, self.workspace, self.turn, "task_completed")
            .await
            .map_err(|_| "Не удалось прочитать ответ")?
            .is_none()
        {
            journal
                .append_hive_agent_result(self.chat, self.workspace, self.turn, text)
                .await
                .map_err(|_| "Не удалось сохранить ответ")?;
        }
        self.confirm_publication(journal, registry).await
    }

    /// Confirms a previously prepared task after the host verifies publication.
    pub async fn confirm_publication(
        &self,
        journal: &EventJournal,
        registry: &ModuleRegistry,
    ) -> Result<(), String> {
        use RunState::*;
        match self.state(journal).await? {
            Completed => Ok(()),
            Blocked => {
                self.transition(
                    journal,
                    registry,
                    &[Blocked, Queued, Dispatching, Running, Completed],
                )
                .await
            }
            _ => Err("Задача не ожидает публикации".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn prepared_answer_stays_blocked_until_publication_is_confirmed() {
        let root = tempfile::tempdir().expect("root");
        let journal = EventJournal::open(root.path().join("evohime.db")).expect("journal");
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let task = PortableTask {
            chat: "portable-chat",
            workspace: "workspace-a",
            turn: "turn-publish",
        };
        task.begin(&journal, &registry, "prepare")
            .await
            .expect("begin");
        task.report_blocked(&journal, &registry, "Prepared")
            .await
            .expect("report");
        assert_eq!(
            task.state(&journal).await.expect("state"),
            RunState::Blocked
        );
        assert!(journal
            .portable_turn_payload(task.chat, task.workspace, task.turn, "task_completed")
            .await
            .expect("lookup")
            .is_none());
        task.confirm_publication(&journal, &registry)
            .await
            .expect("confirm");
        assert_eq!(
            task.state(&journal).await.expect("state"),
            RunState::Completed
        );
        task.confirm_publication(&journal, &registry)
            .await
            .expect("idempotent");
    }

    #[tokio::test]
    async fn verified_publication_is_durable_and_idempotent() {
        let root = tempfile::tempdir().expect("root");
        let journal = EventJournal::open(root.path().join("evohime.db")).expect("journal");
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let task = PortableTask {
            chat: "portable-chat",
            workspace: "workspace-a",
            turn: "turn-verified",
        };
        task.begin(&journal, &registry, "publish and verify")
            .await
            .expect("begin");
        task.report_blocked(&journal, &registry, "prepared")
            .await
            .expect("prepared");
        task.confirm_verified_publication(&journal, &registry, "verified sha")
            .await
            .expect("verified");
        task.confirm_verified_publication(&journal, &registry, "duplicate")
            .await
            .expect("idempotent");
        let reopened = EventJournal::open(root.path().join("evohime.db")).expect("reopen");
        assert_eq!(
            task.state(&reopened).await.expect("state"),
            RunState::Completed
        );
        match task
            .begin(&reopened, &registry, "publish and verify")
            .await
            .expect("recover")
        {
            Admission::Completed(text) => assert_eq!(text, "verified sha"),
            Admission::Ready => panic!("publication replayed"),
        }
    }

    #[tokio::test]
    async fn image_turn_retry_binds_exact_bytes_and_history_cursor_after_restart() {
        use sha2::{Digest, Sha256};
        let root = tempfile::tempdir().expect("root");
        let path = root.path().join("evohime.db");
        let journal = EventJournal::open(&path).expect("journal");
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let task = PortableTask {
            chat: "portable-chat",
            workspace: "workspace-a",
            turn: "turn-image",
        };
        let prior = PortableTask {
            turn: "turn-prior",
            ..task
        };
        prior
            .begin(&journal, &registry, "before")
            .await
            .expect("prior");
        prior
            .complete(&journal, &registry, "before-answer")
            .await
            .expect("prior answer");
        let data = vec![
            0xff, 0xd8, 0xff, 0xc0, 0, 11, 8, 0, 10, 0, 10, 1, 1, 0x11, 0, 0xff, 0xda, 0, 8, 1, 1,
            0, 0, 63, 0, 1, 0xff, 0xd9,
        ];
        let image = crate::user_chat_image::UserChatImage::prepare(
            &data,
            "image/jpeg",
            &hex::encode(Sha256::digest(&data)),
        )
        .expect("image");
        task.begin_with_image(&journal, &registry, "photo", &image)
            .await
            .expect("begin");
        task.block(&journal, &registry).await.expect("block");
        drop(journal);
        let reopened = EventJournal::open(&path).expect("reopen");
        assert!(task.begin(&reopened, &registry, "photo").await.is_err());
        let mut changed = data;
        changed[25] = 2;
        let other = crate::user_chat_image::UserChatImage::prepare(
            &changed,
            "image/jpeg",
            &hex::encode(Sha256::digest(&changed)),
        )
        .expect("other");
        assert!(task
            .begin_with_image(&reopened, &registry, "photo", &other)
            .await
            .is_err());
        task.begin_with_image(&reopened, &registry, "photo", &image)
            .await
            .expect("same retry");
        let history = reopened
            .portable_turn_history_before(task.chat, task.workspace, task.turn)
            .await
            .expect("history");
        assert_eq!(history.last().expect("answer").content, "before-answer");
        assert!(history.iter().all(|message| message.images.is_empty()));
        let payload = reopened
            .portable_turn_payload(
                task.chat,
                task.workspace,
                task.turn,
                "user_message_accepted",
            )
            .await
            .expect("query")
            .expect("accepted");
        assert_eq!(payload["content"], "photo");
        assert!(payload["image_binding"]["sha256"].is_string());
        assert!(payload["image_binding"].get("data_base64").is_none());
        task.complete(&reopened, &registry, "answer")
            .await
            .expect("complete");
        assert!(matches!(
            task.begin_with_image(&reopened, &registry, "photo", &image)
                .await
                .expect("saved"),
            Admission::Completed(_)
        ));
    }

    #[tokio::test]
    async fn repeated_admission_returns_saved_answer_without_replaying() {
        let root = tempfile::tempdir().expect("root");
        let journal = EventJournal::open(root.path().join("evohime.db")).expect("journal");
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let task = PortableTask {
            chat: "portable-chat",
            workspace: "workspace-a",
            turn: "turn-a",
        };
        assert!(matches!(
            task.begin(&journal, &registry, "prompt")
                .await
                .expect("begin"),
            Admission::Ready
        ));
        task.block(&journal, &registry).await.expect("block");
        assert!(matches!(
            task.begin(&journal, &registry, "prompt")
                .await
                .expect("retry"),
            Admission::Ready
        ));
        task.complete(&journal, &registry, "answer")
            .await
            .expect("complete");
        let reopened = EventJournal::open(root.path().join("evohime.db")).expect("reopen");
        match task
            .begin(&reopened, &registry, "prompt")
            .await
            .expect("recover")
        {
            Admission::Completed(text) => assert_eq!(text, "answer"),
            Admission::Ready => panic!("completed task replayed"),
        }
        let conflict = task.begin(&reopened, &registry, "other prompt").await;
        assert!(conflict.is_err());
    }

    #[tokio::test]
    async fn cancellation_is_terminal_and_interruption_requires_new_admission() {
        let root = tempfile::tempdir().expect("root");
        let journal = EventJournal::open(root.path().join("evohime.db")).expect("journal");
        let registry = ModuleRegistry::linked_portable().expect("modules");
        let task = PortableTask {
            chat: "portable-chat",
            workspace: "workspace-a",
            turn: "turn-b",
        };
        task.begin(&journal, &registry, "prompt")
            .await
            .expect("begin");
        let reopened = EventJournal::open(root.path().join("evohime.db")).expect("reopen");
        assert!(matches!(
            task.begin(&reopened, &registry, "prompt")
                .await
                .expect("retry"),
            Admission::Ready
        ));
        task.cancel(&reopened, &registry).await.expect("cancel");
        let rejected = task.begin(&reopened, &registry, "prompt").await;
        assert!(rejected.is_err());
    }
}
