use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use yi_types::kernel::{ConnectionInfo, JupyterMessage};
use zeromq::{Socket, SocketRecv, SocketSend};

use crate::client::{ExecuteError, Inner, Lifecycle};
use crate::framing::{decode, encode, frames_of, zmq_message};
use crate::reduce::{Reduction, StreamChunk, parent_msg_id, reduce};
use crate::{HOST_COMM_TARGET, IOPUB_PROBE_RESEND_MS, READY_TIMEOUT_MS};

const STDERR_DRAIN: Duration = Duration::from_millis(500);

pub(crate) struct ChildTasks {
    pub(crate) kill_tx: mpsc::UnboundedSender<()>,
    pub(crate) monitor: tokio::task::JoinHandle<()>,
    pub(crate) stderr: tokio::task::JoinHandle<()>,
}

pub(crate) fn spawn_child_tasks(
    inner: &Arc<Inner>,
    mut child: tokio::process::Child,
) -> ChildTasks {
    let stderr = child.stderr.take();
    let (drained_tx, mut drained_rx) = tokio::sync::oneshot::channel::<()>();
    let stderr_task = {
        let inner = Arc::clone(inner);
        tokio::spawn(async move {
            use tokio::io::AsyncReadExt;
            let _dropped_at_eof = drained_tx;
            let Some(mut stderr) = stderr else { return };
            let mut buffer = [0_u8; 4_096];
            while let Ok(read) = stderr.read(&mut buffer).await {
                if read == 0 {
                    break;
                }
                if let Ok(mut tail) = inner.kernel_stderr.lock() {
                    tail.push(&String::from_utf8_lossy(&buffer[..read]));
                }
            }
        })
    };
    let (kill_tx, mut kill_rx) = mpsc::unbounded_channel::<()>();
    let held = inner.held.lock().ok().and_then(|mut held| held.take());
    let monitor = {
        let inner = Arc::clone(inner);
        tokio::spawn(async move {
            let _held_until_the_child_is_reaped = held;
            loop {
                tokio::select! {
                    status = child.wait() => {
                        // Invariant: an exited kernel reads shut down before anyone hears of it, and
                        // its cell is taken so no other failure can answer it while stderr drains.
                        let unexpected = inner.state() != Lifecycle::Shutdown;
                        inner.set_state(Lifecycle::Shutdown);
                        let cell = unexpected.then(|| inner.take_active()).flatten();
                        if let Ok(mut exited) = inner.exited.lock() {
                            *exited = true;
                        }
                        inner.exit_notify.notify_waiters();
                        if unexpected {
                            // A grandchild holding the pipe never reaches EOF, hence the bound.
                            let _ = tokio::time::timeout(STDERR_DRAIN, &mut drained_rx).await;
                            let detail = status
                                .map(|status| status.to_string())
                                .unwrap_or_else(|error| error.to_string());
                            inner.diagnostic(&format!("unexpected exit {detail}"));
                            if let Some(cell) = cell {
                                let _ = cell.send(Err(ExecuteError::Failed(format!(
                                    "Kernel exited unexpectedly. stderr tail:\n{}",
                                    inner.stderr_tail()
                                ))));
                            }
                            inner.cleanup_resources();
                        }
                        break;
                    }
                    signal = kill_rx.recv() => {
                        if signal.is_none() {
                            continue;
                        }
                        let _already_gone = child.start_kill();
                    }
                }
            }
        })
    };
    ChildTasks {
        kill_tx,
        monitor,
        stderr: stderr_task,
    }
}

pub(crate) async fn connect_sockets(
    info: &ConnectionInfo,
) -> Result<
    (
        zeromq::DealerSocket,
        zeromq::SubSocket,
        zeromq::DealerSocket,
    ),
    String,
> {
    let _span = yi_types::trace::span("kernel.connect");
    let endpoint = |port: u32| format!("{}://{}:{port}", info.transport, info.ip);
    let mut shell = zeromq::DealerSocket::new();
    let mut iopub = zeromq::SubSocket::new();
    let mut control = zeromq::DealerSocket::new();
    shell
        .connect(&endpoint(info.shell_port))
        .await
        .map_err(|error| format!("shell connect: {error}"))?;
    iopub
        .connect(&endpoint(info.iopub_port))
        .await
        .map_err(|error| format!("iopub connect: {error}"))?;
    control
        .connect(&endpoint(info.control_port))
        .await
        .map_err(|error| format!("control connect: {error}"))?;
    iopub
        .subscribe("")
        .await
        .map_err(|error| format!("iopub subscribe: {error}"))?;
    Ok((shell, iopub, control))
}

