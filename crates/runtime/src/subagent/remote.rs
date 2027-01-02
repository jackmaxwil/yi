//! A whole child on another host: the parent dials `ssh <dest> yi acp …` and drives that worker
//! as an ACP client, mirroring each entry it commits into a local session the family reads.

use std::collections::HashSet;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use yi_types::entry::Entry;
use yi_types::subagent::{ChildExit, FailClass};

use crate::session::AgentSession;

const STDERR_CHARS_MAX: usize = 2_000;
const PING_EVERY: Duration = Duration::from_secs(15);
const CANCEL_POLL: Duration = Duration::from_millis(200);
/// Invariant: the worker stops its turn, commands and boxes when its input closes; this is how
/// long it gets to do so before the ssh client is killed.
const EXIT_GRACE: Duration = Duration::from_secs(10);
/// An ssh destination as the person's own ssh config names it, never read as an ssh option.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Dest(String);

impl Dest {
    fn parse(text: &str) -> Result<Self, String> {
        let allowed = |c: char| c.is_ascii_alphanumeric() || "@._-:[]%".contains(c);
        if text.is_empty() || text.starts_with('-') || !text.chars().all(allowed) {
            return Err(format!(
                "rlm.run host {text:?} is not an ssh destination: give a name from ~/.ssh/config, user@machine, or \"local\""
            ));
        }
        Ok(Self(text.to_owned()))
    }
}

/// `host=`: `None` for this machine, spelled as no host or `"local"`.
pub(super) fn host_of(kwargs: &Map<String, Value>) -> Result<Option<Dest>, String> {
    match kwargs.get("host") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(local)) if local == "local" => Ok(None),
        Some(Value::String(dest)) => Dest::parse(dest).map(Some),
        Some(other) => Err(format!("rlm.run host must be a string, got {other}")),
    }
}

/// The host a spawn names, once what a child there cannot have in its first release is
/// refused by name.
pub(super) fn admits(
    kwargs: &Map<String, Value>,
    role: Option<super::reader::Role>,
    forked: bool,
) -> Result<Option<Dest>, String> {
    let Some(dest) = host_of(kwargs)? else {
        return Ok(None);
    };
    if role.is_some() {
        return Err("rlm.run host= runs a whole child, role=\"root\"; a reader, worker or supervisor runs on this machine".to_owned());
    }
    let local = [
        (
            "fork",
            "a child on another host starts from its brief, not this session's history",
        ),
        ("tree", "a Tree is a checkout on this machine"),
        (
            "carry",
            "carry copies files into a checkout on this machine",
        ),
        ("check", "a check runs against a checkout on this machine"),
        (
            "schema",
            "an answer is checked and repaired on this machine",
        ),
    ];
    let given = |key: &str| kwargs.get(key).is_some_and(|value| !value.is_null());
    match local
        .iter()
        .find(|(key, _)| given(key) && (*key != "fork" || forked))
    {
        Some((key, why)) => Err(format!("rlm.run {key}= is refused with host=: {why}")),
        None => Ok(Some(dest)),
    }
}

