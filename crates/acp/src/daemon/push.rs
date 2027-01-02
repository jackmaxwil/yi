//! Telling a paired phone a session waits: the daemon notes the turn, and posts to each
//! registered device when the session is still unseen at the deadline.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;
use yi_types::acp_method::AcpSeenParams;
use yi_types::pairing::{PushHandle, PushKind, PushMessage};

use super::client::Origin;
use super::{ClientId, Input, Supervisor, error_frame, result_frame};
use crate::pair;

/// Long enough for a client in front to send `_yi/seen`, or for an ask answered at the host to
/// resume its run; short enough that a person away hears of it within the minute.
pub(super) const PUSH_DELAY: Duration = Duration::from_secs(20);
const GATEWAY_MAX: usize = 512;
const TOKEN_MAX: usize = 512;
const ENVIRONMENT_MAX: usize = 32;

/// One device's posts: at most one in flight, a count of those dropped behind it, and the last.
#[derive(Default)]
struct Device {
    busy: bool,
    dropped: u64,
    last: Option<String>,
}

type Devices = Arc<Mutex<BTreeMap<String, Device>>>;

#[derive(Default)]
pub(crate) struct Pushes {
    /// Each session with a post due: the kind it turned to last, and the number of its timer.
    armed: HashMap<String, (PushKind, u64)>,
    next: u64,
    devices: Devices,
}

impl Pushes {
    /// `yi daemon status` rows, one per device a post was tried for; a paired device reads its own.
    pub(super) fn rows(&self, origin: &Origin) -> Vec<String> {
        let devices = self.devices.lock().unwrap_or_else(PoisonError::into_inner);
        let shown = devices.iter().filter(|(name, _)| match origin {
            Origin::Local => true,
            Origin::Peer(me) => *name == me,
        });
        let row = |(name, device): (&String, &Device)| {
            let last = device.last.as_deref().unwrap_or("a post is in flight");
            match device.dropped {
                0 => format!("push: {name}: {last}"),
                dropped => format!("push: {name}: {last}; {dropped} dropped behind one in flight"),
            }
        };
        shown.map(row).collect()
    }
}

/// What a worker frame does to a session's due post.
pub(super) enum Turn {
    Arm(PushKind),
    Disarm,
    Keep,
}

/// `prior` is the session's state before the frame; a run that resumes is no longer waiting.
pub(super) fn turned(prior: Option<&str>, frame: &Value) -> Turn {
    let update = frame.pointer("/params/update");
    let update = update.filter(|update| {
        update.get("sessionUpdate").and_then(Value::as_str) == Some("state_update")
    });
    let Some(update) = update else {
        return Turn::Keep;
    };
    match (prior, update.get("state").and_then(Value::as_str)) {
        (_, Some("requires_action")) => Turn::Arm(PushKind::Ask),
        (_, Some("running")) => Turn::Disarm,
        (Some("running"), Some("idle")) => match update.get("stopReason").and_then(Value::as_str) {
            Some("_yi/error") => Turn::Arm(PushKind::Failed),
            // A person stopped it, so a person already knows.
            Some("cancelled") => Turn::Keep,
            _ => Turn::Arm(PushKind::Done),
        },
        _ => Turn::Keep,
    }
}

/// Invariant: the token never crosses a network in the clear, so plain http names this machine.
fn gateway(url: &str) -> Result<(), String> {
    let refused = || {
        Err(format!(
            "a push gateway is an https:// URL of at most {GATEWAY_MAX} bytes, or http:// on this machine"
        ))
    };
    if url.len() > GATEWAY_MAX || !url.bytes().all(|byte| byte.is_ascii_graphic()) {
        return refused();
    }
    if url
        .strip_prefix("https://")
        .is_some_and(|rest| !rest.is_empty())
    {
        return Ok(());
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return refused();
    };
    let authority = rest.split('/').next().unwrap_or_default();
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => host,
        _ => authority,
    };
    let disguised = authority.contains(['@', '\\', '?', '#']);
    match host {
        "127.0.0.1" | "localhost" | "[::1]" if !disguised => Ok(()),
        _ => refused(),
    }
}

