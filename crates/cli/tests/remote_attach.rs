//! `yi attach` and `yi --on HOST`: a client reaches a daemon through a byte stream instead of its
//! socket. Here the stream is local, so `ssh` is a script that runs `yi attach` on this machine.

use std::error::Error;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use serde_json::{Value, json};

use crate::daemon::spawn_daemon;
use crate::scratch::Scratch;
use crate::serve_daemon::DaemonClient;
use crate::yi_bin::{bin, yi_command};

type TestResult = Result<(), Box<dyn Error>>;

/// One `yi attach` process, spoken to over its stdin and stdout as ssh would.
struct Attached {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    stderr: std::path::PathBuf,
}

impl Attached {
    fn spawn(home: &Path, socket: &Path) -> Result<Self, Box<dyn Error>> {
        Self::spawn_with(home, socket, &[])
    }

    fn spawn_with(home: &Path, socket: &Path, flags: &[&str]) -> Result<Self, Box<dyn Error>> {
        let stderr = socket.with_extension(format!("attach-{}.err", std::process::id()));
        let mut child = yi_command(home)
            .args(["attach", "--socket", &socket.display().to_string()])
            .args(flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&stderr)?,
            )
            .spawn()?;
        let stdin = child.stdin.take().ok_or("attach stdin")?;
        let stdout = child.stdout.take().ok_or("attach stdout")?;
        let (sender, lines) = std::sync::mpsc::channel();
        crate::threads::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        let mut attached = Self {
            child,
            stdin,
            lines,
            stderr,
        };
        attached.request("init", "initialize", json!({"protocolVersion": 2}))?;
        Ok(attached)
    }

    fn send(&mut self, id: &str, method: &str, params: Value) -> TestResult {
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.stdin, "{frame}")?;
        Ok(())
    }

    /// Every frame up to and including the response to `id`; a frame that never comes fails.
    fn until_answer(&mut self, id: &str) -> Result<Vec<Value>, Box<dyn Error>> {
        self.until(|frame| frame["id"] == id && frame.get("method").is_none())
    }

    fn until(&mut self, stop: impl Fn(&Value) -> bool) -> Result<Vec<Value>, Box<dyn Error>> {
        let mut frames = Vec::new();
        loop {
            let line = self
                .lines
                .recv_timeout(Duration::from_secs(30))
                .map_err(|error| {
                    let said = std::fs::read_to_string(&self.stderr).unwrap_or_default();
                    format!("{error}; attach stderr: {said:?}")
                })?;
            let frame: Value = serde_json::from_str(&line)?;
            let done = stop(&frame);
            frames.push(frame);
            if done {
                return Ok(frames);
            }
        }
    }

    fn request(&mut self, id: &str, method: &str, params: Value) -> Result<Value, Box<dyn Error>> {
        self.send(id, method, params)?;
        let answer = self.until_answer(id)?.pop().ok_or("no answer")?;
        match answer.get("result") {
            Some(_) => Ok(answer),
            None => Err(format!("{method} refused: {answer}").into()),
        }
    }

    /// The committed messages a replay from the first entry carries, in order.
    fn messages(
        &mut self,
        id: &str,
        session_id: &str,
        cwd: &Path,
    ) -> Result<Vec<Value>, Box<dyn Error>> {
        let resume =
            json!({"sessionId": session_id, "cwd": cwd.display().to_string(), "replayFrom": 0});
        self.send(id, "session/resume", resume)?;
        let frames = self.until_answer(id)?;
        let replayed = frames
            .iter()
            .filter(|frame| frame["params"]["update"]["sessionUpdate"] == "_yi/replay")
            .flat_map(|frame| {
                frame["params"]["update"]["entries"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            });
        Ok(replayed
            .filter(|entry| entry["type"] == "message")
            .collect())
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Dies with `--noclip` outliving its run: the daemon it starts gave the mode to every later
/// session on the machine, and wrote it down for the next daemon to take up.
#[test]
fn a_daemon_a_noclip_run_starts_never_starts_in_noclip() -> TestResult {
    let dir = Scratch::new("yi-attach-noclip")?;
    let home = dir.home()?;
    let socket = dir.join("d.sock");
    let flags = ["--noclip", "--model", "faux/faux-1"];
    let mut client = Attached::spawn_with(&home, &socket, &flags)?;
    let new = client.request(
        "new",
        "session/new",
        json!({"cwd": dir.display().to_string()}),
    );
    let recorded = std::fs::read_to_string(socket.with_extension("invocation"));
    client.request("s", "_yi/shutdown", json!({}))?;
    let (new, recorded) = (new?, recorded?);
    assert!(recorded.contains("faux/faux-1"), "{recorded:?}");
    assert!(!recorded.contains("noclip"), "{recorded:?}");
    let mut options = new["result"]["configOptions"]
        .as_array()
        .into_iter()
        .flatten();
    let mode = options.find(|option| option["configId"] == "mode");
    assert_eq!(mode.ok_or("no mode")?["currentValue"], "auto", "{new}");
    let serve = (yi_command(&home).args(["serve", "--noclip", "--socket"]))
        .arg(&socket)
        .output()?;
    let said = String::from_utf8_lossy(&serve.stderr);
    assert_eq!(serve.status.code(), Some(2), "{said}");
    Ok(())
}

fn new_session(client: &mut Attached, root: &Path) -> Result<String, Box<dyn Error>> {
    let new = client.request(
        "new",
        "session/new",
        json!({"cwd": root.display().to_string()}),
    )?;
    Ok(new["result"]["sessionId"]
        .as_str()
        .ok_or("no session id")?
        .to_owned())
}

fn prompt(client: &mut Attached, (id, session_id): (&str, &str), request_id: &str) -> TestResult {
    let params = json!({"sessionId": session_id, "prompt": [{"type": "text", "text": request_id}],
        "_meta": {"yi": {"requestId": request_id}}});
    client.send(id, "session/prompt", params)
}

/// The user messages the session file holds, by their text, in order.
fn saved_prompts(sessions: &Path) -> Result<Vec<String>, Box<dyn Error>> {
    let text = crate::session_files::first_session_text(sessions)?;
    Ok(text
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|entry| entry["type"] == "message" && entry["message"]["role"] == "user")
        .filter_map(|entry| {
            let content = &entry["message"]["content"];
            (content.as_str())
                .or_else(|| content[0]["text"].as_str())
                .map(str::to_owned)
        })
        .collect())
}

/// Dies with `yi attach` reaching a daemon of its own or a copy of the stream: a second client
/// that attaches later replays the same twelve prompts and answers the first one wrote.
#[test]
fn two_attached_clients_see_the_same_twelve_messages() -> TestResult {
    let dir = Scratch::new("yi-attach-two")?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let home = dir.join("home");
    let mut first = Attached::spawn(&home, &socket)?;
    let session_id = new_session(&mut first, &dir)?;
    for turn in 0..6 {
        let id = format!("p{turn}");
        prompt(&mut first, (&id, &session_id), &format!("turn {turn}"))?;
        first.until(|frame| {
            frame["params"]["update"]["sessionUpdate"] == "state_update"
                && frame["params"]["update"]["state"] == "idle"
        })?;
    }
    let mut second = Attached::spawn(&home, &socket)?;
    let seen = second.messages("r2", &session_id, &dir)?;
    // Invariant: hidden records (an answer projection) replay too, and are neither.
    let talk = seen.iter().filter(|entry| {
        matches!(
            entry["message"]["role"].as_str(),
            Some("user" | "assistant")
        )
    });
    assert_eq!(talk.count(), 12, "six prompts and six answers: {seen:?}");
    let mut hidden = seen.iter().map(|entry| &entry["message"]);
    let hidden = hidden.all(|m| m["role"] != "custom" || m["customType"] == "answer_projection");
    assert!(
        hidden,
        "the only other replayed entries are answer projections: {seen:?}"
    );
    assert_eq!(
        first.messages("r1", &session_id, &dir)?,
        seen,
        "both clients replay one branch"
    );
    Ok(())
}

/// Dies with a prompt lost or run twice when the link drops under it: each of twenty prompts is
/// written, its link killed at once, and sent again with its request id on a new link.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_link_killed_under_each_of_twenty_prompts_loses_and_repeats_none() -> TestResult {
    let dir = Scratch::new("yi-attach-kill")?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let home = dir.join("home");
    let session_id = new_session(&mut Attached::spawn(&home, &socket)?, &dir)?;
    let resume = json!({"sessionId": session_id, "cwd": dir.display().to_string()});
    for turn in 0..20 {
        let request_id = format!("turn {turn}");
        let mut doomed = Attached::spawn(&home, &socket)?;
        doomed.request("r", "session/resume", resume.clone())?;
        prompt(&mut doomed, ("p", &session_id), &request_id)?;
        drop(doomed);
        let mut again = Attached::spawn(&home, &socket)?;
        again.request("r", "session/resume", resume.clone())?;
        prompt(&mut again, ("p", &session_id), &request_id)?;
        let answer = again.until_answer("p")?.pop().ok_or("no answer")?;
        assert!(
            answer.get("result").is_some(),
            "{request_id} refused: {answer}"
        );
    }
    let expected: Vec<String> = (0..20).map(|turn| format!("turn {turn}")).collect();
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let mut saved = saved_prompts(&dir.join("sessions"))?;
    while saved.len() < expected.len() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        saved = saved_prompts(&dir.join("sessions"))?;
    }
    assert_eq!(saved, expected, "each prompt once, in order");
    Ok(())
}