/// The remote launch of an admitted child; the lease and wall ride as the worker's own flags.
pub(super) fn place(
    host: &super::SubagentHost,
    dest: Option<Dest>,
    kwargs: &Map<String, Value>,
    name: &str,
    lease: &yi_types::lease::Lease,
    wall: &crate::wall::Wall,
) -> Result<Option<Placement>, String> {
    let Some(dest) = dest else {
        return Ok(None);
    };
    let cwd = host.options.cwd.to_string_lossy().into_owned();
    let mut words: Vec<String> = ["yi", "acp", "--cwd", &cwd, "--name", name]
        .map(str::to_owned)
        .to_vec();
    let mut flag = |name: &str, value: String| words.extend([format!("--{name}"), value]);
    for key in ["isolation", "model"] {
        if let Some(value) = super::optional_string(kwargs, key)? {
            flag(key, value);
        }
    }
    if let Some(tokens) = lease.tokens {
        flag("tokens", tokens.to_string());
    }
    if let Some(ends) = lease.deadline_ms {
        let ms = ends.saturating_sub(host.lease_now());
        flag("deadline", ms.div_ceil(1_000).max(1).to_string());
    }
    for glob in host.checker().scope_globs() {
        flag("scope", glob);
    }
    let shown = |paths: &[std::path::PathBuf]| -> Vec<String> {
        paths
            .iter()
            .map(|path| path.display().to_string())
            .collect()
    };
    for (name, values) in [
        ("deny-write", shown(&wall.deny_write)),
        ("deny-read", shown(&wall.deny_read)),
        ("deny-url", wall.deny_url.clone()),
    ] {
        values.into_iter().for_each(|value| flag(name, value));
    }
    let command: Vec<String> = words.iter().map(|word| yi_tools::quoted(word)).collect();
    Ok(Some(Placement {
        dest,
        command: command.join(" "),
        cwd,
    }))
}

/// The dial and the worker's launch words.
pub(crate) struct Placement {
    dest: Dest,
    command: String,
    cwd: String,
}

impl Placement {
    /// Runs the brief on the remote worker to its turn's end, its entries mirrored into
    /// `session`; an abort of `session` past `requested` cancels the remote turn.
    pub(super) async fn drive(
        self,
        session: Arc<AgentSession>,
        child: &str,
        brief: &str,
        requested: u64,
    ) -> (ChildExit, Option<String>) {
        let dest = self.dest.0.clone();
        let mut ssh = match tokio::process::Command::new("ssh")
            .arg("-T")
            .args(crate::tailnet::SSH_OPTIONS)
            .args(["--", &dest, &self.command])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(ssh) => ssh,
            Err(error) => return refused(format!("ssh to {dest} did not start: {error}")),
        };
        let said = ssh.stderr.take().map(|stderr| tokio::spawn(tail(stderr)));
        let (Some(stdin), Some(stdout)) = (ssh.stdin.take(), ssh.stdout.take()) else {
            return refused(format!("ssh to {dest} gave no pipes"));
        };
        let mut link = Link {
            stdin: Some(stdin),
            session: Arc::clone(&session),
            child: child.to_owned(),
            mirrored: HashSet::new(),
            remote: None,
            ping: tokio::time::interval(PING_EVERY),
        };
        let ended = link.run(stdout, &self.cwd, brief, requested).await;
        drop(link.stdin.take());
        if tokio::time::timeout(EXIT_GRACE, ssh.wait()).await.is_err() {
            let _gone_already_is_fine = ssh.kill().await;
        }
        let stderr = match said {
            Some(task) => task.await.unwrap_or_default(),
            None => String::new(),
        };
        match ended {
            Ended::Turn if session.abort_epoch() > requested => {
                (ChildExit::Interrupted, Some(super::INTERRUPTED.to_owned()))
            }
            Ended::Turn => super::ending::exit_of(&session),
            Ended::Refused(why) => refused(format!("{why}{}", on_stderr(&stderr))),
            Ended::Closed => (
                ChildExit::Interrupted,
                Some(format!(
                    "the link to {dest} closed before the child's turn ended{}",
                    on_stderr(&stderr)
                )),
            ),
        }
    }
}

fn refused(why: String) -> (ChildExit, Option<String>) {
    let class = FailClass::RefusedSpawn;
    (ChildExit::Failed { class }, Some(why))
}

fn on_stderr(stderr: &str) -> String {
    match stderr.trim() {
        "" => String::new(),
        said => format!("; ssh said: {said}"),
    }
}

