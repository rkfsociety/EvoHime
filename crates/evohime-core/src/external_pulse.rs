//! IPC proxy for querying the external `evohime-hive-daemon`.

use std::time::Duration;

use evohime_desktop_ipc::transport;
use tokio::io::{AsyncRead, AsyncWrite};

use evohime_hive_contract::control::{
    HiveObservationControlRequest, HiveObservationSnapshot, DEFAULT_HIVE_OBSERVATION_CONTROL_PIPE,
    HIVE_OBSERVATION_CONTROL_PIPE_ENV, HIVE_OBSERVATION_CONTROL_SOCKET_ENV,
};

const OBSERVATION_IPC_TIMEOUT: Duration = Duration::from_secs(2);

/// Proxy client that forwards read-only observation status queries over local IPC
/// to the standalone `evohime-hive-daemon` process.
#[derive(Debug, Clone, Default)]
pub struct ExternalHiveObservationProxy {
    endpoint_override: Option<String>,
}

impl ExternalHiveObservationProxy {
    /// Creates a proxy using the default platform IPC endpoint
    /// (or the environment override if configured).
    pub fn new() -> Self {
        Self {
            endpoint_override: None,
        }
    }

    /// Creates a proxy targeting a specific pipe name or Unix socket path.
    pub fn with_endpoint(endpoint: impl Into<String>) -> Self {
        Self {
            endpoint_override: Some(endpoint.into()),
        }
    }

    /// Queries the current status snapshot from the external Hive observation daemon.
    pub async fn snapshot(&self) -> Result<HiveObservationSnapshot, String> {
        self.send_request(HiveObservationControlRequest::GetObservationStatus)
            .await
    }

    /// Queries the full aggregated `HiveStateSnapshot` from the external Hive observation daemon.
    pub async fn hive_state_snapshot(
        &self,
    ) -> Result<evohime_hive_contract::state::HiveStateSnapshot, String> {
        self.send_json_request(HiveObservationControlRequest::GetHiveStateSnapshot)
            .await
    }

    /// Notifies the external Hive observation daemon that `HiveSettings` changed.
    pub async fn notify_settings_changed(&self) -> Result<(), String> {
        let _ = self
            .send_request(HiveObservationControlRequest::NotifySettingsChanged)
            .await?;
        Ok(())
    }

    /// Dispatches a vehicle in `evohime-hive-daemon` for a delegated child agent.
    pub async fn dispatch_agent_task(
        &self,
        role: &str,
        topic: &str,
    ) -> Result<evohime_hive_contract::honeycomb::HoneycombTripStatus, String> {
        self.send_json_request(HiveObservationControlRequest::DispatchAgentTask {
            role: role.to_owned(),
            topic: topic.to_owned(),
        })
        .await
    }

    /// Polls whether a vehicle dispatched for `trip_id` has reached the agent's cell.
    pub async fn poll_trip_arrival(
        &self,
        trip_id: &str,
    ) -> Result<evohime_hive_contract::honeycomb::HoneycombTripStatus, String> {
        self.send_json_request(HiveObservationControlRequest::PollTripArrival {
            trip_id: trip_id.to_owned(),
        })
        .await
    }

    /// Dispatches a return vehicle from the delegated agent back to the Queen Citadel.
    pub async fn complete_agent_task(
        &self,
        role: &str,
        topic: &str,
    ) -> Result<evohime_hive_contract::honeycomb::HoneycombTripStatus, String> {
        self.send_json_request(HiveObservationControlRequest::CompleteAgentTask {
            role: role.to_owned(),
            topic: topic.to_owned(),
        })
        .await
    }

    /// Notifies the observation daemon of a delegated agent's file access.
    /// The returned trip status describes presentation only.
    pub async fn agent_file_access(
        &self,
        role: &str,
        topic: &str,
        file_path: &str,
        access_kind: &str,
    ) -> Result<evohime_hive_contract::honeycomb::HoneycombTripStatus, String> {
        self.send_json_request(HiveObservationControlRequest::AgentFileAccess {
            role: role.to_owned(),
            topic: topic.to_owned(),
            file_path: file_path.to_owned(),
            access_kind: access_kind.to_owned(),
        })
        .await
    }

    /// Send only the scoped variant; an older daemon declines rather than
    /// routing a modern project's activity through the legacy primary city.
    pub async fn dispatch_project_agent_task(
        &self,
        project_id: &str,
        task_id: &str,
        role: &str,
        topic: &str,
    ) -> Result<evohime_hive_contract::honeycomb::HoneycombTripStatus, String> {
        if !evohime_hive_contract::control::scoped_visual_task_id_fits_projection(task_id) {
            return Err("scoped visual identity exceeds exact projection".into());
        }
        self.send_json_request(HiveObservationControlRequest::DispatchProjectAgentTask {
            project_id: project_id.to_owned(),
            task_id: task_id.to_owned(),
            role: role.to_owned(),
            topic: topic.to_owned(),
        })
        .await
    }