/// Ready once shell answers `kernel_info` and iopub has carried a message: a SUB socket hears
/// nothing until its subscription reaches the kernel, so the first cell cannot lose output.
pub(crate) async fn probe_ready(
    inner: &Arc<Inner>,
    (shell, iopub): (&mut zeromq::DealerSocket, &mut zeromq::SubSocket),
    info: &ConnectionInfo,
    closed: &(dyn Fn(&str) -> String + Sync),
) -> Result<(), String> {
    let _span = yi_types::trace::span("kernel.probe_ready");
    let deadline = tokio::time::Instant::now() + Duration::from_millis(READY_TIMEOUT_MS);
    let mut pace = yi_types::backoff::backoff(Duration::from_millis(IOPUB_PROBE_RESEND_MS));
    let mut request_id = String::new();
    let (mut resend, mut replied, mut published) = (true, false, false);
    while !(replied && published) {
        if inner.state() == Lifecycle::Shutdown || inner.exited.lock().is_ok_and(|exited| *exited) {
            let tail = inner.stderr_tail();
            return Err(format!("Kernel exited during startup. stderr:\n{tail}"));
        }
        if std::mem::take(&mut resend) {
            let message = inner.build("kernel_info_request", Map::new())?;
            request_id.clone_from(&message.header.msg_id);
            let frames = zmq_message(encode(&message, &info.key)).ok_or("empty kernel_info")?;
            shell
                .send(frames)
                .await
                .map_err(|error| closed(&error.to_string()))?;
        }
        let wait = if replied { pace() } else { Duration::ZERO };
        tokio::select! {
            () = tokio::time::sleep_until(deadline) => return Err(format!(
                "Kernel did not respond to kernel_info_request within {READY_TIMEOUT_MS}ms. stderr tail:\n{}",
                inner.stderr_tail()
            )),
            incoming = shell.recv() => {
                let frames = incoming.map_err(|error| closed(&error.to_string()))?;
                replied |= decode(&frames_of(frames)).is_some_and(|reply| {
                    reply.header.msg_type == "kernel_info_reply"
                        && parent_msg_id(&reply) == Some(request_id.as_str())
                });
            }
            incoming = iopub.recv() => {
                let frames = incoming.map_err(|error| closed(&error.to_string()))?;
                published = true;
                if let Some(decoded) = decode(&frames_of(frames)) {
                    dispatch_iopub(inner, &decoded);
                }
            }
            () = tokio::time::sleep(wait), if replied => resend = true,
        }
    }
    Ok(())
}

fn dispatch_iopub(inner: &Arc<Inner>, decoded: &JupyterMessage) {
    // Comms dispatch before the parent-header filter: a detached task's host request
    // must dispatch with no active execution (design §9.2).
    match decoded.header.msg_type.as_str() {
        "comm_open" | "comm_msg" | "comm_close" => handle_comm(inner, decoded),
        _ => handle_execution_message(inner, decoded),
    }
}

pub(crate) fn spawn_control_task(
    inner: &Arc<Inner>,
    mut control: zeromq::DealerSocket,
    mut control_rx: mpsc::UnboundedReceiver<Vec<Vec<u8>>>,
) -> tokio::task::JoinHandle<()> {
    let inner = Arc::clone(inner);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                outbound = control_rx.recv() => {
                    let Some(frames) = outbound else { break };
                    if let Some(message) = zmq_message(frames)
                        && control.send(message).await.is_err() {
                            break;
                        }
                }
                incoming = control.recv() => {
                    let Ok(message) = incoming else {
                        if inner.state() != Lifecycle::Shutdown {
                            inner.diagnostic("control pump failed");
                        }
                        break;
                    };
                    let Some(decoded) = decode(&frames_of(message)) else { continue };
                    let Some(parent) = parent_msg_id(&decoded).map(str::to_owned) else { continue };
                    let sender = inner.pending_control.lock().ok().and_then(|mut pending| {
                        let matches = pending
                            .get(&parent)
                            .is_some_and(|(msg_type, _)| *msg_type == decoded.header.msg_type);
                        if matches { pending.remove(&parent) } else { None }
                    });
                    if let Some((_, tx)) = sender {
                        let _ = tx.send(());
                    }
                }
            }
        }
    })
}

