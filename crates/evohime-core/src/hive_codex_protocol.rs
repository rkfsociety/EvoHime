//! Ограниченный private transport Codex app-server. Отдельно от UI и
//! Model Gateway; сырые protocol payload не попадают в журнал/проекции.

use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot},
};
use tokio_util::sync::CancellationToken;

const MAX_FRAME: usize = 512 * 1024;
const MAX_PENDING: usize = 64;
const MAX_SUBSCRIPTIONS: usize = 64;
const EVENT_QUEUE: usize = 64;
const MAX_ABANDONED_REQUESTS: usize = MAX_PENDING * 16;
const RPC_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ProtocolError {
    #[error("hive_codex_transport_closed")]
    Closed,
    #[error("hive_codex_protocol_error")]
    Malformed,
    #[error("hive_codex_protocol_frame_limit")]
    Oversized,
    #[error("hive_codex_protocol_capacity")]
    Capacity,
    #[error("hive_codex_protocol_timeout")]
    Timeout,
    #[error("hive_codex_rpc_rejected")]
    Rejected,
}

type Reply = oneshot::Sender<Result<Value, ProtocolError>>;

/// Private raw event; only the Core host consumes it after checking identity.
pub(crate) struct ThreadEvent {
    pub(crate) method: String,
    pub(crate) params: Value,
    pub(crate) request_id: Option<Value>,
}

enum Command {
    Request {
        id: u64,
        method: &'static str,
        params: Value,
        reply: Reply,
    },
    CancelRequest {
        id: u64,
    },
    Subscribe {
        thread: String,
        receiver: mpsc::Sender<ThreadEvent>,
        reply: oneshot::Sender<Result<(), ProtocolError>>,
    },
    Unsubscribe {
        thread: String,
    },
    Notify {
        method: &'static str,
    },
    Reply {
        thread: String,
        id: Value,
        result: Value,
        ack: oneshot::Sender<Result<(), ProtocolError>>,
    },
}

/// One Core-owned RPC connection. A request timeout is retired by ID without
/// replaying it or closing unrelated thread subscriptions.
#[derive(Clone)]
pub(crate) struct AppServerClient {
    commands: mpsc::Sender<Command>,
    next_id: Arc<AtomicU64>,
    shutdown: CancellationToken,
}

impl AppServerClient {
    pub(crate) fn from_streams<R, W>(reader: R, writer: W) -> Self
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (commands, rx) = mpsc::channel(MAX_PENDING);
        let shutdown = CancellationToken::new();
        tokio::spawn(actor(BufReader::new(reader), writer, rx, shutdown.clone()));
        Self {
            commands,
            next_id: Arc::new(AtomicU64::new(1)),
            shutdown,
        }
    }

    pub(crate) async fn initialize(&self) -> Result<(), ProtocolError> {
        let result = self
            .request(
                "initialize",
                json!({
                    "clientInfo": {"name": "evohime", "title": "EvoHime", "version": "0.1.0"},
                    "capabilities": {"experimentalApi": true, "explicitGatewayOauth": true}
                }),
            )
            .await?;
        // Never log codexHome or the raw reply; verify only expected protocol shape.
        if !result.get("userAgent").is_some_and(Value::is_string) {
            self.close();
            return Err(ProtocolError::Malformed);
        }
        self.send(Command::Notify {
            method: "initialized",
        })
        .await
    }

    async fn send(&self, command: Command) -> Result<(), ProtocolError> {
        match tokio::time::timeout(RPC_TIMEOUT, self.commands.send(command)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(ProtocolError::Closed),
            Err(_) => {
                self.close();
                Err(ProtocolError::Timeout)
            }
        }
    }

    pub(crate) async fn request(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<Value, ProtocolError> {
        self.request_with_timeout(method, params, RPC_TIMEOUT).await
    }

    async fn request_with_timeout(
        &self,
        method: &'static str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, ProtocolError> {
        if self.shutdown.is_cancelled() {
            return Err(ProtocolError::Closed);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if id == u64::MAX {
            self.close();
            return Err(ProtocolError::Capacity);
        }
        let (reply, result) = oneshot::channel();
        self.send(Command::Request {
            id,
            method,
            params,
            reply,
        })
        .await?;
        match tokio::time::timeout(timeout, result).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(ProtocolError::Closed),
            Err(_) => {
                // If the command queue is full, leaving the pending sender in
                // the actor is still safe: a late response resolves a dropped
                // receiver and remains correlated to this request ID.
                let _ = self.commands.try_send(Command::CancelRequest { id });
                Err(ProtocolError::Timeout)
            }
        }
    }

    /// Subscribe before turn/start so early events cannot be lost.
    pub(crate) async fn subscribe(
        &self,
        thread: &str,
    ) -> Result<ThreadSubscription, ProtocolError> {
        if !valid_id(thread) {
            return Err(ProtocolError::Malformed);
        }
        let (receiver, events) = mpsc::channel(EVENT_QUEUE);
        let (reply, result) = oneshot::channel();
        self.send(Command::Subscribe {
            thread: thread.to_owned(),
            receiver,
            reply,
        })
        .await?;
        match tokio::time::timeout(RPC_TIMEOUT, result).await {
            Ok(Ok(Ok(()))) => Ok(ThreadSubscription {
                thread: thread.to_owned(),
                events,
                client: self.clone(),
            }),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(_)) => Err(ProtocolError::Closed),
            Err(_) => {
                self.close();
                Err(ProtocolError::Timeout)
            }
        }
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.shutdown.is_cancelled() || self.commands.is_closed()
    }

    pub(crate) async fn closed(&self) {
        self.shutdown.cancelled().await;
    }

    pub(crate) fn close(&self) {
        self.shutdown.cancel();
    }
}

