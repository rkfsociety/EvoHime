//! Windows named-pipe server for `desktop-ipc-v1`.
//!
//! Core owns the endpoint: it creates the pipe with an owner-only DACL,
//! issues a single-use nonce to every connecting client and refuses to serve
//! commands until the client answers with a valid proof from the supervisor's
//! launch context. The supervisor manages Core's lifecycle but never
//! substitutes the endpoint, and the client's identity is taken from the
//! operating system rather than from what the client claims.

use std::os::windows::io::AsRawHandle;
use std::sync::Arc;

use evohime_desktop_ipc::session::{
    HandshakeRejection, HandshakeRequest, HandshakeVerifier, LaunchContext, PeerIdentity,
    DEFAULT_NONCE_TTL_MS,
};
use evohime_desktop_ipc::windows_security::{
    current_user_sid, named_pipe_client_process_identity, peer_identity, trusted_process_parent,
    PipeSecurity, ProcessIdentity,
};
use evohime_desktop_ipc::{generated, transport};
use prost::Message;
use tokio::io::split;
use tokio::net::windows::named_pipe::ServerOptions;

use crate::{IpcBridge, StructuredLogger};

/// How long a client has to answer the nonce before the connection is closed.
const HANDSHAKE_TIMEOUT_MS: u64 = 10_000;
const OUTBOUND_FRAME_CAPACITY: usize = 128;

/// Validated launch settings for Core's Windows named-pipe server.
///
/// Construct this value from the supervisor-provided [`LaunchContext`].
/// Unauthenticated contexts are accepted only for an explicit developer-mode
/// launch; packaged launches require authentication.
pub struct PipeServerConfig {
    context: LaunchContext,
    /// When false, a client that skips authentication is still served and the
    /// connection is logged as unauthenticated. Core constructs this mode only
    /// for an explicitly enabled developer launch; packaged supervisor launches
    /// always enable enforcement.
    enforce_authentication: bool,
}

impl PipeServerConfig {
    /// Validate the launch policy before any pipe or runtime state is created.
    pub fn from_environment(context: LaunchContext) -> Result<Self, std::io::Error> {
        Self::new(context, std::env::var_os("EVOHIME_DEV_MODE").as_deref())
    }

    fn new(
        context: LaunchContext,
        dev_mode: Option<&std::ffi::OsStr>,
    ) -> Result<Self, std::io::Error> {
        context
            .validate()
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        let enforce_authentication = context.is_authenticated();
        if !enforce_authentication && dev_mode != Some(std::ffi::OsStr::new("1")) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "authenticated launch context is required unless EVOHIME_DEV_MODE=1",
            ));
        }
        Ok(Self {
            context,
            enforce_authentication,
        })
    }

    /// Returns the validated supervisor launch context used by the server.
    pub fn context(&self) -> &LaunchContext {
        &self.context
    }
}

struct AuthenticationPolicy {
    enforce: bool,
    owner_shell: Option<ProcessIdentity>,
}

// The normal installed Shell launches its sibling supervisor, which launches
// Core. The OS process tree, creation times and exact images are independent
// of the generation HMAC and caller-claimed role. No owner authority in dev,
// standalone, or a Shell restarted outside the original supervisor ancestry.
fn owner_shell_peer_verified(
    role: &str,
    policy: &AuthenticationPolicy,
    handle: std::os::windows::io::RawHandle,
) -> bool {
    role == "shell"
        && policy.owner_shell.as_ref().is_some_and(|pinned| {
            named_pipe_client_process_identity(handle)
                .ok()
                .is_some_and(|peer| pinned.matches_generation(&peer))
        })
}

fn pin_owner_shell(context: &LaunchContext) -> Option<ProcessIdentity> {
    if !context.is_authenticated() || std::env::var_os("EVOHIME_DEV_MODE").is_some() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let installed = exe.parent()?;
    let supervisor = trusted_process_parent(
        std::process::id(),
        &installed.join("evohime-supervisor.exe"),
    )
    .ok()?;
    if supervisor.pid != context.supervisor_pid {
        return None;
    }
    trusted_process_parent(supervisor.pid, &installed.join("EvoHime.exe")).ok()
}