/// Dies with `--on` dialing the local socket, or ssh run without the options that keep a dead
/// link from hanging: the console's session lives on the daemon `ssh <host> yi attach` reaches.
#[test]
fn the_console_on_a_host_works_through_ssh_yi_attach() -> TestResult {
    let dir = Scratch::new("yi-console-on")?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let tools = dir.join("bin");
    std::fs::create_dir_all(&tools)?;
    let argv = dir.join("ssh.argv");
    let ssh = tools.join("ssh");
    std::fs::write(
        &ssh,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{}'\nexec '{}' attach --socket '{}'\n",
            argv.display(),
            bin().display(),
            socket.display()
        ),
    )?;
    std::fs::set_permissions(&ssh, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    let keys = dir.join("script.keys");
    std::fs::write(
        &keys,
        "wait-frame 8000 no sessions for this root\n\
         key alt-n\n\
         wait-frame 8000 ask below, or start with\n\
         type hello forge\n\
         key enter\n\
         wait-frame 15000 faux:\n\
         wait-idle 15000\n\
         quit\n",
    )?;
    let path = format!(
        "{}:{}",
        tools.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let frames = dir.join("frames");
    let status = yi_command(&dir.join("home"))
        .args(["console", "--headless", "--on", "forge", "--cwd"])
        .arg(&root)
        .arg("--keys")
        .arg(&keys)
        .arg("--frames")
        .arg(&frames)
        .env("PATH", path)
        .stdin(Stdio::null())
        .status()?;
    if !status.success() {
        let shown = crate::session_files::frames_text(&frames).unwrap_or_default();
        let last: Vec<&str> = shown.lines().rev().take(24).collect();
        let ledger = std::fs::read_to_string(socket.with_extension("ledger.json"));
        let worker = std::fs::read_to_string(socket.with_extension("worker.log"));
        return Err(format!("console exited {status}: {last:#?}\n{ledger:?}\n{worker:?}").into());
    }
    let options = std::fs::read_to_string(&argv)?;
    let options: Vec<&str> = options.lines().collect();
    for wanted in [
        "BatchMode=yes",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=3",
        "forge",
    ] {
        assert!(
            options.contains(&wanted),
            "ssh ran without {wanted}: {options:?}"
        );
    }
    assert!(
        !options
            .iter()
            .any(|option| option.contains("StrictHostKeyChecking")),
        "{options:?}"
    );
    let saved = saved_prompts(&dir.join("sessions"))?;
    assert_eq!(
        saved,
        ["hello forge"],
        "the prompt reached the daemon behind ssh"
    );
    Ok(())
}

/// The `initialize` answer to a client naming `revisions` and `version` in its `_meta.yi`.
fn hello(client: &mut DaemonClient, id: &str, meta: Value) -> Result<Value, Box<dyn Error>> {
    let params = json!({"protocolVersion": 2, "_meta": {"yi": meta}});
    client.request(id, "initialize", params)
}

/// Dies with a console one `_yi/*` revision away from its daemon meeting "method not found" mid
/// session: a client a revision newer or older is refused at `initialize`, by both versions and the
/// side `yi update` must run on, and a client that names no revision is served as before.
#[test]
fn a_client_a_revision_away_is_refused_by_name_at_initialize() -> TestResult {
    let dir = Scratch::new("yi-revisions")?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let mut client = DaemonClient::connect(&socket)?;
    let served = hello(
        &mut client,
        "same",
        json!({"version": "0.1.0", "revisions": [1]}),
    )?;
    assert_eq!(
        served["result"]["_meta"]["yi"]["revisions"],
        json!([1]),
        "{served}"
    );
    let old = client.request("old", "initialize", json!({"protocolVersion": 2}))?;
    assert!(
        old.get("result").is_some(),
        "a client from before revisions: {old}"
    );
    let newer = hello(
        &mut client,
        "new",
        json!({"version": "9.0.0", "revisions": [2]}),
    )?;
    let said = newer["error"]["message"].as_str().unwrap_or_default();
    assert!(
        said.contains("yi 9.0.0") && said.contains("run `yi update` where the daemon runs"),
        "{newer}"
    );
    let older = hello(
        &mut client,
        "older",
        json!({"version": "0.0.1", "revisions": [0]}),
    )?;
    let said = older["error"]["message"].as_str().unwrap_or_default();
    assert!(
        said.contains("yi 0.0.1") && said.contains("run `yi update` where the client runs"),
        "{older}"
    );
    Ok(())
}

/// A `tailscale` that reports the scrubbed tailnet fixture, and an `ssh` that resolves `forge` to
/// its MagicDNS name, answers the probe with `probe`, and otherwise runs `yi attach` on `socket`.
fn tailnet_tools(dir: &Path, socket: &Path, probe: &str) -> Result<String, Box<dyn Error>> {
    let tools = dir.join("bin");
    std::fs::create_dir_all(&tools)?;
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../runtime/tests/fixtures/tailnet/status.json");
    let scripts = [
        (
            "tailscale",
            format!("#!/bin/sh\ncat '{}'\n", fixture.display()),
        ),
        (
            "ssh",
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" '<end>' >> '{argv}'\nfor word; do last=$word; done\n\
                 case \" $* \" in *' -G '*) echo hostname forge.example-tailnet.invalid; exit 0;; esac\n\
                 if [ \"$last\" = true ]; then {probe}; fi\n\
                 exec '{bin}' attach --socket '{socket}'\n",
                argv = dir.join("ssh.argv").display(),
                bin = bin().display(),
                socket = socket.display(),
            ),
        ),
    ];
    for (name, script) in scripts {
        std::fs::write(tools.join(name), script)?;
        std::fs::set_permissions(
            tools.join(name),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )?;
    }
    Ok(format!(
        "{}:{}",
        tools.display(),
        std::env::var("PATH").unwrap_or_default()
    ))
}