pub(crate) struct ThreadSubscription {
    thread: String,
    pub(crate) events: mpsc::Receiver<ThreadEvent>,
    client: AppServerClient,
}

fn tool_reply_result(success: bool, content: &str) -> Value {
    json!({"success": success, "contentItems": [{"type": "inputText", "text": content}]})
}

/// Test the exact second-level JSON envelope before removing a pending RPC
/// owner or handing it to the shared transport actor.
pub(crate) fn tool_reply_fits(id: &Value, success: bool, content: &str) -> bool {
    valid_request_id(id)
        && content.len() <= MAX_FRAME / 2
        && serde_json::to_vec(&json!({"id": id, "result": tool_reply_result(success, content)}))
            .is_ok_and(|bytes| bytes.len() < MAX_FRAME)
}

impl ThreadSubscription {
    /// Возвращаем ответ только на запрос, принадлежащий этой подписке.
    pub(crate) async fn reply_tool(
        &self,
        id: Value,
        success: bool,
        content: &str,
    ) -> Result<(), ProtocolError> {
        if !tool_reply_fits(&id, success, content) {
            return Err(ProtocolError::Malformed);
        }
        let (ack, result) = oneshot::channel();
        self.client
            .send(Command::Reply {
                thread: self.thread.clone(),
                id,
                result: tool_reply_result(success, content),
                ack,
            })
            .await?;
        match tokio::time::timeout(RPC_TIMEOUT, result).await {
            Ok(Ok(value)) => value,
            Ok(Err(_)) => Err(ProtocolError::Closed),
            Err(_) => {
                self.client.close();
                Err(ProtocolError::Timeout)
            }
        }
    }
}

impl Drop for ThreadSubscription {
    fn drop(&mut self) {
        // If unsubscribe cannot be delivered, shut the transport down rather
        // than leave a stale owner for a later assignment.
        if self
            .client
            .commands
            .try_send(Command::Unsubscribe {
                thread: self.thread.clone(),
            })
            .is_err()
        {
            self.client.close();
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.'))
}

fn valid_request_id(id: &Value) -> bool {
    id.is_u64() || id.as_str().is_some_and(valid_id)
}

async fn read_frame<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Value, ProtocolError> {
    let mut line = Vec::new();
    loop {
        let data = reader.fill_buf().await.map_err(|_| ProtocolError::Closed)?;
        if data.is_empty() {
            return Err(if line.is_empty() {
                ProtocolError::Closed
            } else {
                ProtocolError::Malformed
            });
        }
        let newline = data.iter().position(|byte| *byte == b'\n');
        let take = newline.map_or(data.len(), |pos| pos + 1);
        if line.len().saturating_add(take) > MAX_FRAME {
            return Err(ProtocolError::Oversized);
        }
        line.extend_from_slice(&data[..take]);
        reader.consume(take);
        if newline.is_some() {
            return serde_json::from_slice::<Value>(&line).map_err(|_| ProtocolError::Malformed);
        }
    }
}

async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &Value,
) -> Result<(), ProtocolError> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| ProtocolError::Malformed)?;
    if bytes.len() >= MAX_FRAME {
        return Err(ProtocolError::Oversized);
    }
    bytes.push(b'\n');
    tokio::time::timeout(RPC_TIMEOUT, async {
        writer
            .write_all(&bytes)
            .await
            .map_err(|_| ProtocolError::Closed)?;
        writer.flush().await.map_err(|_| ProtocolError::Closed)
    })
    .await
    .map_err(|_| ProtocolError::Timeout)?
}