/// Writer that hands frames to the single task owning the pipe's write half.
/// Ordering is preserved, so a frame written in several calls stays contiguous.
/// When the bounded queue is full, the writer waits for capacity instead of
/// turning normal replay backpressure into a broken IPC connection.
struct ChannelWriter(tokio_util::sync::PollSender<Vec<u8>>);

impl ChannelWriter {
    fn new(sender: tokio::sync::mpsc::Sender<Vec<u8>>) -> Self {
        Self(tokio_util::sync::PollSender::new(sender))
    }
}

impl tokio::io::AsyncWrite for ChannelWriter {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        context: &mut std::task::Context<'_>,
        buffer: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        match self.0.poll_reserve(context) {
            std::task::Poll::Ready(Ok(())) => {
                if self.0.send_item(buffer.to_vec()).is_ok() {
                    std::task::Poll::Ready(Ok(buffer.len()))
                } else {
                    std::task::Poll::Ready(Err(std::io::Error::from(
                        std::io::ErrorKind::BrokenPipe,
                    )))
                }
            }
            std::task::Poll::Ready(Err(_)) => {
                std::task::Poll::Ready(Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe)))
            }
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _context: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_millis() as u64)
        .unwrap_or_default()
}

/// Runs Core's authenticated Windows named-pipe server until a fatal I/O or
/// setup error occurs.
///
/// The server creates an owner-only pipe, authenticates clients according to
/// `config`, and forwards accepted requests through `bridge`. Connection and
/// protocol events are written through `logger`.
///
/// # Errors
///
/// Returns an error when pipe security, connection I/O, authentication setup,
/// or server initialization fails.
pub async fn run_windows_pipe(
    config: PipeServerConfig,
    bridge: Arc<IpcBridge>,
    logger: Arc<StructuredLogger>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // Shared so the event pump can outlive one command loop iteration.
    let context = config.context;
    let pipe_name = context.pipe_name.clone();
    let enforce = config.enforce_authentication;
    let policy = AuthenticationPolicy {
        enforce,
        owner_shell: pin_owner_shell(&context),
    };
    let user_sid = current_user_sid()?;

    let _ = logger.write(
        "info",
        "ipc.listening",
        serde_json::json!({
            "authenticated": enforce,
            "acl": "owner-only",
        }),
    );

    loop {
        let mut security = PipeSecurity::owner_only(&user_sid)?;
        let server = unsafe {
            ServerOptions::new().create_with_security_attributes_raw(&pipe_name, security.as_raw())
        }?;
        server.connect().await?;

        // Kept before the split: the identity of the client is read from this
        // handle after the first frame arrives, because Windows only allows
        // impersonating a pipe client once the server has read from it.
        let handle = server.as_raw_handle();

        let (mut reader, mut writer) = split(server);
        let mut verifier = HandshakeVerifier::new(context.clone(), DEFAULT_NONCE_TTL_MS)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        let authenticated_client = match authenticate(
            &mut verifier,
            &bridge,
            &logger,
            handle,
            &policy,
            &mut reader,
            &mut writer,
        )
        .await
        {
            Ok(Some(client)) => client,
            Ok(None) => continue,
            Err(error) => {
                let _ = logger.write(
                    "warn",
                    "ipc.handshake_failed",
                    serde_json::json!({"error": error.to_string()}),
                );
                continue;
            }
        };

        // Each authenticated client gets its own task. The accept loop must
        // keep a second pipe instance listening while the shell holds its
        // long-lived connection, otherwise the CLI and listener can never
        // connect to a running desktop session.
        let connection_bridge = Arc::clone(&bridge);
        let connection_logger = Arc::clone(&logger);
        tokio::spawn(serve_connection(
            connection_bridge,
            connection_logger,
            authenticated_client,
            reader,
            writer,
        ));
    }
}