pub(crate) fn spawn_iopub_task(
    inner: &Arc<Inner>,
    mut iopub: zeromq::SubSocket,
) -> tokio::task::JoinHandle<()> {
    let inner = Arc::clone(inner);
    tokio::spawn(async move {
        loop {
            let incoming = iopub.recv().await;
            let Ok(message) = incoming else {
                if inner.state() != Lifecycle::Shutdown {
                    inner.diagnostic("iopub pump failed");
                    inner.reject_active(ExecuteError::Failed(
                        "Kernel IOPub channel failed".to_owned(),
                    ));
                }
                break;
            };
            if let Some(decoded) = decode(&frames_of(message)) {
                dispatch_iopub(&inner, &decoded);
            }
        }
    })
}

/// Shell replies are drained here or the receive queue grows unboundedly (design §9); a user
/// cell's own reply carries its names.
pub(crate) fn spawn_shell_task(
    inner: &Arc<Inner>,
    mut shell: zeromq::DealerSocket,
    mut shell_rx: mpsc::UnboundedReceiver<Vec<Vec<u8>>>,
) -> tokio::task::JoinHandle<()> {
    let inner = Arc::clone(inner);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                outbound = shell_rx.recv() => {
                    let Some(frames) = outbound else { break };
                    if let Some(message) = zmq_message(frames)
                        && shell.send(message).await.is_err() {
                            break;
                        }
                }
                incoming = shell.recv() => {
                    let Ok(message) = incoming else { break };
                    if let Some(reply) = decode(&frames_of(message)) {
                        inner.take_reply(&reply);
                    }
                }
            }
        }
    })
}