async fn actor<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin>(
    mut reader: R,
    mut writer: W,
    mut commands: mpsc::Receiver<Command>,
    shutdown: CancellationToken,
) {
    // Read frames independently: selecting against read_frame would otherwise
    // cancel a partially consumed line whenever a command arrives.
    let mut pending = HashMap::<u64, Reply>::new();
    let mut abandoned = HashSet::<u64>::new();
    let mut subscriptions = HashMap::<String, mpsc::Sender<ThreadEvent>>::new();
    let mut tool_requests = HashMap::<String, String>::new();
    let (frame_tx, mut frame_rx) = mpsc::channel(MAX_PENDING);
    let read_frames = async {
        loop {
            let frame = tokio::select! {
                _ = shutdown.cancelled() => break,
                frame = read_frame(&mut reader) => frame,
            };
            let terminal = frame.is_err();
            let sent = tokio::select! {
                _ = shutdown.cancelled() => break,
                sent = frame_tx.send(frame) => sent,
            };
            if sent.is_err() || terminal {
                break;
            }
        }
    };
    let run = async {
        loop {
            tokio::select! {
                _ = shutdown.cancelled() => break,
                command = commands.recv() => {
                    let Some(command) = command else { break };
                    let value = match command {
                        Command::Request { id, method, params, reply } => {
                            if pending.len() >= MAX_PENDING {
                                let _ = reply.send(Err(ProtocolError::Capacity));
                                continue;
                            }
                            pending.insert(id, reply);
                            json!({"id": id, "method": method, "params": params})
                        }
                        Command::CancelRequest { id } => {
                            if pending.remove(&id).is_some() {
                                if abandoned.len() >= MAX_ABANDONED_REQUESTS {
                                    break;
                                }
                                abandoned.insert(id);
                            }
                            continue;
                        }
                        Command::Subscribe { thread, receiver, reply } => {
                            let result = if subscriptions.len() >= MAX_SUBSCRIPTIONS || subscriptions.contains_key(&thread) {
                                Err(ProtocolError::Capacity)
                            } else {
                                subscriptions.insert(thread, receiver);
                                Ok(())
                            };
                            let _ = reply.send(result);
                            continue;
                        }
                        Command::Unsubscribe { thread } => {
                            if tool_requests.values().any(|owner| owner == &thread) {
                                break; // caller detached with unresolved request
                            }
                            subscriptions.remove(&thread);
                            continue;
                        }
                        Command::Notify { method } => json!({"method": method}),
                        Command::Reply { thread, id, result, ack } => {
                            let key = id.to_string();
                            if tool_requests.get(&key) != Some(&thread) {
                                let _ = ack.send(Err(ProtocolError::Rejected));
                                continue;
                            }
                            tool_requests.remove(&key);
                            let result = write_frame(&mut writer, &json!({"id": id, "result": result})).await;
                            let failed = result.is_err();
                            let _ = ack.send(result);
                            if failed { break; }
                            continue;
                        }
                    };
                    if write_frame(&mut writer, &value).await.is_err() { break; }
                }
                frame = frame_rx.recv() => {
                    let Some(Ok(frame)) = frame else { break };
                    if !frame.is_object() { break; }
                    if let Some(method) = frame.get("method").and_then(Value::as_str) {
                        if method.len() > 128 { break; }
                        let id = frame.get("id").cloned();
                        if id.as_ref().is_some_and(|id| !valid_request_id(id)) { break; }
                        let params = frame.get("params").cloned().unwrap_or(Value::Null);
                        let thread = params.get("threadId").and_then(Value::as_str);
                        // Only dynamic tool calls are delegated; no automatic native
                        // command, patch, permissions, browser, or MCP approvals.
                        if id.is_some() && method != "item/tool/call" {
                            if write_frame(&mut writer, &json!({"id": id, "error":
                                {"code": -32601, "message": "hive_codex_native_request_denied"}})).await.is_err() { break; }
                            continue;
                        }
                        if let Some((owner, channel)) = thread.and_then(|thread| subscriptions.get(thread).map(|channel| (thread, channel))) {
                            if let Some(request) = id.as_ref() {
                                if tool_requests.len() >= MAX_PENDING || tool_requests.insert(request.to_string(), owner.to_owned()).is_some() {
                                    break; // duplicate request identity cannot be replayed
                                }
                            }
                            if channel.try_send(ThreadEvent { method: method.to_owned(), params, request_id: id }).is_err() {
                                break; // fail closed: do not lose lifecycle evidence
                            }
                        } else if let Some(id) = id {
                            if write_frame(&mut writer, &json!({"id": id, "error":
                                {"code": -32601, "message": "hive_codex_unbound_thread"}})).await.is_err() { break; }
                        }
                    } else {
                        let Some(id) = frame.get("id").and_then(Value::as_u64) else { break };
                        let Some(reply) = pending.remove(&id) else {
                            if abandoned.remove(&id) {
                                continue;
                            }
                            break;
                        };
                        let result = match (frame.get("result"), frame.get("error")) {
                            (Some(value), None) => Ok(value.clone()),
                            (None, Some(_)) => Err(ProtocolError::Rejected),
                            _ => Err(ProtocolError::Malformed),
                        };
                        let fatal_protocol_error = result == Err(ProtocolError::Malformed);
                        let _ = reply.send(result);
                        if fatal_protocol_error {
                            break;
                        }
                    }
                }
            }
        }
        shutdown.cancel();
    };
    // Дочитываем уже полученные кадры перед EOF; read side завершится
    // при остановке run, даже если сервер больше не присылает данные.
    tokio::join!(run, read_frames);
    shutdown.cancel();
    for (_, reply) in pending {
        let _ = reply.send(Err(ProtocolError::Closed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_serialized_reply_bound_includes_json_escaping() {
        let id = json!(1);
        assert!(tool_reply_fits(&id, true, &"a".repeat(256 * 1024)));
        // Raw string fits the old 256 KiB content cap but its JSON envelope
        // does not fit the shared 512 KiB transport.
        assert!(!tool_reply_fits(&id, true, &"\0".repeat(100 * 1024)));
        assert!(tool_reply_fits(&id, false, "Report unavailable."));
    }

    #[tokio::test]
    async fn concurrent_responses_and_notifications_remain_thread_scoped() {
        let (wire, server) = tokio::io::duplex(MAX_FRAME);
        let (reader, writer) = tokio::io::split(wire);
        let (server_rx, mut server_tx) = tokio::io::split(server);
        let mut server_rx = BufReader::new(server_rx);
        let client = AppServerClient::from_streams(reader, writer);
        let mut a = client.subscribe("thread-a").await.unwrap();
        let mut b = client.subscribe("thread-b").await.unwrap();
        let live = async {
            let first = read_frame(&mut server_rx).await.unwrap();
            let second = read_frame(&mut server_rx).await.unwrap();
            // Reverse ordering deliberately.
            write_frame(
                &mut server_tx,
                &json!({"id": second["id"], "result": second["params"]}),
            )
            .await
            .unwrap();
            write_frame(
                &mut server_tx,
                &json!({"method": "turn/completed", "params": {"threadId": "thread-b"}}),
            )
            .await
            .unwrap();
            write_frame(
                &mut server_tx,
                &json!({"id": first["id"], "result": first["params"]}),
            )
            .await
            .unwrap();
            write_frame(
                &mut server_tx,
                &json!({"method": "turn/completed", "params": {"threadId": "thread-a"}}),
            )
            .await
            .unwrap();
        };
        let request = async {
            let (one, two) = tokio::join!(
                client.request("thread/read", json!("a")),
                client.request("thread/read", json!("b"))
            );
            assert_eq!(one.unwrap(), json!("a"));
            assert_eq!(two.unwrap(), json!("b"));
            assert_eq!(
                a.events.recv().await.unwrap().params["threadId"],
                "thread-a"
            );
            assert_eq!(
                b.events.recv().await.unwrap().params["threadId"],
                "thread-b"
            );
        };
        tokio::join!(live, request);
        client.close();
    }

    #[tokio::test]
    async fn request_timeout_discards_late_reply_without_closing_siblings() {
        let (wire, server) = tokio::io::duplex(MAX_FRAME);
        let (reader, writer) = tokio::io::split(wire);
        let (server_rx, mut server_tx) = tokio::io::split(server);
        let mut server_rx = BufReader::new(server_rx);
        let client = AppServerClient::from_streams(reader, writer);
        let mut sibling = client.subscribe("sibling-thread").await.unwrap();
        let server = async {
            let timed_out = read_frame(&mut server_rx).await.unwrap();
            let next = read_frame(&mut server_rx).await.unwrap();
            write_frame(
                &mut server_tx,
                &json!({"id":next["id"],"result":{"ok":true}}),
            )
            .await
            .unwrap();
            // A delayed response for the cancelled request is ignored by its
            // tombstone and must not terminate the shared actor.
            write_frame(
                &mut server_tx,
                &json!({"id":timed_out["id"],"result":{"late":true}}),
            )
            .await
            .unwrap();
            write_frame(
                &mut server_tx,
                &json!({"method":"turn/completed",
                    "params":{"threadId":"sibling-thread","turn":{"id":"sibling-turn","status":"completed"}}}),
            )
            .await
            .unwrap();
        };
        let client_side = async {
            assert_eq!(
                client
                    .request_with_timeout("thread/start", json!({}), Duration::from_millis(10),)
                    .await,
                Err(ProtocolError::Timeout)
            );
            assert!(!client.is_closed());
            assert_eq!(
                client.request("account/read", json!({})).await.unwrap(),
                json!({"ok":true})
            );
            assert_eq!(
                sibling.events.recv().await.unwrap().params["threadId"],
                "sibling-thread"
            );
            assert!(!client.is_closed());
        };
        tokio::time::timeout(Duration::from_secs(20), async {
            tokio::join!(server, client_side);
        })
        .await
        .unwrap();
        client.close();
    }

    #[tokio::test]
    async fn unbound_or_native_server_requests_are_denied() {
        let (wire, server) = tokio::io::duplex(8192);
        let (reader, writer) = tokio::io::split(wire);
        let (server_rx, mut server_tx) = tokio::io::split(server);
        let mut server_rx = BufReader::new(server_rx);
        let client = AppServerClient::from_streams(reader, writer);
        let _sub = client.subscribe("thread-a").await.unwrap();
        write_frame(&mut server_tx, &json!({"id": 1, "method": "item/commandExecution/requestApproval", "params": {"threadId": "thread-a"}})).await.unwrap();
        let reply = read_frame(&mut server_rx).await.unwrap();
        assert_eq!(
            reply["error"]["message"],
            "hive_codex_native_request_denied"
        );
        write_frame(
            &mut server_tx,
            &json!({"id": 2, "method": "item/tool/call", "params": {"threadId": "thread-no"}}),
        )
        .await
        .unwrap();
        let reply = read_frame(&mut server_rx).await.unwrap();
        assert_eq!(reply["error"]["message"], "hive_codex_unbound_thread");
        client.close();
    }

    #[tokio::test]
    async fn only_owning_thread_can_answer_tool_request_once() {
        let (wire, server) = tokio::io::duplex(8192);
        let (reader, writer) = tokio::io::split(wire);
        let (server_rx, mut server_tx) = tokio::io::split(server);
        let mut server_rx = BufReader::new(server_rx);
        let client = AppServerClient::from_streams(reader, writer);
        let mut a = client.subscribe("thread-a").await.unwrap();
        let b = client.subscribe("thread-b").await.unwrap();
        write_frame(
            &mut server_tx,
            &json!({"id": "request-1", "method": "item/tool/call",
            "params": {"threadId": "thread-a", "tool": "read"}}),
        )
        .await
        .unwrap();
        let event = a.events.recv().await.unwrap();
        assert_eq!(event.method, "item/tool/call");
        let id = event.request_id.unwrap();
        assert_eq!(
            b.reply_tool(id.clone(), true, "wrong").await,
            Err(ProtocolError::Rejected)
        );
        a.reply_tool(id.clone(), true, "right").await.unwrap();
        let reply = read_frame(&mut server_rx).await.unwrap();
        assert_eq!(reply["result"]["contentItems"][0]["text"], "right");
        assert_eq!(
            a.reply_tool(id, true, "duplicate").await,
            Err(ProtocolError::Rejected)
        );
        client.close();
    }

    #[tokio::test]
    async fn bounded_reader_rejects_oversize_and_invalid_utf8() {
        let mut invalid = BufReader::new(&b"\xff\n"[..]);
        assert_eq!(
            read_frame(&mut invalid).await,
            Err(ProtocolError::Malformed)
        );
        let huge = vec![b'x'; MAX_FRAME + 1];
        let mut reader = BufReader::new(huge.as_slice());
        assert_eq!(read_frame(&mut reader).await, Err(ProtocolError::Oversized));
    }
}
