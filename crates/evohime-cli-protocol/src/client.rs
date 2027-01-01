use super::auth::{challenge_nonce, ready_generation};
use evohime_desktop_ipc::{generated, session, transport};
use prost::Message;
use tokio::io::{AsyncRead, AsyncWrite};

/// Authenticated client bound to one Core session and ordered event stream.
pub struct CoreClient<S> {
    pub(crate) stream: S,
    pub(crate) sequence: u64,
    pub(crate) client_id: String,
    pub(crate) core_instance_id: String,
    pub(crate) session_epoch: u64,
    pub(crate) signed_followup_supported: bool,
    pub(crate) selected_followup_supported: bool,
    pub(crate) selected_seed_supported: bool,
    pub(crate) selected_permission_modes_supported: bool,
    pub(crate) ordinary_chat_readback_supported: bool,
}

impl<S> CoreClient<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    /// Authenticates the CLI role over an already-connected async stream.
    ///
    /// `context` must be the supervisor-issued launch context. Events at or
    /// before `after_sequence` are not replayed by this client.
    pub async fn connect(
        stream: S,
        context: &session::LaunchContext,
        after_sequence: u64,
    ) -> Result<Self, String> {
        context
            .validate()
            .map_err(|_| "authentication_failed: invalid launch context".to_string())?;
        let client_id = format!("cli-{}", uuid::Uuid::new_v4());
        let mut client = Self {
            stream,
            sequence: after_sequence,
            client_id: client_id.clone(),
            core_instance_id: String::new(),
            session_epoch: 0,
            signed_followup_supported: false,
            selected_followup_supported: false,
            selected_seed_supported: false,
            selected_permission_modes_supported: false,
            ordinary_chat_readback_supported: false,
        };
        let challenge = client.read_event().await?;
        let nonce = challenge_nonce(&challenge)?;
        let proof = context.secret.proof("cli", &client_id, &nonce);
        client
            .write(generated::CommandEnvelope {
                protocol: Some(generated::ProtocolVersion { major: 1, minor: 0 }),
                request_id: uuid::Uuid::new_v4().to_string(),
                client_id: client_id.clone(),
                core_instance_id: String::new(),
                session_epoch: 0,
                command: Some(generated::command_envelope::Command::Handshake(
                    generated::Handshake {
                        protocol: Some(generated::ProtocolVersion { major: 1, minor: 0 }),
                        client_id: client_id.clone(),
                        session_id: client_id,
                        session_epoch: 0,
                        last_event_sequence: after_sequence,
                        capabilities: vec![
                            "headless-cli".into(),
                            "replay".into(),
                            "resync".into(),
                            "local-assistant-bridge-v1".into(),
                            "ordinary_chat_signed_followup".into(),
                            "ordinary_chat_signed_selected_followup_v1".into(),
                            "ordinary_chat_selected_seed".into(),
                            "ordinary_chat_permission_modes_v1".into(),
                            "ordinary_chat_readback_v1".into(),
                        ],
                        client_role: "cli".into(),
                        nonce,
                        proof,
                    },
                )),
            })
            .await?;
        let ready = client.read_event().await?;
        (client.core_instance_id, client.session_epoch) = ready_generation(&ready)?;
        client.signed_followup_supported = signed_followup_advertised(&ready);
        client.selected_followup_supported = selected_followup_advertised(&ready);
        client.selected_seed_supported = selected_seed_advertised(&ready);
        client.selected_permission_modes_supported = selected_permission_modes_advertised(&ready);
        client.ordinary_chat_readback_supported = ordinary_chat_readback_advertised(&ready);
        Ok(client)
    }

    /// Returns the last event sequence consumed by this session.
    pub fn sequence(&self) -> u64 {
        self.sequence
    }

    pub(crate) fn command_envelope(
        &self,
        command: generated::command_envelope::Command,
    ) -> generated::CommandEnvelope {
        generated::CommandEnvelope {
            protocol: Some(generated::ProtocolVersion { major: 1, minor: 0 }),
            request_id: uuid::Uuid::new_v4().to_string(),
            client_id: self.client_id.clone(),
            core_instance_id: self.core_instance_id.clone(),
            session_epoch: self.session_epoch,
            command: Some(command),
        }
    }

    pub(crate) async fn write(
        &mut self,
        command: generated::CommandEnvelope,
    ) -> Result<(), String> {
        transport::write_frame(&mut self.stream, &command.encode_to_vec())
            .await
            .map_err(|error| error.to_string())
    }
}