/// The handle as stored: bounded, and without keys the host does not read, so a device cannot
/// grow the file.
fn registered(frame: &Value) -> Result<PushHandle, String> {
    let params = crate::method::params_of(frame).clone();
    let handle: PushHandle = serde_json::from_value(params).map_err(|error| {
        format!("_yi/push_register takes a gateway, a token and an environment: {error}")
    })?;
    gateway(&handle.gateway)?;
    let printable = |text: &str, max: usize| {
        !text.is_empty() && text.len() <= max && text.bytes().all(|byte| byte.is_ascii_graphic())
    };
    if !printable(&handle.token, TOKEN_MAX) {
        return Err(format!(
            "a push token is 1 to {TOKEN_MAX} printable ASCII characters"
        ));
    }
    if !printable(&handle.environment, ENVIRONMENT_MAX) {
        return Err(format!(
            "a push environment is 1 to {ENVIRONMENT_MAX} printable ASCII characters"
        ));
    }
    Ok(PushHandle {
        extra: BTreeMap::new(),
        ..handle
    })
}

/// Takes the device's one slot, or counts the post as dropped behind the one in flight.
fn claim(devices: &Devices, device: &str) -> bool {
    let mut devices = devices.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = devices.entry(device.to_owned()).or_default();
    if entry.busy {
        entry.dropped = entry.dropped.saturating_add(1);
        return false;
    }
    entry.busy = true;
    true
}

fn post(devices: &Devices, device: String, gateway: &str, message: &PushMessage) {
    let posted = serde_json::to_string(message)
        .map_err(|error| error.to_string())
        .and_then(|body| yi_runtime::push::post(gateway, &body));
    let said = match posted {
        Ok(()) => "the last post was delivered".to_owned(),
        Err(why) => {
            eprintln!("push: {device} at {gateway}: {why}");
            format!("the last post, to {gateway}, failed: {why}")
        }
    };
    let mut devices = devices.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = devices.entry(device).or_default();
    (entry.busy, entry.last) = (false, Some(said));
}

impl Supervisor {
    /// `_yi/seen`: the client is looking, so the unseen count goes, and with it any due post.
    pub(super) fn mark_seen(&mut self, client: ClientId, id: Option<Value>, frame: &Value) {
        let Some(id) = id else { return };
        let asked: AcpSeenParams = crate::method::parse(crate::method::params_of(frame));
        let _adopted = self.ensure_session(frame);
        match self.sessions.get_mut(&asked.session_id) {
            Some(entry) => {
                entry.unseen = 0;
                self.persist();
                self.send_client(client, result_frame(id, crate::method::empty()));
            }
            None => self.send_client(client, error_frame(id, -32602, "unknown sessionId")),
        }
    }

    /// A second turn inside the delay rides the first one's timer, so it is still one post.
    pub(super) fn arm_push(&mut self, session_id: &str, turn: Turn) {
        let kind = match turn {
            Turn::Arm(kind) => kind,
            Turn::Disarm => return drop(self.pushes.armed.remove(session_id)),
            Turn::Keep => return,
        };
        if let Some((armed, _)) = self.pushes.armed.get_mut(session_id) {
            *armed = kind;
            return;
        }
        let number = self.pushes.next;
        self.pushes.next = number.wrapping_add(1);
        (self.pushes.armed).insert(session_id.to_owned(), (kind, number));
        let (input, session) = (self.input.clone(), session_id.to_owned());
        // Invariant: the deadline is read now, at the turn, not when the task is first polled.
        let due = tokio::time::Instant::now() + PUSH_DELAY;
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        drop(runtime.spawn(async move {
            tokio::time::sleep_until(due).await;
            let _ = input.send(Input::PushDue(session, number));
        }));
    }