    /// Return the exact scoped task's vehicle.
    pub async fn complete_project_agent_task(
        &self,
        project_id: &str,
        task_id: &str,
        role: &str,
    ) -> Result<evohime_hive_contract::honeycomb::HoneycombTripStatus, String> {
        if !evohime_hive_contract::control::scoped_visual_task_id_fits_projection(task_id) {
            return Err("scoped visual identity exceeds exact projection".into());
        }
        self.send_json_request(HiveObservationControlRequest::CompleteProjectAgentTask {
            project_id: project_id.to_owned(),
            task_id: task_id.to_owned(),
            role: role.to_owned(),
        })
        .await
    }

    /// Present a file access by the exact scoped task.
    pub async fn project_agent_file_access(
        &self,
        project_id: &str,
        task_id: &str,
        role: &str,
        file_path: &str,
        access_kind: &str,
    ) -> Result<evohime_hive_contract::honeycomb::HoneycombTripStatus, String> {
        if !evohime_hive_contract::control::scoped_visual_task_id_fits_projection(task_id) {
            return Err("scoped visual identity exceeds exact projection".into());
        }
        let file_path = evohime_hive_contract::control::normalized_scoped_visual_file_path(
            file_path,
            access_kind,
        )
        .ok_or("invalid scoped visual file target")?;
        self.send_json_request(HiveObservationControlRequest::ProjectAgentFileAccess {
            project_id: project_id.to_owned(),
            task_id: task_id.to_owned(),
            role: role.to_owned(),
            file_path,
            access_kind: access_kind.to_owned(),
        })
        .await
    }

    async fn send_request(
        &self,
        request: HiveObservationControlRequest,
    ) -> Result<HiveObservationSnapshot, String> {
        self.send_json_request(request).await
    }

    async fn send_json_request<T: serde::de::DeserializeOwned>(
        &self,
        request: HiveObservationControlRequest,
    ) -> Result<T, String> {
        let payload = serde_json::to_vec(&request)
            .map_err(|error| format!("observation_serialization_failed: {error}"))?;
        let response_bytes = tokio::time::timeout(OBSERVATION_IPC_TIMEOUT, async {
            let mut stream = self.connect_stream().await?;
            exchange_frame(&mut stream, &payload).await
        })
        .await
        .map_err(|_| "observation_unavailable: IPC request timed out".to_owned())??;

        serde_json::from_slice::<T>(&response_bytes)
            .map_err(|error| format!("observation_unavailable: invalid daemon response: {error}"))
    }

    #[cfg(windows)]
    async fn connect_stream(
        &self,
    ) -> Result<tokio::net::windows::named_pipe::NamedPipeClient, String> {
        use tokio::net::windows::named_pipe::ClientOptions;

        let pipe_name = self
            .endpoint_override
            .clone()
            .or_else(|| {
                std::env::var(HIVE_OBSERVATION_CONTROL_PIPE_ENV)
                    .ok()
                    .filter(|value| !value.trim().is_empty())
            })
            .unwrap_or_else(|| DEFAULT_HIVE_OBSERVATION_CONTROL_PIPE.to_owned());

        for attempt in 0..4 {
            match ClientOptions::new().open(&pipe_name) {
                Ok(client) => return Ok(client),
                Err(error) if error.raw_os_error() == Some(231) && attempt < 3 => {
                    tokio::time::sleep(Duration::from_millis(15)).await;
                }
                Err(error) => {
                    return Err(format!("observation_unavailable: {error}"));
                }
            }
        }

        Err("observation_unavailable: pipe busy".to_owned())
    }

    #[cfg(unix)]
    async fn connect_stream(&self) -> Result<tokio::net::UnixStream, String> {
        use std::path::PathBuf;

        let socket_path = if let Some(endpoint) = &self.endpoint_override {
            PathBuf::from(endpoint)
        } else if let Some(env_path) =
            std::env::var_os(HIVE_OBSERVATION_CONTROL_SOCKET_ENV).filter(|value| !value.is_empty())
        {
            PathBuf::from(env_path)
        } else {
            #[cfg(target_os = "linux")]
            {
                let paths = evohime_desktop_ipc::unix_runtime::UnixRuntimePaths::current()
                    .map_err(|error| format!("observation_unavailable: {error}"))?;
                paths.directory.join("hive-observation.sock")
            }
            #[cfg(not(target_os = "linux"))]
            {
                return Err(
                    "observation_unavailable: explicit Hive socket required on this platform"
                        .to_owned(),
                );
            }
        };

        tokio::net::UnixStream::connect(&socket_path)
            .await
            .map_err(|error| format!("observation_unavailable: {error}"))
    }
}