/// Serves one authenticated client until its command loop ends.
async fn serve_connection<R, W>(
    bridge: Arc<IpcBridge>,
    logger: Arc<StructuredLogger>,
    authenticated_client: crate::ipc_bridge::AuthenticatedIpcClient,
    mut reader: R,
    mut writer: W,
) where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let _owner_generation_guard = if authenticated_client.client_role == "shell"
        && authenticated_client.owner_shell_verified
    {
        bridge.owner_shell_socket_opened(&authenticated_client.connection_generation);
        Some(OwnerShellGenerationGuard {
            bridge: Arc::clone(&bridge),
            generation: authenticated_client.connection_generation.clone(),
        })
    } else {
        None
    };
    // Task progress is pushed rather than polled: without this the shell
    // only ever saw events when it happened to ask for a replay. Frames go
    // through one channel so the command loop and the event pump never
    // interleave a half-written frame, and reading a command is never
    // cancelled mid-frame by an event arriving.
    //
    // The conversation filter belongs to this connection only, so a second
    // client subscribing to another chat cannot silence or redirect the
    // shell's Hive stream.
    let conversation_subscription: crate::ipc_bridge::ConversationSubscription =
        Arc::new(tokio::sync::RwLock::new(None));
    let (frames, mut outbound) = tokio::sync::mpsc::channel::<Vec<u8>>(OUTBOUND_FRAME_CAPACITY);
    let writer_task = tokio::spawn(async move {
        while let Some(bytes) = outbound.recv().await {
            if tokio::io::AsyncWriteExt::write_all(&mut writer, &bytes)
                .await
                .is_err()
            {
                break;
            }
        }
    });

    let track_activity = authenticated_client.client_role == "shell"
        && authenticated_client
            .client_capabilities
            .iter()
            .any(|cap| cap == "task_activity");
    let pump = bridge.journalled().map(|mut journalled| {
        let bridge = Arc::clone(&bridge);
        let subscription = Arc::clone(&conversation_subscription);
        let mut sink = ChannelWriter::new(frames.clone());
        tokio::spawn(async move {
            let mut pushed = bridge.latest_sequence().await;
            let mut activity_tick = tokio::time::interval(std::time::Duration::from_secs(2));
            activity_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    changed = journalled.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        match bridge
                            .push_journal_tail(&mut sink, pushed, Some(&subscription))
                            .await
                        {
                            Ok(sequence) => pushed = sequence,
                            Err(_) => break,
                        }
                    }
                    _ = activity_tick.tick(), if track_activity => {
                        if bridge.publish_task_activity(&mut sink).await.is_err() {
                            break;
                        }
                    }
                }
            }
        })
    });

    let mut sink = ChannelWriter::new(frames);
    loop {
        if let Err(error) = bridge
            .process_once_as(
                Some(&authenticated_client),
                Some(&conversation_subscription),
                &mut reader,
                &mut sink,
            )
            .await
        {
            if matches!(
                error,
                crate::IpcBridgeError::Frame(evohime_desktop_ipc::FrameError::Closed)
            ) {
                let _ = logger.write(
                    "info",
                    "ipc.connection_closed",
                    serde_json::json!({"reason": "client_closed"}),
                );
            } else {
                let _ = logger.write(
                    "warn",
                    "ipc.connection_closed",
                    serde_json::json!({"error": error.to_string()}),
                );
            }
            break;
        }
    }
    if let Some(pump) = pump {
        pump.abort();
    }
    writer_task.abort();
}

struct OwnerShellGenerationGuard {
    bridge: Arc<IpcBridge>,
    generation: String,
}

impl Drop for OwnerShellGenerationGuard {
    fn drop(&mut self) {
        self.bridge.owner_shell_socket_closed(&self.generation);
    }
}

/// Runs the challenge/response exchange for one connection.
///
/// Returns the verified client identity when the connection may proceed to the
/// command loop, and `Ok(None)` when it was refused and the listener should
/// wait for the next client.
async fn authenticate<R, W>(
    verifier: &mut HandshakeVerifier,
    bridge: &IpcBridge,
    logger: &Arc<StructuredLogger>,
    handle: std::os::windows::io::RawHandle,
    policy: &AuthenticationPolicy,
    reader: &mut R,
    writer: &mut W,
) -> Result<
    Option<crate::ipc_bridge::AuthenticatedIpcClient>,
    Box<dyn std::error::Error + Send + Sync>,