    /// The delay passed: one post to each paired device, each on its own blocking thread.
    pub(super) fn push_due(&mut self, session_id: String, number: u64) {
        let Some((kind, armed)) = self.pushes.armed.remove(&session_id) else {
            return;
        };
        if armed != number {
            self.pushes.armed.insert(session_id, (kind, armed));
            return;
        }
        // Invariant: "nobody has seen it" is the unseen count, which `_yi/seen` clears, and no
        // client attached at the deadline: one that attached since may not have cleared it.
        let entry = self.sessions.get(&session_id);
        if entry.is_none_or(|entry| entry.unseen == 0 || !entry.attached.is_empty()) {
            return;
        }
        let name = entry.and_then(|entry| entry.name.clone());
        let (home, devices) = (self.options.home.clone(), Arc::clone(&self.pushes.devices));
        tokio::spawn(async move {
            let host = pair::hello().await.name;
            let registered = pair::pushes(&home).devices.into_iter();
            let paired = match pair::paired(&home) {
                Ok(list) => list.clients,
                Err(why) => {
                    let said = format!("no post, the paired list is unreadable: {why}");
                    let mut devices = devices.lock().unwrap_or_else(PoisonError::into_inner);
                    for (device, _) in registered {
                        devices.entry(device).or_default().last = Some(said.clone());
                    }
                    return;
                }
            };
            for (device, handle) in registered.filter(|(device, _)| paired.contains_key(device)) {
                if !claim(&devices, &device) {
                    continue;
                }
                let message = PushMessage {
                    token: handle.token,
                    environment: handle.environment,
                    host: host.clone(),
                    session_id: session_id.clone(),
                    session_name: name.clone(),
                    kind: kind.clone(),
                };
                let devices = Arc::clone(&devices);
                drop(tokio::task::spawn_blocking(move || {
                    post(&devices, device, &handle.gateway, &message);
                }));
            }
        });
    }

    /// Run inside `_yi/unpair`, so the daemon is the one writer of `push.json`.
    pub(super) fn forget_push(&self, device: &str) {
        let mut list = pair::pushes(&self.options.home);
        if list.devices.remove(device).is_some()
            && let Err(why) = pair::save_pushes(&self.options.home, &list)
        {
            eprintln!("push: {why}");
        }
    }

