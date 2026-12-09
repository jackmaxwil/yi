//! Telling a paired phone a session waits: the daemon notes the turn, and posts to each
//! registered device when no client has marked the session seen within the delay.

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

#[derive(Default)]
pub(crate) struct Pushes {
    /// Each session with a post due: the kind it turned to last, and the number of its timer.
    armed: HashMap<String, (PushKind, u64)>,
    next: u64,
    row: Arc<Mutex<Option<String>>>,
}

impl Pushes {
    /// The `yi daemon status` row: how the last post went, once there was one.
    pub(super) fn row(&self) -> Option<String> {
        self.row
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// What a worker frame turns a session to; `prior` is its state before the frame.
pub(super) fn turned(prior: Option<&str>, frame: &Value) -> Option<PushKind> {
    let update = frame.pointer("/params/update")?;
    if update.get("sessionUpdate").and_then(Value::as_str) != Some("state_update") {
        return None;
    }
    match (prior, update.get("state").and_then(Value::as_str)?) {
        (_, "requires_action") => Some(PushKind::Ask),
        (Some("running"), "idle") => match update.get("stopReason").and_then(Value::as_str) {
            Some("_yi/error") => Some(PushKind::Failed),
            // A person stopped it, so a person already knows.
            Some("cancelled") => None,
            _ => Some(PushKind::Done),
        },
        _ => None,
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

impl Supervisor {
    /// `_yi/seen`: the client is looking, so the session's unseen count and any due post go.
    pub(super) fn mark_seen(&mut self, client: ClientId, id: Option<Value>, frame: &Value) {
        let Some(id) = id else { return };
        let asked: AcpSeenParams = crate::method::parse(crate::method::params_of(frame));
        let _adopted = self.ensure_session(frame);
        self.pushes.armed.remove(&asked.session_id);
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
    pub(super) fn arm_push(&mut self, session_id: &str, kind: Option<PushKind>) {
        let Some(kind) = kind else { return };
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

    /// The delay passed with no `_yi/seen`: one post to each paired device, on a blocking thread.
    pub(super) fn push_due(&mut self, session_id: String, number: u64) {
        let Some((kind, armed)) = self.pushes.armed.remove(&session_id) else {
            return;
        };
        if armed != number {
            self.pushes.armed.insert(session_id, (kind, armed));
            return;
        }
        let entry = self.sessions.get(&session_id);
        let session_name = entry.and_then(|entry| entry.name.clone());
        let (home, row) = (self.options.home.clone(), Arc::clone(&self.pushes.row));
        tokio::spawn(async move {
            let host = pair::hello().await.name;
            let paired = pair::paired(&home).clients;
            let devices = pair::pushes(&home).devices.into_iter();
            let devices = devices.filter(move |(device, _)| paired.contains_key(device));
            let posts = devices.map(move |(device, handle)| {
                let message = PushMessage {
                    token: handle.token,
                    environment: handle.environment,
                    host: host.clone(),
                    session_id: session_id.clone(),
                    session_name: session_name.clone().unwrap_or_default(),
                    kind: kind.clone(),
                };
                (device, handle.gateway, message)
            });
            let posts: Vec<_> = posts.collect();
            let _posted = tokio::task::spawn_blocking(move || {
                for (device, gateway, message) in posts {
                    let posted = serde_json::to_string(&message)
                        .map_err(|error| error.to_string())
                        .and_then(|body| yi_runtime::push::post(&gateway, &body));
                    let said = match posted {
                        Ok(()) => format!("the last post, to {device}, was delivered"),
                        Err(why) => {
                            eprintln!("push: {device} at {gateway}: {why}");
                            format!("the last post, to {device} at {gateway}, failed: {why}")
                        }
                    };
                    *row.lock().unwrap_or_else(PoisonError::into_inner) = Some(said);
                }
            })
            .await;
        });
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
        let Origin::Peer(device) = self.origin(client) else {
            let why = format!(
                "{method} is for a paired device; a client of this host's own socket sees the session itself"
            );
            return self.send_client(client, error_frame(id, -32002, &why));
        };
        let home = self.options.home.clone();
        let mut list = pair::pushes(&home);
        if method == "_yi/push_forget" {
            list.devices.remove(&device);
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

    use super::super::tests::supervisor_with_rows;
    use super::*;

    type Fallible<T> = Result<T, Box<dyn std::error::Error>>;

    /// A gateway on this machine: each request's body arrives on the channel, answered 200.
    fn gateway() -> Fallible<(String, std_mpsc::Receiver<String>)> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/v1/push", listener.local_addr()?);
        let (said, bodies) = std_mpsc::channel();
        std::thread::spawn(move || {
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

    /// A supervisor over `home` whose timers land on the returned channel.
    fn supervisor(home: &Path) -> (Supervisor, mpsc::UnboundedReceiver<Input>) {
        let mut supervisor = supervisor_with_rows();
        supervisor.options.home = home.to_path_buf();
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

    /// Dies when a second turn inside the delay posts again or pushes the post back, or when
    /// the body carries anything past the token and the four facts a gateway reads.
    #[tokio::test(start_paused = true)]
    async fn turns_inside_the_delay_are_one_post_of_exactly_six_fields() -> Fallible<()> {
        let (url, heard) = gateway()?;
        let home = home("one", &["phone"], &["phone"], &url)?;
        let (mut supervisor, mut timers) = supervisor(&home);
        if let Some(entry) = supervisor.sessions.get_mut("loose") {
            entry.name = Some("fix-login".to_owned());
        }
        state(&mut supervisor, "loose", "idle", Some("end_turn"));
        tokio::time::advance(Duration::from_secs(5)).await;
        state(&mut supervisor, "loose", "running", None);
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

    /// Dies when a device no longer paired is still told: `unpair` drops its handle, and a
    /// handle left in the file for a name `paired.json` lacks is skipped at the post.
    #[tokio::test(start_paused = true)]
    async fn an_unpaired_device_gets_no_post() -> Fallible<()> {
        let (url, heard) = gateway()?;
        let registered = ["phone", "tablet", "ghost"];
        let home = home("unpaired", &["phone", "tablet"], &registered, &url)?;
        assert!(pair::unpair(&home, "phone")?);
        assert!(!pair::pushes(&home).devices.contains_key("phone"));
        let (mut supervisor, mut timers) = supervisor(&home);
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

    /// Dies when a gateway that accepts and never answers holds a daemon frame: the status
    /// request is answered while the post hangs, and the failure becomes its row.
    #[tokio::test(start_paused = true)]
    async fn a_silent_gateway_never_holds_the_daemon() -> Fallible<()> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/v1/push", listener.local_addr()?);
        let (held, holding) = std_mpsc::channel();
        let (release, released) = std_mpsc::channel::<()>();
        std::thread::spawn(move || {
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
        let status = json!({"jsonrpc": "2.0", "id": 2, "method": "_yi/relay_status"});
        supervisor.handle_client_line(8, status.clone()).await;
        let answered = told.try_recv()?;
        assert!(answered.contains(r#""id":2"#), "{answered}");
        assert!(
            !answered.contains("push:"),
            "a hung post reported: {answered}"
        );
        release.send(())?;
        let row = Arc::clone(&supervisor.pushes.row);
        let failed = tokio::task::spawn_blocking(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while row.lock().map(|row| row.is_none()).unwrap_or(true) {
                if std::time::Instant::now() > deadline {
                    return false;
                }
                std::thread::yield_now();
            }
            true
        });
        assert!(failed.await?, "the failed post left no row");
        supervisor.handle_client_line(8, status).await;
        let answered = told.try_recv()?;
        assert!(
            answered.contains("push: the last post, to phone at"),
            "{answered}"
        );
        assert!(answered.contains("failed"), "{answered}");
        let _ = std::fs::remove_dir_all(&home);
        Ok(())
    }

    /// Dies when a client of the host's own socket can register, when a paired device can
    /// point the host's post at another machine in plain text, or when its extra keys are kept.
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
        let _ = std::fs::remove_dir_all(&home);
        Ok(())
    }
}