>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let nonce = verifier
        .issue_nonce(now_ms())
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let challenge = bridge.control_event(
        "ipc.challenge",
        Some(generated::event_envelope::Event::AuthChallenge(
            generated::AuthChallenge {
                nonce: nonce.value.clone(),
                expires_at_ms: nonce.expires_at_ms,
            },
        )),
        Vec::new(),
    );
    transport::write_frame(writer, &challenge.encode_to_vec()).await?;

    let payload = match tokio::time::timeout(
        std::time::Duration::from_millis(HANDSHAKE_TIMEOUT_MS),
        transport::read_frame(reader),
    )
    .await
    {
        Ok(frame) => frame?,
        Err(_) => {
            let _ = logger.write("warn", "ipc.handshake_timeout", serde_json::json!({}));
            return Ok(None);
        }
    };
    // The client has now written to the pipe, which is what Windows requires
    // before its identity can be impersonated and read.
    let peer = match peer_identity(handle) {
        Ok(peer) => peer,
        Err(error) => {
            let _ = logger.write(
                "warn",
                "ipc.peer_identity_failed",
                serde_json::json!({"error": error.to_string()}),
            );
            PeerIdentity::default()
        }
    };

    let command = generated::CommandEnvelope::decode(payload.as_slice())?;
    let Some(generated::command_envelope::Command::Handshake(handshake)) = command.command else {
        // The first frame must be a handshake; anything else is a protocol
        // error and never mutates state.
        let _ = logger.write("warn", "ipc.handshake_expected", serde_json::json!({}));
        reject(bridge, writer, "protocol-error").await?;
        return Ok(None);
    };

    let request = HandshakeRequest {
        protocol_major: handshake
            .protocol
            .as_ref()
            .map(|version| version.major)
            .unwrap_or_default(),
        client_id: handshake.client_id.clone(),
        client_role: handshake.client_role.clone(),
        nonce: handshake.nonce.clone(),
        proof: handshake.proof.clone(),
        capabilities: handshake.capabilities.clone(),
        peer,
    };

    let authenticated_client = match verifier.verify(&request, now_ms()) {
        Ok(verified) => {
            let _ = logger.write(
                "info",
                "ipc.client_authenticated",
                serde_json::json!({"role": verified.client_role}),
            );
            let owner_shell_verified =
                owner_shell_peer_verified(&verified.client_role, policy, handle);
            Some(crate::ipc_bridge::AuthenticatedIpcClient {
                connection_generation: uuid::Uuid::new_v4().to_string(),
                owner_shell_verified,
                client_id: verified.client_id,
                client_role: verified.client_role,
                client_capabilities: verified.capabilities,
            })
        }
        Err(rejection) => {
            let unauthenticated_legacy = !policy.enforce
                && matches!(
                    rejection,
                    HandshakeRejection::ProofMismatch
                        | HandshakeRejection::NonceMismatch
                        | HandshakeRejection::UnknownRole
                );
            if !unauthenticated_legacy {
                let _ = logger.write(
                    "warn",
                    "ipc.handshake_rejected",
                    serde_json::json!({"reason": rejection.to_string()}),
                );
                reject(bridge, writer, "auth-rejected").await?;
                return Ok(None);
            }
            let _ = logger.write(
                "warn",
                "ipc.client_unauthenticated",
                serde_json::json!({"reason": rejection.to_string()}),
            );
            None
        }
    };

    transport::write_frame(writer, &bridge.ready_event().encode_to_vec()).await?;
    Ok(authenticated_client)
}

async fn reject<W: tokio::io::AsyncWrite + Unpin>(
    bridge: &IpcBridge,
    writer: &mut W,
    reason: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // The reason is a bounded category, never the expected nonce or secret.
    let event = bridge.control_event(
        "ipc.rejected",
        None,
        serde_json::to_vec(&serde_json::json!({"reason": reason}))?,
    );
    transport::write_frame(writer, &event.encode_to_vec()).await?;
    Ok(())
}