pub(crate) fn handle_execution_message(inner: &Arc<Inner>, message: &JupyterMessage) {
    let parent = parent_msg_id(message).map(str::to_owned);
    let mut done = false;
    if let Ok(mut active) = inner.active.lock()
        && let Some(current) = active.as_mut()
        && parent.as_deref() == Some(current.cell.request_msg_id.as_str())
    {
        let mut stream_sink = current.on_stream.take();
        let reduction = {
            let mut callback = stream_sink
                .as_mut()
                .map(|sink| move |chunk: StreamChunk<'_>| sink(chunk.name, chunk.text));
            reduce(
                &mut current.cell,
                message,
                callback
                    .as_mut()
                    .map(|callback| callback as &mut dyn FnMut(StreamChunk<'_>)),
            )
        };
        current.on_stream = stream_sink;
        done = reduction == Reduction::Done;
    }
    if done {
        inner.resolve_active(parent.as_deref(), true, None);
        inner.touch();
    }
}

pub(crate) fn handle_comm(inner: &Arc<Inner>, message: &JupyterMessage) {
    let Some(comm_id) = message.content.get("comm_id").and_then(Value::as_str) else {
        return;
    };
    match message.header.msg_type.as_str() {
        "comm_close" => {
            if let Ok(mut targets) = inner.comm_targets.lock() {
                targets.remove(comm_id);
            }
            // Incident: an abandoned `rlm.receive` polled on for 300 s and lost the mail it took.
            if let Ok(mut in_flight) = inner.in_flight_host.lock() {
                in_flight.retain(|(id, task)| {
                    if id == comm_id {
                        task.abort();
                    }
                    id != comm_id
                });
            }
            if let Ok(mut handled) = inner.handled_host_comm_ids.lock() {
                handled.remove(comm_id);
            }
        }
        "comm_open" => {
            let Some(target) = message.content.get("target_name").and_then(Value::as_str) else {
                return;
            };
            if let Ok(mut targets) = inner.comm_targets.lock() {
                targets.insert(comm_id.to_owned(), target.to_owned());
            }
            if target == HOST_COMM_TARGET {
                start_host_request(inner, comm_id, message.content.get("data"));
            }
        }
        "comm_msg" => {
            let is_host = inner.comm_targets.lock().ok().is_some_and(|targets| {
                targets.get(comm_id).map(String::as_str) == Some(HOST_COMM_TARGET)
            });
            if is_host {
                start_host_request(inner, comm_id, message.content.get("data"));
            }
        }
        _ => {}
    }
}

fn start_host_request(inner: &Arc<Inner>, comm_id: &str, data: Option<&Value>) {
    {
        let Ok(mut handled) = inner.handled_host_comm_ids.lock() else {
            return;
        };
        // One dispatch per comm id: the Python shim's comm_open carries the
        // payload and a duplicate comm_msg must not double-dispatch (design §9.2).
        if !handled.insert(comm_id.to_owned()) {
            return;
        }
    }
    let payload = data.and_then(Value::as_object).cloned();
    let inner_task = Arc::clone(inner);
    let comm_id = comm_id.to_owned();
    let comm_id_owned = comm_id.clone();
    let task = tokio::spawn(async move {
        let reply = dispatch_host_request(&inner_task, payload).await;
        let data = match reply {
            Ok(mut result) => {
                let mut envelope = Map::new();
                envelope.insert("status".to_owned(), Value::String("ok".to_owned()));
                envelope.append(&mut result);
                // The envelope owns `status`; a handler result must not overwrite it.
                envelope.insert("status".to_owned(), Value::String("ok".to_owned()));
                envelope
            }
            Err(error) => {
                inner_task.diagnostic(&format!("host request failed for comm {comm_id}: {error}"));
                let mut envelope = Map::new();
                envelope.insert("status".to_owned(), Value::String("error".to_owned()));
                envelope.insert("error".to_owned(), Value::String(error));
                envelope
            }
        };
        let content = json!({"comm_id": comm_id, "data": data})
            .as_object()
            .cloned()
            .unwrap_or_default();
        let reply_send = inner_task
            .connection
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .and_then(|connection| {
                let message = inner_task.build("comm_msg", content).ok()?;
                // Replies go on the control channel so a busy shell cannot
                // starve them (design §9.2).
                Some(inner_task.send_control(encode(&message, &connection.key)))
            });
        if !matches!(reply_send, Some(Ok(()))) {
            inner_task.diagnostic(&format!(
                "failed to send host request reply for comm {comm_id}"
            ));
        }
        inner_task.touch();
    });
    if let Ok(mut in_flight) = inner.in_flight_host.lock() {
        in_flight.retain(|(_, task)| !task.is_finished());
        in_flight.push((comm_id_owned, task));
    }
}

async fn dispatch_host_request(
    inner: &Arc<Inner>,
    payload: Option<Map<String, Value>>,
) -> Result<Map<String, Value>, String> {
    let payload = payload.ok_or("host request payload must be an object")?;
    let request_type = payload
        .get("type")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or("host request payload must have a string type")?;
    let host = inner.host.as_ref().ok_or_else(|| {
        format!("host request type \"{request_type}\" is not available in this session")
    })?;
    match host.dispatch(&request_type, payload) {
        Some(future) => future.await,
        None => Err(format!(
            "host request type \"{request_type}\" is not available in this session"
        )),
    }
}

#[cfg(test)]
#[path = "../tests/unit/pump.rs"]
mod tests;

impl Inner {
    pub(crate) fn touch(&self) {
        if let Ok(mut since) = self.quiet_since.lock() {
            *since = std::time::Instant::now();
        }
    }
}

impl crate::client::KernelManager {
    /// How long the kernel has run no cell and served no host request; `None` while it does.
    pub fn idle_for(&self) -> Option<std::time::Duration> {
        let inner = &self.inner;
        let cell = inner.active.lock().map_or(true, |active| active.is_some());
        let serving = (inner.in_flight_host.lock()).map_or(true, |tasks| {
            tasks.iter().any(|(_, task)| !task.is_finished())
        });
        if !self.is_running() || cell || serving {
            return None;
        }
        inner.quiet_since.lock().ok().map(|since| since.elapsed())
    }
}