/// Dies with a tailnet peer reached as a plain ssh host: the link trusts the keys the tailnet
/// lists, and the status row names the path, read from `tailscale status`, while it is up.
#[test]
fn the_console_on_a_tailnet_peer_trusts_its_keys_and_names_its_path() -> TestResult {
    let dir = Scratch::new("yi-console-tailnet")?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let (daemon, socket) = spawn_daemon(&dir)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let path = tailnet_tools(&dir, &socket, "exit 0")?;
    let keys = dir.join("script.keys");
    std::fs::write(&keys, "wait-frame 8000 forge · direct\nquit\n")?;
    let frames = dir.join("frames");
    let status = yi_command(&dir.join("home"))
        .args(["console", "--headless", "--on", "forge", "--cwd"])
        .arg(&root)
        .arg("--keys")
        .arg(&keys)
        .arg("--frames")
        .arg(&frames)
        .env("PATH", path)
        .stdin(Stdio::null())
        .status()?;
    let shown = crate::session_files::frames_text(&frames).unwrap_or_default();
    let row = shown.lines().find(|row| row.contains("forge · direct"));
    assert!(
        status.success() && row.is_some(),
        "console exited {status}: {shown}"
    );
    let argv = std::fs::read_to_string(dir.join("ssh.argv"))?;
    let link = argv
        .split("<end>")
        .find(|call| call.contains("exec yi attach"));
    let known = (link.unwrap_or_default().lines())
        .find_map(|line| line.strip_prefix("GlobalKnownHostsFile="))
        .and_then(|files| files.rsplit_once(" \""))
        .map(|(_, file)| file.trim_end_matches('"').to_owned())
        .ok_or_else(|| format!("ssh ran without the tailnet's keys: {argv}"))?;
    let listed = std::fs::read_to_string(known)?;
    assert_eq!(listed.lines().count(), 3, "{listed}");
    assert!(
        listed
            .lines()
            .all(|line| line.contains(",forge.example-tailnet.invalid,")),
        "{listed}"
    );
    Ok(())
}