#[cfg(test)]
#[path = "pipe_server_owner_fixture.rs"]
mod owner_fixture;

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn production_pipe_config_rejects_unauthenticated_context() {
        let context = LaunchContext::generate(String::new(), String::new(), 0).unwrap();
        for value in [None, Some(""), Some("0"), Some("true"), Some("1 ")] {
            assert!(PipeServerConfig::new(context.clone(), value.map(OsStr::new)).is_err());
        }
        let config = PipeServerConfig::new(context, Some(OsStr::new("1"))).unwrap();
        assert!(!config.enforce_authentication);
    }

    #[test]
    fn developer_flag_never_downgrades_authenticated_context() {
        let context = LaunchContext::generate("S-1-5-21-test".into(), "session".into(), 0).unwrap();
        for value in [None, Some(OsStr::new("1"))] {
            let config = PipeServerConfig::new(context.clone(), value).unwrap();
            assert!(config.enforce_authentication);
        }
    }

    #[test]
    fn developer_flag_does_not_bypass_context_validation() {
        let mut context = LaunchContext::generate(String::new(), String::new(), 0).unwrap();
        context.pipe_name = "invalid".into();
        assert!(PipeServerConfig::new(context, Some(OsStr::new("1"))).is_err());
    }

    #[tokio::test]
    async fn real_pipe_peer_must_match_pinned_process_even_with_valid_shell_hmac() {
        use evohime_desktop_ipc::windows_security::process_identity;
        use tokio::net::windows::named_pipe::ClientOptions;
        let sid = current_user_sid().unwrap();
        let logon = evohime_desktop_ipc::windows_security::current_logon_session().unwrap();
        let context = LaunchContext::generate(sid, logon, 0).unwrap();
        let mut verifier = HandshakeVerifier::new(context.clone(), DEFAULT_NONCE_TTL_MS).unwrap();
        let nonce = verifier.issue_nonce(1).unwrap();
        let client_id = "ordinary-cli-claiming-shell";
        let server = ServerOptions::new().create(&context.pipe_name).unwrap();
        let mut cli = ClientOptions::new().open(&context.pipe_name).unwrap();
        server.connect().await.unwrap();
        tokio::io::AsyncWriteExt::write_all(&mut cli, b"x")
            .await
            .unwrap();
        let mut server = server;
        let mut byte = [0];
        tokio::io::AsyncReadExt::read_exact(&mut server, &mut byte)
            .await
            .unwrap();
        let verified = verifier
            .verify(
                &HandshakeRequest {
                    protocol_major: 1,
                    client_id: client_id.into(),
                    client_role: "shell".into(),
                    nonce: nonce.value.clone(),
                    proof: context.secret.proof("shell", client_id, &nonce.value),
                    capabilities: vec![],
                    peer: peer_identity(server.as_raw_handle()).unwrap(),
                },
                2,
            )
            .unwrap();
        let actual = process_identity(std::process::id()).unwrap();
        let pin = AuthenticationPolicy {
            enforce: true,
            owner_shell: Some(actual.clone()),
        };
        assert!(owner_shell_peer_verified(
            &verified.client_role,
            &pin,
            server.as_raw_handle()
        ));
        assert!(!owner_shell_peer_verified(
            "cli",
            &pin,
            server.as_raw_handle()
        ));
        let mut old = actual;
        old.creation_filetime = old.creation_filetime.saturating_sub(1);
        let replaced = AuthenticationPolicy {
            enforce: true,
            owner_shell: Some(old),
        };
        assert!(!owner_shell_peer_verified(
            &verified.client_role,
            &replaced,
            server.as_raw_handle()
        ));
        let unpinned = AuthenticationPolicy {
            enforce: true,
            owner_shell: None,
        };
        assert!(!owner_shell_peer_verified(
            &verified.client_role,
            &unpinned,
            server.as_raw_handle()
        ));
        // This test executable is not the installed Shell→supervisor→Core chain.
        assert!(pin_owner_shell(&context).is_none());
    }

    #[tokio::test]
    async fn channel_writer_waits_for_capacity_instead_of_closing() {
        let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
        let mut writer = ChannelWriter::new(sender);
        let write_task = tokio::spawn(async move {
            tokio::io::AsyncWriteExt::write_all(&mut writer, b"first")
                .await
                .unwrap();
            tokio::io::AsyncWriteExt::write_all(&mut writer, b"second")
                .await
                .unwrap();
        });

        assert_eq!(receiver.recv().await.as_deref(), Some(&b"first"[..]));
        assert_eq!(receiver.recv().await.as_deref(), Some(&b"second"[..]));
        write_task.await.unwrap();
    }
}