/// The last [`STDERR_CHARS_MAX`] characters of the remote's stderr, read to its end so ssh
/// never blocks on a full pipe, with a row naming what was cut.
async fn tail(stderr: tokio::process::ChildStderr) -> String {
    let mut bytes = Vec::new();
    let _short_is_fine = BufReader::new(stderr).read_to_end(&mut bytes).await;
    let text = String::from_utf8_lossy(&bytes);
    let total = text.chars().count();
    let cut = total.saturating_sub(STDERR_CHARS_MAX);
    let kept: String = text.chars().skip(cut).collect();
    match cut {
        0 => kept,
        cut => format!(
            "[… {cut} of {total} chars cut at remote stderr cap {STDERR_CHARS_MAX}; run the same ssh command by hand to read them]\n{kept}"
        ),
    }
}

enum Ended {
    Turn,
    Refused(String),
    Closed,
}

struct Link {
    stdin: Option<tokio::process::ChildStdin>,
    session: Arc<AgentSession>,
    child: String,
    mirrored: HashSet<String>,
    remote: Option<String>,
    ping: tokio::time::Interval,
}

impl Link {
    async fn send(&mut self, frame: &Value) -> bool {
        let Some(stdin) = self.stdin.as_mut() else {
            return false;
        };
        let mut line = frame.to_string();
        line.push('\n');
        stdin.write_all(line.as_bytes()).await.is_ok() && stdin.flush().await.is_ok()
    }

    /// Invariant: the far worker ends itself once these stop, so they go out while an ask waits too.
    async fn ping(&mut self) -> bool {
        let method = yi_types::subagent::PING_METHOD;
        self.send(&json!({"jsonrpc": "2.0", "method": method}))
            .await
    }

    async fn request(&mut self, id: &str, method: &str, params: Value) -> bool {
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.send(&frame).await
    }

    async fn run(
        &mut self,
        stdout: tokio::process::ChildStdout,
        cwd: &str,
        brief: &str,
        requested: u64,
    ) -> Ended {
        let mut lines = BufReader::new(stdout).lines();
        if !self
            .request("init", "initialize", json!({"protocolVersion": 2}))
            .await
        {
            return Ended::Closed;
        }
        let (mut prompted, mut cancelled) = (false, false);
        loop {
            if !cancelled && self.session.abort_epoch() > requested {
                cancelled = true;
                let params = json!({"sessionId": self.remote});
                let frame = json!({"jsonrpc": "2.0", "method": "session/cancel", "params": params});
                if self.remote.is_none() || !self.send(&frame).await {
                    return Ended::Turn;
                }
            }
            let line = tokio::select! {
                line = lines.next_line() => line,
                _ = self.ping.tick() => match self.ping().await {
                    true => continue,
                    false => return Ended::Closed,
                },
                () = tokio::time::sleep(CANCEL_POLL) => continue,
            };
            let Ok(Some(line)) = line else {
                return Ended::Closed;
            };
            let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let id = frame.get("id").and_then(Value::as_str);
            if let (Some(id), Some(error)) = (id, frame.get("error")) {
                let said = error.get("message").and_then(Value::as_str);
                let said = said.unwrap_or("no message");
                return Ended::Refused(format!("the worker refused {id}: {said}"));
            }
            match (frame.get("method").and_then(Value::as_str), id) {
                (Some("session/request_permission"), Some(id)) => {
                    let answer = self.ask(id, &frame["params"], requested).await;
                    if !self.send(&answer).await {
                        return Ended::Closed;
                    }
                }
                (Some("session/update"), _) => {
                    if self.update(&frame["params"]["update"]) && prompted {
                        return Ended::Turn;
                    }
                }
                (None, Some("init")) => {
                    let params = json!({"cwd": cwd, "mcpServers": []});
                    if !self.request("new", "session/new", params).await {
                        return Ended::Closed;
                    }
                }
                (None, Some("new")) => {
                    let remote = frame["result"]["sessionId"].as_str().map(str::to_owned);
                    let Some(remote) = remote else {
                        return Ended::Refused("the worker's session/new named no session".into());
                    };
                    self.remote = Some(remote.clone());
                    let text = json!([{"type": "text", "text": brief}]);
                    let params = json!({"sessionId": remote, "prompt": text});
                    if !self.request("prompt", "session/prompt", params).await {
                        return Ended::Closed;
                    }
                    prompted = true;
                }
                _ => {}
            }
        }
    }