/// Dies with a refused tailnet login shown as a console that never connects: the refusal and
/// what to run are said, and `yi` exits, before any console opens.
#[test]
fn a_tailnet_peer_that_refuses_the_login_is_named_before_the_console_opens() -> TestResult {
    let dir = Scratch::new("yi-console-refused")?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    let refusal = "tailscale: tailnet policy does not permit you to SSH to this node";
    let probe = format!(
        "echo '{refusal}' >&2; echo 'Connection closed by 192.0.2.2 port 22' >&2; exit 255"
    );
    let path = tailnet_tools(&dir, &dir.join("no.sock"), &probe)?;
    let keys = dir.join("script.keys");
    std::fs::write(&keys, "quit\n")?;
    let output = yi_command(&dir.join("home"))
        .args(["console", "--headless", "--on", "forge", "--cwd"])
        .arg(&root)
        .arg("--keys")
        .arg(&keys)
        .env("PATH", path)
        .stdin(Stdio::null())
        .output()?;
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{said}");
    assert!(said.contains(refusal), "ssh's own words: {said}");
    assert!(
        said.contains("add an ssh rule for it to the tailnet policy file"),
        "{said}"
    );
    let argv = std::fs::read_to_string(dir.join("ssh.argv"))?;
    assert!(
        !argv.contains("yi attach"),
        "the console dialed after a refusal: {argv}"
    );
    Ok(())
}