async fn exchange_frame<S>(stream: &mut S, request_bytes: &[u8]) -> Result<Vec<u8>, String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    transport::write_frame(stream, request_bytes)
        .await
        .map_err(|error| format!("observation_unavailable: IPC write failed: {error}"))?;
    transport::read_frame(stream)
        .await
        .map_err(|error| format!("observation_unavailable: IPC read failed: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn returns_observation_unavailable_when_daemon_is_absent() {
        let endpoint = if cfg!(windows) {
            format!(
                r"\\.\pipe\evohime-hive-observation-missing-{}",
                uuid::Uuid::new_v4()
            )
        } else {
            format!(
                "/tmp/evohime-hive-observation-missing-{}.sock",
                uuid::Uuid::new_v4()
            )
        };
        let proxy = ExternalHiveObservationProxy::with_endpoint(endpoint);

        let status_err = proxy
            .snapshot()
            .await
            .expect_err("missing daemon should return unavailable");
        assert!(status_err.starts_with("observation_unavailable"));
    }

    // Each disposable mock serves exactly one typed request and the real
    // response type of that request. An unexpected or legacy command fails
    // the test rather than receiving a successful observation snapshot.
    #[cfg(windows)]
    fn mock_observation_request(
        expected: HiveObservationControlRequest,
        response: &impl serde::Serialize,
    ) -> (ExternalHiveObservationProxy, tokio::task::JoinHandle<()>) {
        use tokio::net::windows::named_pipe::ServerOptions;

        let pipe_name = format!(
            r"\\.\pipe\evohime-hive-observation-test-{}",
            uuid::Uuid::new_v4()
        );
        let mut server = ServerOptions::new()
            .create(&pipe_name)
            .expect("create test named pipe");
        let resp_bytes = serde_json::to_vec(response).expect("encode typed response");
        let server_task = tokio::spawn(async move {
            server.connect().await.expect("accept client");
            let req_bytes = transport::read_frame(&mut server)
                .await
                .expect("read request frame");
            let req: HiveObservationControlRequest =
                serde_json::from_slice(&req_bytes).expect("decode request");
            assert_eq!(req, expected, "exact observation request");
            transport::write_frame(&mut server, &resp_bytes)
                .await
                .expect("write response frame");
        });
        (
            ExternalHiveObservationProxy::with_endpoint(pipe_name),
            server_task,
        )
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn forwards_observation_status_over_named_pipe() {
        let expected = HiveObservationSnapshot {
            schema_version: 1,
            owner: "hive_observation".to_owned(),
            status: "observing".to_owned(),
            reason: String::new(),
            enabled: true,
            next_wake_at_ms: Some(12345),
        };
        let (proxy, server_task) = mock_observation_request(
            HiveObservationControlRequest::GetObservationStatus,
            &expected,
        );
        let status = proxy.snapshot().await.expect("get observation status");
        assert!(status.enabled);
        assert_eq!(status.status, "observing");
        assert_eq!(status.next_wake_at_ms, Some(12345));
        server_task.await.expect("server task completes");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn forwards_exact_scoped_dispatch_file_and_return_over_named_pipe() {
        use evohime_hive_contract::honeycomb::HoneycombTripStatus;

        let project_id = "registered-project-B";
        let task_id = "queen:role-researcher-11111111-1111-4111-8111-111111111111";
        let role = "researcher";
        let topic = "shared topic";
        let trip = |id: &str| HoneycombTripStatus {
            trip_id: id.to_owned(),
            agent_id: "agent-project-B".to_owned(),
            arrived: false,
            eta_ms: 123,
        };

        let expected = trip("dispatch-B");
        let (proxy, server_task) = mock_observation_request(
            HiveObservationControlRequest::DispatchProjectAgentTask {
                project_id: project_id.to_owned(),
                task_id: task_id.to_owned(),
                role: role.to_owned(),
                topic: topic.to_owned(),
            },
            &expected,
        );
        assert_eq!(
            proxy
                .dispatch_project_agent_task(project_id, task_id, role, topic)
                .await
                .expect("scoped dispatch"),
            expected
        );
        server_task.await.expect("dispatch server completes");

        let expected = trip("file-B");
        let (proxy, server_task) = mock_observation_request(
            HiveObservationControlRequest::ProjectAgentFileAccess {
                project_id: project_id.to_owned(),
                task_id: task_id.to_owned(),
                role: role.to_owned(),
                file_path: "src/lib.rs".to_owned(),
                access_kind: "read".to_owned(),
            },
            &expected,
        );
        assert_eq!(
            proxy
                .project_agent_file_access(project_id, task_id, role, r".\src\lib.rs", "read")
                .await
                .expect("scoped normalized file access"),
            expected
        );
        server_task.await.expect("file server completes");

        let expected = trip("return-B");
        let (proxy, server_task) = mock_observation_request(
            HiveObservationControlRequest::CompleteProjectAgentTask {
                project_id: project_id.to_owned(),
                task_id: task_id.to_owned(),
                role: role.to_owned(),
            },
            &expected,
        );
        assert_eq!(
            proxy
                .complete_project_agent_task(project_id, task_id, role)
                .await
                .expect("scoped return"),
            expected
        );
        server_task.await.expect("return server completes");
    }
}
