//! Core-launched packaged browser adapter. Only bounded typed commands cross
//! the stdio boundary; a missing or ambiguous response destroys the worker.

use serde_json::{json, Value};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
};

const MAX_REQUEST: usize = 64 * 1024;
const MAX_RESPONSE: usize = 512 * 1024;
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);

pub struct BrowserBackendProcess {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl BrowserBackendProcess {
    pub async fn spawn() -> Result<Self, String> {
        let executable = std::env::var_os("EVOHIME_BROWSER_BACKEND_EXE")
            .map(PathBuf::from)
            .ok_or_else(|| "browser_backend_unavailable".to_string())?;
        let mut child = Command::new(executable)
            .arg("--evohime-browser-backend")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| "browser_backend_spawn_failed".to_string())?;
        let stdin = child.stdin.take().ok_or("browser_backend_stdio_failed")?;
        let stdout = child.stdout.take().ok_or("browser_backend_stdio_failed")?;
        let mut worker = Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        };
        let response = worker
            .request(Self::command("startup", "ready", &json!({})))
            .await?;
        if response["status"] != "ok" {
            return Err("browser_backend_unavailable".into());
        }
        Ok(worker)
    }

    /// Reaps idle or externally terminated workers without reviving their tabs.
    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub async fn request(&mut self, request: Value) -> Result<Value, String> {
        let expected_id = request["id"]
            .as_str()
            .ok_or("invalid_request_id")?
            .to_owned();
        let line = serde_json::to_vec(&request).map_err(|_| "browser_backend_encode_failed")?;
        if line.len() > MAX_REQUEST {
            return Err("browser_backend_request_too_large".into());
        }
        let result = tokio::time::timeout(RESPONSE_TIMEOUT, async {
            self.stdin
                .write_all(&line)
                .await
                .map_err(|_| "browser_backend_write_failed")?;
            self.stdin
                .write_all(b"\n")
                .await
                .map_err(|_| "browser_backend_write_failed")?;
            self.stdin
                .flush()
                .await
                .map_err(|_| "browser_backend_write_failed")?;
            let mut response = Vec::new();
            loop {
                let chunk = self
                    .stdout
                    .fill_buf()
                    .await
                    .map_err(|_| "browser_backend_read_failed")?;
                if chunk.is_empty() {
                    return Err("browser_backend_unknown_outcome");
                }
                let end = chunk.iter().position(|byte| *byte == b'\n');
                let size = end.map_or(chunk.len(), |index| index + 1);
                if response.len().saturating_add(size) > MAX_RESPONSE {
                    return Err("browser_backend_response_too_large");
                }
                response.extend_from_slice(&chunk[..size]);
                self.stdout.consume(size);
                if end.is_some() {
                    break;
                }
            }
            let value: Value = serde_json::from_slice(&response)
                .map_err(|_| "browser_backend_invalid_response")?;
            validate_response(&value, &expected_id)?;
            Ok(value)
        })
        .await;
        match result {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(code)) => {
                let _ = self.child.start_kill();
                Err(code.into())
            }
            Err(_) => {
                let _ = self.child.start_kill();
                Err("browser_backend_timeout".into())
            }
        }
    }

    pub fn command(id: &str, operation: &str, payload: &Value) -> Value {
        let mut command = json!({"id": id, "op": operation});
        // Never allow payload-supplied protocol identity, operation, selectors,
        // paths, script or unvalidated file bytes to reach the worker.
        for key in ["url", "ref", "page_ref", "text", "value", "delta"] {
            if let Some(value) = payload.get(key) {
                command[key] = value.clone();
            }
        }
        command
    }
}

fn validate_response(value: &Value, id: &str) -> Result<(), &'static str> {
    if value["id"].as_str() != Some(id)
        || !matches!(value["status"].as_str(), Some("ok" | "rejected"))
        || !value["revision"].is_u64()
    {
        return Err("browser_backend_invalid_response");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_identity_and_effect_are_not_overridable() {
        let command = BrowserBackendProcess::command(
            "trusted",
            "navigate",
            &json!({
                "id": "bad", "op": "click", "url": "https://example.com", "script": "steal()", "fileBase64":"x"
            }),
        );
        assert_eq!(
            command,
            json!({"id":"trusted","op":"navigate","url":"https://example.com"})
        );
    }

    #[test]
    fn response_requires_matching_request_and_revision() {
        assert!(validate_response(&json!({"id":"one","status":"ok","revision":0}), "one").is_ok());
        assert!(validate_response(&json!({"id":"two","status":"ok","revision":0}), "one").is_err());
        assert!(validate_response(&json!({"id":"one","status":"ok"}), "one").is_err());
    }
}