    /// Mirrors a committed entry; true once the turn is idle.
    fn update(&mut self, update: &Value) -> bool {
        match update["sessionUpdate"].as_str() {
            Some("_yi/committed") => {
                let ancestors = update["ancestors"].as_array().into_iter().flatten();
                for entry in ancestors.chain(std::iter::once(&update["entry"])) {
                    self.mirror(entry);
                }
                false
            }
            Some("state_update") => update["state"] == "idle",
            _ => false,
        }
    }

    fn mirror(&mut self, entry: &Value) {
        let Ok(Entry::Message { id, message, .. }) = serde_json::from_value(entry.clone()) else {
            return;
        };
        if !self.mirrored.insert(id) {
            return;
        }
        if let Some(store) = self.session.store() {
            let mut store = yi_session::lock_session(&store);
            let _kept_in_memory_either_way = store.append_message("main", message.clone());
        }
        self.session.heard(&message);
        let mut messages = self.session.messages();
        messages.push(message);
        self.session.seed_messages(messages);
    }

    /// The remote worker's ask, put to the person through this child's own broker.
    async fn ask(&mut self, id: &str, params: &Value, requested: u64) -> Value {
        let option = |kind: &str| {
            let options = params["options"].as_array().into_iter().flatten();
            options
                .filter(|option| option["kind"] == kind)
                .find_map(|option| option["optionId"].as_str().map(str::to_owned))
        };
        let text = |key: &str| params[key].as_str().unwrap_or_default().to_owned();
        let (title, description) = (text("title"), text("description"));
        let (session, child) = (Arc::clone(&self.session), self.child.clone());
        let mut allowed = tokio::task::spawn_blocking(move || {
            let Some(broker) = session.permission_broker() else {
                return false;
            };
            let stop: yi_tools::CancelFlag = Arc::new(move || session.abort_epoch() > requested);
            let ask = crate::permission::PermissionAsk {
                stop: Some(&stop),
                agent: Some(&child),
                title: &title,
                description: &description,
                patch: None,
                changes: &[],
                grants: &[],
                tool_call_id: None,
            };
            broker.confirm(&ask).allows()
        });
        let allowed = loop {
            tokio::select! {
                allowed = &mut allowed => break allowed.unwrap_or(false),
                _ = self.ping.tick() => {
                    let _a_closed_link_is_read_next = self.ping().await;
                }
            }
        };
        let chosen = option(if allowed { "allow_once" } else { "reject_once" });
        let outcome = match chosen {
            Some(option_id) => json!({"outcome": "selected", "optionId": option_id}),
            None => json!({"outcome": "cancelled"}),
        };
        json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": outcome}})
    }
}

#[cfg(test)]
mod tests {
    use super::{Dest, host_of};
    use serde_json::json;

    /// Dies with a host spelled as an ssh option reaching ssh's argv, where `-oProxyCommand=…`
    /// would run a command on this machine.
    #[test]
    fn a_host_that_reads_as_an_ssh_option_is_refused() {
        let kwargs = |host: &str| {
            json!({"host": host})
                .as_object()
                .cloned()
                .unwrap_or_default()
        };
        assert!(host_of(&kwargs("-oProxyCommand=touch x")).is_err());
        assert!(host_of(&kwargs("box; rm -rf ~")).is_err());
        assert_eq!(host_of(&kwargs("local")), Ok(None));
        assert_eq!(
            host_of(&kwargs("me@build-box")),
            Ok(Some(Dest("me@build-box".to_owned())))
        );
    }
}