fn signed_followup_advertised(event: &generated::EventEnvelope) -> bool {
    matches!(
        &event.event,
        Some(generated::event_envelope::Event::Ready(info))
            if info.core_info.as_ref().is_some_and(|core| core.capabilities.iter().any(|capability| capability == "ordinary_chat_signed_followup"))
    )
}

fn selected_followup_advertised(event: &generated::EventEnvelope) -> bool {
    matches!(&event.event, Some(generated::event_envelope::Event::Ready(info))
        if info.core_info.as_ref().is_some_and(|core|
            core.capabilities.iter().any(|capability| capability == "ordinary_chat_signed_selected_followup_v1")))
}

fn selected_permission_modes_advertised(event: &generated::EventEnvelope) -> bool {
    matches!(
        &event.event,
        Some(generated::event_envelope::Event::Ready(info))
            if info.core_info.as_ref().is_some_and(|core| core.capabilities.iter().any(|capability| capability == "ordinary_chat_permission_modes_v1"))
    )
}

fn selected_seed_advertised(event: &generated::EventEnvelope) -> bool {
    matches!(
        &event.event,
        Some(generated::event_envelope::Event::Ready(info))
            if info.core_info.as_ref().is_some_and(|core| core.capabilities.iter().any(|capability| capability == "ordinary_chat_selected_seed"))
    )
}

fn ordinary_chat_readback_advertised(event: &generated::EventEnvelope) -> bool {
    matches!(
        &event.event,
        Some(generated::event_envelope::Event::Ready(info))
            if info.core_info.as_ref().is_some_and(|core| core.capabilities.iter().any(|capability| capability == "ordinary_chat_readback_v1"))
    )
}

#[cfg(test)]
mod capability_tests {
    use super::*;

    #[test]
    fn legacy_ready_and_wrong_capability_do_not_advertise_followup() {
        let mut event = generated::EventEnvelope {
            event: Some(generated::event_envelope::Event::Ready(generated::Ready {
                core_info: None,
                ..Default::default()
            })),
            ..Default::default()
        };
        assert!(!signed_followup_advertised(&event));
        let ready = generated::Ready {
            core_info: Some(generated::CoreInfo {
                capabilities: vec!["ordinary_chat_signed_followup_legacy".into()],
                ..Default::default()
            }),
            ..Default::default()
        };
        event.event = Some(generated::event_envelope::Event::Ready(ready));
        assert!(!signed_followup_advertised(&event));
        if let Some(generated::event_envelope::Event::Ready(ready)) = &mut event.event {
            ready
                .core_info
                .as_mut()
                .unwrap()
                .capabilities
                .push("ordinary_chat_signed_followup".into());
        }
        assert!(signed_followup_advertised(&event));
        assert!(!selected_seed_advertised(&event));
        if let Some(generated::event_envelope::Event::Ready(ready)) = &mut event.event {
            let capabilities = &mut ready.core_info.as_mut().unwrap().capabilities;
            capabilities.push("ordinary_chat_selected_seed_impostor".into());
        }
        assert!(!selected_seed_advertised(&event));
        if let Some(generated::event_envelope::Event::Ready(ready)) = &mut event.event {
            let capabilities = &mut ready.core_info.as_mut().unwrap().capabilities;
            capabilities.push("ordinary_chat_selected_seed".into());
        }
        assert!(selected_seed_advertised(&event));
        assert!(!selected_permission_modes_advertised(&event));
        if let Some(generated::event_envelope::Event::Ready(ready)) = &mut event.event {
            ready
                .core_info
                .as_mut()
                .unwrap()
                .capabilities
                .push("ordinary_chat_permission_modes_v1_impostor".into());
        }
        assert!(!selected_permission_modes_advertised(&event));
        if let Some(generated::event_envelope::Event::Ready(ready)) = &mut event.event {
            ready
                .core_info
                .as_mut()
                .unwrap()
                .capabilities
                .push("ordinary_chat_permission_modes_v1".into());
        }
        assert!(selected_permission_modes_advertised(&event));
        assert!(!ordinary_chat_readback_advertised(&event));
        if let Some(generated::event_envelope::Event::Ready(ready)) = &mut event.event {
            ready
                .core_info
                .as_mut()
                .unwrap()
                .capabilities
                .push("ordinary_chat_readback_v1_legacy".into());
        }
        assert!(!ordinary_chat_readback_advertised(&event));
        if let Some(generated::event_envelope::Event::Ready(ready)) = &mut event.event {
            ready
                .core_info
                .as_mut()
                .unwrap()
                .capabilities
                .push("ordinary_chat_readback_v1".into());
        }
        assert!(ordinary_chat_readback_advertised(&event));
    }
}
