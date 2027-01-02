use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use yi_types::kernel::{ConnectionInfo, JupyterMessage};
use zeromq::{Socket, SocketRecv, SocketSend};

use crate::client::{CRASHED, ExecuteError, HostHandlers, Inner, KILLED, KernelEnd, Lifecycle};
use crate::framing::{decode, encode, frames_of, zmq_message};
use crate::reduce::{Reduction, StreamChunk, parent_msg_id, reduce};
use crate::{HOST_COMM_TARGET, IOPUB_PROBE_RESEND_MS, READY_TIMEOUT_MS};

const STDERR_DRAIN: Duration = Duration::from_millis(500);
/// A dying kernel closes its channels before it is reaped, and its own exit says more.
const EXIT_GRACE: Duration = Duration::from_millis(500);
const CHANNEL_LOOK: Duration = Duration::from_secs(1);

type Kill = mpsc::WeakUnboundedSender<()>;

pub(crate) struct ChildTasks {
    pub(crate) kill_tx: mpsc::UnboundedSender<()>,
    pub(crate) stderr: tokio::task::JoinHandle<()>,
}

pub(crate) type Hold = Box<dyn FnOnce(u32) -> Box<dyn std::any::Any + Send> + Send>;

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
    let pid = child.id();
    if let Ok(mut slot) = inner.pid.lock() {
        *slot = pid;
    }
    inner.gone.send_replace(false);
    let held = inner.held.lock().ok().and_then(|mut held| held.take());
    let held = held.zip(pid).map(|(hold, pid)| hold(pid));
    {
        let inner = Arc::clone(inner);
        tokio::spawn(async move {
            let _held_until_the_child_is_reaped = held;
            let mut asked = false;
            loop {
                tokio::select! {
                    biased;
                    status = child.wait() => {
                        // Invariant: an exited kernel reads shut down before anyone hears of it, and
                        // its cell is taken so no other failure can answer it while stderr drains.
                        let unexpected = inner.state() != Lifecycle::Shutdown;
                        inner.set_state(Lifecycle::Shutdown);
                        let cell = unexpected.then(|| inner.take_active()).flatten();
                        if let Ok(mut pid) = inner.pid.lock() {
                            *pid = None;
                        }
                        let signal = (status.as_ref().ok())
                            .and_then(std::os::unix::process::ExitStatusExt::signal);
                        if let Ok(mut slot) = inner.exit_signal.lock() {
                            *slot = signal;
                        }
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
                            let why = inner.why_ended();
                            if let Some(cell) = cell {
                                let _ = cell.send(Err(ExecuteError::Failed(format!(
                                    "Kernel exited unexpectedly: {why}. stderr tail:\n{}",
                                    inner.stderr_tail()
                                ))));
                            }
                            inner.cleanup_resources();
                            let end = KernelEnd::Stopped(why);
                            inner.on_host(move |host| {
                                host.closing(&end);
                                host.retire(&end);
                            }).await;
                        }
                        break;
                    }
                    // A dropped sender asks too: nobody is left to run a cell.
                    _asked = kill_rx.recv(), if !asked => {
                        asked = true;
                        if let Some(pid) = pid {
                            inner.on_host(move |host| host.end_tree(pid)).await;
                        }
                        let _already_gone = child.start_kill();
                    }
                }
            }
            inner.gone.send_replace(true);
        });
    }
    ChildTasks {
        kill_tx,
        stderr: stderr_task,
    }
}

impl Inner {
    /// Why a kernel nobody asked to go is gone.
    pub(crate) fn why_ended(&self) -> String {
        let deaf = self.deaf.lock().ok().and_then(|deaf| deaf.clone());
        let killed = self
            .exit_signal
            .lock()
            .is_ok_and(|signal| *signal == Some(9));
        deaf.unwrap_or_else(|| if killed { KILLED } else { CRASHED }.to_owned())
    }

    /// A kernel with a channel closed can no longer be asked or heard, so it ends as one that
    /// exited: its cell fails, its host side is let go, and the next cell starts another.
    async fn deaf(&self, channel: &str, kill: &Kill) {
        let mut gone = self.gone.subscribe();
        let exits = tokio::time::timeout(EXIT_GRACE, gone.wait_for(|gone| *gone)).await;
        if exits.is_ok() || self.state() == Lifecycle::Shutdown {
            return;
        }
        let why = format!("its {channel} channel closed, so Yi ended it");
        self.diagnostic(&why);
        if let Ok(mut deaf) = self.deaf.lock() {
            *deaf = Some(why);
        }
        if let Some(kill) = kill.upgrade() {
            let _already_ended = kill.send(());
        }
    }

    /// Invariant: letting the host's side go can wait seconds on a program's end, so never here.
    async fn on_host(&self, work: impl FnOnce(&dyn HostHandlers) + Send + 'static) {
        if let Some(host) = self.host.clone() {
            let _panicked = tokio::task::spawn_blocking(move || work(&*host)).await;
        }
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
    kill: Kill,
) -> tokio::task::JoinHandle<()> {
    let inner = Arc::clone(inner);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                outbound = control_rx.recv() => {
                    let Some(frames) = outbound else { break };
                    if let Some(message) = zmq_message(frames)
                        && control.send(message).await.is_err() {
                            inner.deaf("control", &kill).await;
                            break;
                        }
                }
                incoming = control.recv() => {
                    let Ok(message) = incoming else {
                        inner.deaf("control", &kill).await;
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
    kill: Kill,
) -> tokio::task::JoinHandle<()> {
    let inner = Arc::clone(inner);
    // A receive waits for ever on a connection the other side closed; only this says it did.
    let mut events = iopub.monitor();
    let mut look = tokio::time::interval(CHANNEL_LOOK);
    tokio::spawn(async move {
        loop {
            let incoming = tokio::select! {
                incoming = iopub.recv() => incoming.ok(),
                _ = look.tick() => {
                    match events.try_recv() {
                        Ok(zeromq::SocketEvent::Disconnected(_)) => None,
                        _ => continue,
                    }
                }
            };
            let Some(message) = incoming else {
                inner.deaf("output", &kill).await;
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
    kill: Kill,
) -> tokio::task::JoinHandle<()> {
    let inner = Arc::clone(inner);
    tokio::spawn(async move {
        loop {
            tokio::select! {
                outbound = shell_rx.recv() => {
                    let Some(frames) = outbound else { break };
                    if let Some(message) = zmq_message(frames)
                        && shell.send(message).await.is_err() {
                            inner.deaf("shell", &kill).await;
                            break;
                        }
                }
                incoming = shell.recv() => {
                    let Ok(message) = incoming else {
                        inner.deaf("shell", &kill).await;
                        break;
                    };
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