    /// `_yi/push_register` and `_yi/push_forget`: a paired device's own entry, under its name.
    pub(super) fn push_request(
        &mut self,
        client: ClientId,
        id: Option<Value>,
        method: &str,
        frame: &Value,
    ) {
        let Some(id) = id else { return };
        let device = match self.origins.get(&client) {
            Some(Origin::Peer(device)) => device.clone(),
            Some(Origin::Local) => {
                let why = format!(
                    "{method} is for a paired device; a client of this host's own socket sees the session itself"
                );
                return self.send_client(client, error_frame(id, -32002, &why));
            }
            None => {
                let why = format!("{method} is refused: the daemon holds no record of this client");
                return self.send_client(client, error_frame(id, -32002, &why));
            }
        };
        let home = self.options.home.clone();
        let mut list = pair::pushes(&home);
        if method == "_yi/push_forget" {
            list.devices.remove(&device);
        } else if !pair::paired(&home).is_ok_and(|list| list.clients.contains_key(&device)) {
            let why = format!("{device} is no longer paired with this host, so it cannot register");
            return self.send_client(client, error_frame(id, -32002, &why));
        } else {
            match registered(frame) {
                Ok(handle) => drop(list.devices.insert(device, handle)),
                Err(why) => return self.send_client(client, error_frame(id, -32602, &why)),
            }
        }
        let line = match pair::save_pushes(&home, &list) {
            Ok(()) => result_frame(id, crate::method::empty()),
            Err(why) => error_frame(id, -32603, &why),
        };
        self.send_client(client, line);
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc as std_mpsc;

    use serde_json::json;
    use tokio::sync::mpsc;
    use yi_types::pairing::{NoiseKey, PairedClient, PairedClients, PushDevices};

    use super::super::SessionEntry;
    use super::super::tests::supervisor_with_rows;
    use super::*;

    type Fallible<T> = Result<T, Box<dyn std::error::Error>>;

    /// A gateway on this machine: each request's body arrives on the channel, answered 200.
    fn gateway() -> Fallible<(String, std_mpsc::Receiver<String>)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/v1/push", listener.local_addr()?);
        let (said, bodies) = std_mpsc::channel();
        crate::threads::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream);
                let mut length = 0;
                let mut header = String::new();
                while reader.read_line(&mut header).unwrap_or(0) > 2 {
                    let lower = header.to_ascii_lowercase();
                    if let Some(value) = lower.strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap_or(0);
                    }
                    header.clear();
                }
                let mut body = vec![0; length];
                let _ = reader.read_exact(&mut body);
                let ok = b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                let _ = reader.get_mut().write_all(ok);
                if said
                    .send(String::from_utf8_lossy(&body).into_owned())
                    .is_err()
                {
                    break;
                }
            }
        });
        Ok((url, bodies))
    }

    /// A home that paired `paired` and holds a push handle at `gateway` for each of `registered`.
    fn home(test: &str, paired: &[&str], registered: &[&str], gateway: &str) -> Fallible<PathBuf> {
        let home = std::env::temp_dir().join(format!("yi-push-{test}-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".yi"))?;
        let client = || PairedClient {
            key: NoiseKey([7; 32]),
            paired_ms: 1,
            extra: BTreeMap::new(),
        };
        let clients = paired.iter().map(|name| ((*name).to_owned(), client()));
        let list = PairedClients {
            version: 1,
            clients: clients.collect(),
            extra: BTreeMap::new(),
        };
        std::fs::write(home.join(".yi/paired.json"), serde_json::to_string(&list)?)?;
        let handle = |name: &str| PushHandle {
            gateway: gateway.to_owned(),
            token: format!("t-{name}"),
            environment: "sandbox".to_owned(),
            extra: BTreeMap::new(),
        };
        let devices = registered
            .iter()
            .map(|name| ((*name).to_owned(), handle(name)));
        let pushes = PushDevices {
            version: 1,
            devices: devices.collect(),
            extra: BTreeMap::new(),
        };
        pair::save_pushes(&home, &pushes)?;
        Ok(home)
    }

    /// A supervisor over `home` with its rows running and nobody attached; timers land on the
    /// returned channel.
    fn supervisor(home: &Path) -> (Supervisor, mpsc::UnboundedReceiver<Input>) {
        let mut supervisor = supervisor_with_rows();
        supervisor.options.home = home.to_path_buf();
        let mut spare = SessionEntry::new("/repo".to_owned(), None);
        spare.last_state = Some("running".to_owned());
        supervisor.sessions.insert("spare".to_owned(), spare);
        for entry in supervisor.sessions.values_mut() {
            entry.attached.clear();
        }
        let (input, timers) = mpsc::unbounded_channel();
        supervisor.input = input;
        (supervisor, timers)
    }

    fn state(supervisor: &mut Supervisor, session: &str, state: &str, stop: Option<&str>) {
        let mut update = json!({"sessionUpdate": "state_update", "state": state});
        if let Some(stop) = stop {
            update["stopReason"] = json!(stop);
        }
        let params = json!({"sessionId": session, "update": update});
        let frame = json!({"jsonrpc": "2.0", "method": "session/update", "params": params});
        let line = frame.to_string();
        supervisor.handle_worker_line("/repo".to_owned(), frame, line);
    }

    /// Steps every timer that has fired by now.
    async fn fire(supervisor: &mut Supervisor, timers: &mut mpsc::UnboundedReceiver<Input>) {
        tokio::task::yield_now().await;
        while let Ok(due) = timers.try_recv() {
            supervisor.step(due).await;
        }
    }

    /// The bodies the gateway receives until `wait` passes with nothing more.
    async fn bodies(heard: std_mpsc::Receiver<String>, wait: Duration) -> Fallible<Vec<String>> {
        let heard = tokio::task::spawn_blocking(move || {
            std::iter::from_fn(|| heard.recv_timeout(wait).ok()).collect()
        });
        Ok(heard.await?)
    }

    fn status(client: ClientId) -> Value {
        json!({"jsonrpc": "2.0", "id": client, "method": "_yi/relay_status"})
    }

    /// Dies when a second ask inside the delay posts again or pushes the post back, or when
    /// the body drops the session's name or carries anything past the six fields.
    #[tokio::test(start_paused = true)]
    async fn turns_inside_the_delay_are_one_post_carrying_the_sessions_name() -> Fallible<()> {
        let (url, heard) = gateway()?;
        let home = home("one", &["phone"], &["phone"], &url)?;
        let (mut supervisor, mut timers) = supervisor(&home);
        if let Some(entry) = supervisor.sessions.get_mut("loose") {
            entry.name = Some("fix-login".to_owned());
        }
        state(&mut supervisor, "loose", "requires_action", None);
        tokio::time::advance(Duration::from_secs(5)).await;
        state(&mut supervisor, "loose", "requires_action", None);
        tokio::time::advance(PUSH_DELAY.saturating_sub(Duration::from_secs(5))).await;
        fire(&mut supervisor, &mut timers).await;
        let host = pair::hello().await.name;
        let bodies = bodies(heard, Duration::from_secs(3)).await?;
        let body = format!(
            r#"{{"token":"t-phone","environment":"sandbox","host":"{host}","sessionId":"loose","sessionName":"fix-login","kind":"ask"}}"#
        );
        assert_eq!(bodies, [body]);
        let _ = std::fs::remove_dir_all(&home);
        Ok(())
    }

    /// Dies when a session a client marked seen inside the delay is still pushed.
    #[tokio::test(start_paused = true)]
    async fn a_session_seen_at_second_nineteen_is_not_pushed() -> Fallible<()> {
        let (url, heard) = gateway()?;
        let home = home("seen", &["phone"], &["phone"], &url)?;
        let (mut supervisor, mut timers) = supervisor(&home);
        state(&mut supervisor, "pinned", "idle", Some("end_turn"));
        tokio::time::advance(Duration::from_secs(19)).await;
        let params = json!({"sessionId": "pinned"});
        let seen = json!({"jsonrpc": "2.0", "id": 1, "method": "_yi/seen", "params": params});
        supervisor.origins.insert(7, Origin::Local);
        supervisor.handle_client_line(7, seen).await;
        tokio::time::advance(Duration::from_secs(1)).await;
        fire(&mut supervisor, &mut timers).await;
        state(&mut supervisor, "loose", "idle", Some("_yi/error"));
        tokio::time::advance(PUSH_DELAY).await;
        fire(&mut supervisor, &mut timers).await;
        let bodies = bodies(heard, Duration::from_secs(3)).await?;
        assert_eq!(bodies.len(), 1, "{bodies:?}");
        let only = bodies.first().map(String::as_str).unwrap_or_default();
        assert!(only.contains(r#""sessionId":"loose""#), "{only}");
        assert!(only.contains(r#""kind":"failed""#), "{only}");
        let _ = std::fs::remove_dir_all(&home);
        Ok(())
    }

    /// Dies when a run that finishes under an attached client, or an ask answered at second two,
    /// is still pushed: the reviewer's two probes, beside a session nobody watched.
    #[tokio::test(start_paused = true)]
    async fn a_watched_or_answered_session_is_not_pushed() -> Fallible<()> {
        let (url, heard) = gateway()?;
        let home = home("watched", &["phone"], &["phone"], &url)?;
        let (mut supervisor, mut timers) = supervisor(&home);
        if let Some(entry) = supervisor.sessions.get_mut("pinned") {
            entry.attached.insert(7);
        }
        state(&mut supervisor, "pinned", "idle", Some("end_turn"));
        state(&mut supervisor, "loose", "requires_action", None);
        tokio::time::advance(Duration::from_secs(2)).await;
        state(&mut supervisor, "loose", "running", None);
        state(&mut supervisor, "spare", "idle", Some("end_turn"));
        tokio::time::advance(PUSH_DELAY).await;
        fire(&mut supervisor, &mut timers).await;
        let bodies = bodies(heard, Duration::from_secs(3)).await?;
        assert_eq!(bodies.len(), 1, "{bodies:?}");
        let only = bodies.first().map(String::as_str).unwrap_or_default();
        assert!(only.contains(r#""sessionId":"spare""#), "{only}");
        let _ = std::fs::remove_dir_all(&home);
        Ok(())
    }

    /// Dies when a post goes out while a client is attached at the deadline, though the unseen
    /// count is still above zero: someone is watching the session at the Mac.
    #[tokio::test(start_paused = true)]
    async fn a_session_with_a_client_attached_is_not_pushed_though_unseen() -> Fallible<()> {
        let (url, heard) = gateway()?;
        let home = home("attached", &["phone"], &["phone"], &url)?;
        let (mut supervisor, mut timers) = supervisor(&home);
        state(&mut supervisor, "pinned", "idle", Some("end_turn"));
        state(&mut supervisor, "spare", "idle", Some("end_turn"));
        if let Some(entry) = supervisor.sessions.get_mut("pinned") {
            entry.unseen = 2;
            entry.attached.insert(7);
        }
        tokio::time::advance(PUSH_DELAY).await;
        fire(&mut supervisor, &mut timers).await;
        let bodies = bodies(heard, Duration::from_secs(3)).await?;
        assert_eq!(bodies.len(), 1, "{bodies:?}");
        let only = bodies.first().map(String::as_str).unwrap_or_default();
        assert!(only.contains(r#""sessionId":"spare""#), "{only}");
        let _ = std::fs::remove_dir_all(&home);
        Ok(())
    }

    /// Dies when a device no longer paired is still told: the daemon's `_yi/unpair` drops its
    /// handle, and a handle left for a name `paired.json` lacks is skipped at the post.
    #[tokio::test(start_paused = true)]
    async fn an_unpaired_device_gets_no_post() -> Fallible<()> {
        let (url, heard) = gateway()?;
        let registered = ["phone", "tablet", "ghost"];
        let home = home("unpaired", &["phone", "tablet"], &registered, &url)?;
        let (mut supervisor, mut timers) = supervisor(&home);
        assert!(pair::unpair(&home, "phone")?);
        let params = json!({"name": "phone"});
        let unpair = json!({"jsonrpc": "2.0", "id": 1, "method": "_yi/unpair", "params": params});
        supervisor.origins.insert(1, Origin::Local);
        supervisor.handle_client_line(1, unpair).await;
        assert!(!pair::pushes(&home).devices.contains_key("phone"));
        state(&mut supervisor, "loose", "requires_action", None);
        tokio::time::advance(PUSH_DELAY).await;
        fire(&mut supervisor, &mut timers).await;
        let bodies = bodies(heard, Duration::from_secs(3)).await?;
        assert_eq!(bodies.len(), 1, "{bodies:?}");
        let only = bodies.first().map(String::as_str).unwrap_or_default();
        assert!(only.contains(r#""token":"t-tablet""#), "{only}");
        let _ = std::fs::remove_dir_all(&home);
        Ok(())
    }

    /// Dies when a gateway that accepts and never answers holds a daemon frame, or when a second
    /// post to that device starts behind the first: status answers, counts the drop, then fails.
    #[tokio::test(start_paused = true)]
    async fn a_silent_gateway_never_holds_the_daemon_and_one_post_is_in_flight() -> Fallible<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/v1/push", listener.local_addr()?);
        let (held, holding) = std_mpsc::channel();
        let (release, released) = std_mpsc::channel::<()>();
        crate::threads::spawn(move || {
            let stream = listener.accept();
            let _ = held.send(());
            let _ = released.recv();
            drop((stream, listener));
        });
        let home = home("silent", &["phone"], &["phone"], &url)?;
        let (mut supervisor, mut timers) = supervisor(&home);
        let (sink, mut told) = mpsc::channel(8);
        supervisor.clients.insert(8, sink);
        state(&mut supervisor, "loose", "idle", Some("end_turn"));
        tokio::time::advance(PUSH_DELAY).await;
        fire(&mut supervisor, &mut timers).await;
        let wait = Duration::from_secs(10);
        tokio::task::spawn_blocking(move || holding.recv_timeout(wait)).await??;
        state(&mut supervisor, "pinned", "idle", Some("end_turn"));
        tokio::time::advance(PUSH_DELAY).await;
        fire(&mut supervisor, &mut timers).await;
        let devices = Arc::clone(&supervisor.pushes.devices);
        let dropped = tokio::task::spawn_blocking(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            let counted = || {
                devices
                    .lock()
                    .map(|all| all.values().any(|d| d.dropped > 0))
            };
            while !counted().unwrap_or(false) {
                if std::time::Instant::now() > deadline {
                    return false;
                }
                std::thread::yield_now();
            }
            true
        });
        assert!(dropped.await?, "the second post was never counted");
        supervisor.handle_client_line(8, status(8)).await;
        let answered = told.try_recv()?;
        let busy = "push: phone: a post is in flight; 1 dropped behind one in flight";
        assert!(answered.contains(busy), "{answered}");
        release.send(())?;
        let devices = Arc::clone(&supervisor.pushes.devices);
        let failed = tokio::task::spawn_blocking(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            let done = || devices.lock().map(|all| all.values().all(|d| !d.busy));
            while !done().unwrap_or(false) {
                if std::time::Instant::now() > deadline {
                    return false;
                }
                std::thread::yield_now();
            }
            true
        });
        assert!(failed.await?, "the hung post never ended");
        supervisor.handle_client_line(8, status(8)).await;
        let answered = told.try_recv()?;
        let row = format!("push: phone: the last post, to {url}, failed");
        assert!(answered.contains(&row), "{answered}");
        let _ = std::fs::remove_dir_all(&home);
        Ok(())
    }

    /// Dies when an unreadable `paired.json` silences a due post with no row saying why.
    #[tokio::test(start_paused = true)]
    async fn an_unreadable_pin_list_posts_nothing_and_its_row_says_why() -> Fallible<()> {
        let (url, heard) = gateway()?;
        let home = home("unreadable", &["phone"], &["phone"], &url)?;
        std::fs::write(
            home.join(".yi/paired.json"),
            "{\"version\": 1, \"clients\": {",
        )?;
        let (mut supervisor, mut timers) = supervisor(&home);
        let (near, mut near_told) = mpsc::channel(8);
        supervisor.clients.insert(8, near);
        supervisor.origins.insert(8, Origin::Local);
        state(&mut supervisor, "loose", "idle", Some("end_turn"));
        tokio::time::advance(PUSH_DELAY).await;
        fire(&mut supervisor, &mut timers).await;
        assert!(bodies(heard, Duration::from_secs(3)).await?.is_empty());
        supervisor.handle_client_line(8, status(8)).await;
        let row = near_told.try_recv()?;
        assert!(
            row.contains("push: phone: no post, the paired list is unreadable: "),
            "{row}"
        );
        let _ = std::fs::remove_dir_all(&home);
        Ok(())
    }

    /// Dies when a paired device asking for the host's status reads another device's row.
    #[tokio::test(start_paused = true)]
    async fn a_paired_device_reads_only_its_own_push_row() -> Fallible<()> {
        let (url, heard) = gateway()?;
        let home = home("rows", &["phone", "tablet"], &["phone", "tablet"], &url)?;
        let (mut supervisor, mut timers) = supervisor(&home);
        let (far, mut far_told) = mpsc::channel(8);
        let (near, mut near_told) = mpsc::channel(8);
        supervisor.clients.extend([(7, far), (8, near)]);
        supervisor
            .origins
            .insert(7, Origin::Peer("phone".to_owned()));
        supervisor.origins.insert(8, Origin::Local);
        state(&mut supervisor, "loose", "idle", Some("end_turn"));
        tokio::time::advance(PUSH_DELAY).await;
        fire(&mut supervisor, &mut timers).await;
        assert_eq!(bodies(heard, Duration::from_secs(3)).await?.len(), 2);
        supervisor.handle_client_line(8, status(8)).await;
        let host = near_told.try_recv()?;
        assert!(
            host.contains("push: phone: the last post was delivered"),
            "{host}"
        );
        assert!(
            host.contains("push: tablet: the last post was delivered"),
            "{host}"
        );
        supervisor.handle_client_line(7, status(7)).await;
        let phone = far_told.try_recv()?;
        assert!(phone.contains("push: phone:"), "{phone}");
        assert!(!phone.contains("tablet"), "{phone}");
        let _ = std::fs::remove_dir_all(&home);
        Ok(())
    }

    /// Dies when a local or unrecorded client registers, a device names a plain-text gateway elsewhere,
    /// its extra keys are kept, or a device `yi daemon unpair` dropped registers before it is cut.
    #[tokio::test]
    async fn only_a_paired_device_registers_and_only_a_safe_gateway() -> Fallible<()> {
        let home = home("register", &["phone"], &[], "")?;
        let (mut supervisor, _timers) = supervisor(&home);
        let (far, mut far_told) = mpsc::channel(8);
        let (near, mut near_told) = mpsc::channel(8);
        supervisor.clients.extend([(7, far), (8, near)]);
        supervisor
            .origins
            .insert(7, Origin::Peer("phone".to_owned()));
        supervisor.origins.insert(8, Origin::Local);
        let register = |gateway: &str| {
            let params =
                json!({"gateway": gateway, "token": "abc", "environment": "sandbox", "note": "x"});
            json!({"jsonrpc": "2.0", "id": 1, "method": "_yi/push_register", "params": params})
        };
        let safe = "https://push.example/v1/push";
        supervisor.handle_client_line(8, register(safe)).await;
        let refused = near_told.try_recv()?;
        assert!(refused.contains("is for a paired device"), "{refused}");
        let (stranger, mut stranger_told) = mpsc::channel(8);
        supervisor.clients.insert(9, stranger);
        supervisor.handle_client_line(9, register(safe)).await;
        let refused = stranger_told.try_recv()?;
        assert!(
            refused.contains("holds no record of this client"),
            "{refused}"
        );
        for unsafe_gateway in [
            "http://192.0.2.5/v1/push",
            "http://127.0.0.1:80@evil.example/",
            "ftp://push.example/",
        ] {
            supervisor
                .handle_client_line(7, register(unsafe_gateway))
                .await;
            let refused = far_told.try_recv()?;
            let said = "a push gateway is an https:// URL";
            assert!(refused.contains(said), "{unsafe_gateway}: {refused}");
        }
        assert!(pair::pushes(&home).devices.is_empty());
        supervisor.handle_client_line(7, register(safe)).await;
        let taken = far_told.try_recv()?;
        assert!(taken.contains(r#""result""#), "{taken}");
        let stored = pair::pushes(&home);
        let phone = stored.devices.get("phone").ok_or("no phone handle")?;
        assert_eq!(phone.gateway, safe);
        assert!(phone.extra.is_empty(), "{:?}", phone.extra);
        let forget = json!({"jsonrpc": "2.0", "id": 2, "method": "_yi/push_forget"});
        supervisor.handle_client_line(7, forget).await;
        assert!(far_told.try_recv()?.contains(r#""result""#));
        assert!(pair::pushes(&home).devices.is_empty());
        assert!(pair::unpair(&home, "phone")?);
        supervisor.handle_client_line(7, register(safe)).await;
        let refused = far_told.try_recv()?;
        assert!(refused.contains("phone is no longer paired"), "{refused}");
        assert!(pair::pushes(&home).devices.is_empty());
        let _ = std::fs::remove_dir_all(&home);
        Ok(())
    }
}
