//! A person's shell on the host, asked for over the daemon's socket as a paired phone asks: what
//! is typed runs there, outlives the link, and never outlives its session or its daemon.
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::daemon::spawn_daemon_from;
use crate::reaped::Reaped;
use crate::scratch::Scratch;
use crate::serve_daemon::{DaemonClient, new_session};
use crate::serve_signals::{alive, exit_within, signal};

type TestResult = Result<(), Box<dyn Error>>;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(bytes: &[u8]) -> String {
    let mut text = String::new();
    for group in bytes.chunks(3) {
        let word = group
            .iter()
            .fold(0_u32, |word, byte| (word << 8) | u32::from(*byte))
            << (8 * (3 - group.len()));
        for place in 0..4 {
            let six = (word >> (18 - 6 * place)) & 63;
            text.push(if place <= group.len() {
                char::from(ALPHABET[six as usize])
            } else {
                '='
            });
        }
    }
    text
}

fn bytes(base64: &str) -> Vec<u8> {
    let sixes = base64
        .bytes()
        .filter_map(|b| ALPHABET.iter().position(|a| *a == b));
    let (mut out, mut word, mut bits) = (Vec::new(), 0_u32, 0);
    for six in sixes {
        word = (word << 6) | six as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((word >> bits) as u8);
        }
    }
    out
}

/// A daemon whose shells are `/bin/sh`, on a scratch home, and one client on a new session.
struct Host {
    _dir: Scratch,
    daemon: Reaped,
    socket: PathBuf,
    root: PathBuf,
    client: DaemonClient,
    session: String,
}

fn host(name: &str) -> Result<Host, Box<dyn Error>> {
    let dir = Scratch::new(name)?;
    let (home, root) = (dir.home()?, dir.join("repo"));
    std::fs::create_dir_all(&root)?;
    // The daemon leads its own session, as one a service manager starts does: a session leader
    // that opens a terminal takes it as its own unless it says not to.
    let lead = "import os, sys; os.setsid(); os.execv(sys.argv[1], sys.argv[1:])";
    let mut command = crate::yi_bin::yi_command_at(Path::new("python3"), &home);
    let yi = crate::yi_bin::yi_command(&home);
    command.args(["-c", lead]).arg(yi.get_program());
    command.env("SHELL", "/bin/sh").env("ENV", "/dev/null");
    let (daemon, socket) = spawn_daemon_from(command, &dir, &home, &["--model", "faux/faux-1"])?;
    let daemon = Reaped(daemon);
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &root)?;
    Ok(Host {
        root: root.canonicalize()?,
        _dir: dir,
        daemon,
        socket,
        client,
        session,
    })
}

/// What one client has seen of one shell: its output in order, and whatever the host said of it.
#[derive(Default)]
struct Seen {
    out: Vec<u8>,
    next: u64,
    gap: u64,
    ended: bool,
}

impl Seen {
    fn take(&mut self, frame: &Value, terminal: &str) -> TestResult {
        let params = &frame["params"];
        if frame["method"] != "_yi/pty" || params["terminalId"] != terminal {
            return Ok(());
        }
        let (seq, gap) = (
            params["seq"].as_u64().ok_or("no seq")?,
            params["gap"].as_u64(),
        );
        if seq != self.next + gap.unwrap_or(0) {
            return Err(format!("output at {seq} after {} with gap {gap:?}", self.next).into());
        }
        let data = bytes(params["data"].as_str().ok_or("no data")?);
        self.next = seq + data.len() as u64;
        self.gap += gap.unwrap_or(0);
        self.out.extend(data);
        self.ended |= params["ended"] == true;
        Ok(())
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).into_owned()
    }
}

/// One request, with every `_yi/pty` frame that came before its answer kept in `seen`.
fn ask(
    client: &mut DaemonClient,
    seen: &mut Seen,
    terminal: &str,
    method: &str,
    params: Value,
) -> Result<Value, Box<dyn Error>> {
    client.send("q", method, params)?;
    let frames = client.read_until(|frame| frame["id"] == "q")?;
    for frame in &frames {
        seen.take(frame, terminal)?;
    }
    frames.last().cloned().ok_or_else(|| "no answer".into())
}

fn open(host: &mut Host, seen: &mut Seen) -> Result<String, Box<dyn Error>> {
    let asked = json!({"sessionId": host.session, "cols": 80, "rows": 24});
    let opened = ask(&mut host.client, seen, "", "_yi/pty_open", asked)?;
    let id = opened["result"]["terminalId"].as_str();
    Ok(id
        .ok_or_else(|| format!("no terminal: {opened}"))?
        .to_owned())
}

fn type_in(host: &mut Host, seen: &mut Seen, terminal: &str, line: &str) -> TestResult {
    let asked =
        json!({"sessionId": host.session, "terminalId": terminal, "data": base64(line.as_bytes())});
    let answer = ask(&mut host.client, seen, terminal, "_yi/pty_input", asked)?;
    if answer.get("result").is_none() {
        return Err(format!("input refused: {answer}").into());
    }
    Ok(())
}

fn wait_for(what: &str, done: impl Fn() -> bool) -> TestResult {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        if Instant::now() > deadline {
            return Err(format!("timed out waiting for {what}").into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

/// The pid a command wrote to `file` in the session's folder.
fn pid_in(root: &Path, file: &str) -> Result<String, Box<dyn Error>> {
    let path = root.join(file);
    wait_for(file, || {
        std::fs::read_to_string(&path).is_ok_and(|pid| pid.ends_with('\n'))
    })?;
    Ok(std::fs::read_to_string(path)?.trim().to_owned())
}

/// A shell with a job in front that ignores its hangup, the case a closed stream alone leaves
/// running; the two pids.
fn stubborn(host: &mut Host) -> Result<(String, String), Box<dyn Error>> {
    let mut seen = Seen::default();
    let terminal = open(host, &mut seen)?;
    type_in(host, &mut seen, &terminal, "echo $$ > shell.pid\n")?;
    let shell = pid_in(&host.root, "shell.pid")?;
    let job = "sh -c 'trap \"\" HUP; echo $$ > job.pid; exec sleep 300'\n";
    type_in(host, &mut seen, &terminal, job)?;
    let job = pid_in(&host.root, "job.pid")?;
    assert!(alive(&shell) && alive(&job), "the shell and its job run");
    Ok((shell, job))
}

fn gone(pids: &(String, String)) -> TestResult {
    wait_for("the shell and its job to die", || {
        !alive(&pids.0) && !alive(&pids.1)
    })
}

/// Dies with a terminal that runs on the client or nowhere: the marker is made in the session's
/// folder on the host, by the shell the bytes were sent to, and its echo comes back in order.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_command_sent_to_a_terminal_runs_in_the_sessions_folder_on_the_host() -> TestResult {
    let mut host = host("yi-pty-run")?;
    let mut seen = Seen::default();
    let terminal = open(&mut host, &mut seen)?;
    type_in(
        &mut host,
        &mut seen,
        &terminal,
        "pwd > marker && echo done-$((6*7))\n",
    )?;
    let marker = host.root.join("marker");
    wait_for("the marker", || {
        std::fs::read_to_string(&marker).is_ok_and(|at| at.ends_with('\n'))
    })?;
    let at = std::fs::read_to_string(&marker)?;
    assert_eq!(
        Path::new(at.trim()).canonicalize()?,
        host.root,
        "the shell starts in the session's folder"
    );
    while !seen.text().contains("done-42") {
        let frames = host
            .client
            .read_until(|frame| frame["method"] == "_yi/pty")?;
        frames
            .iter()
            .try_for_each(|frame| seen.take(frame, &terminal))?;
    }
    assert_eq!(seen.gap, 0, "nothing was skipped: {}", seen.text());
    Ok(())
}

/// Dies with a shell that goes when its link does, or an attach that starts a new one: the
/// command sent before the drop finishes after it, and its output is there for the next client.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_dropped_link_leaves_the_shell_running_and_the_next_attach_resumes_its_output() -> TestResult {
    let mut host = host("yi-pty-drop")?;
    let mut seen = Seen::default();
    let terminal = open(&mut host, &mut seen)?;
    type_in(
        &mut host,
        &mut seen,
        &terminal,
        "echo $$ > shell.pid; sleep 2; echo late-$((6*7)) > late\n",
    )?;
    let shell = pid_in(&host.root, "shell.pid")?;
    host.client = DaemonClient::connect(&host.socket)?;
    assert!(
        !host.root.join("late").exists(),
        "the link dropped mid-command"
    );
    wait_for("the command to finish with nobody attached", || {
        host.root.join("late").exists()
    })?;
    assert!(alive(&shell), "the shell outlives its link");
    host.client
        .request("i", "initialize", json!({"protocolVersion": 2}))?;
    let resume = json!({"sessionId": host.session, "cwd": host.root});
    host.client.request("r", "session/resume", resume)?;
    let again = json!({"sessionId": host.session, "terminalId": terminal, "after": seen.next});
    let mut later = Seen {
        next: seen.next,
        ..Seen::default()
    };
    let opened = ask(
        &mut host.client,
        &mut later,
        &terminal,
        "_yi/pty_open",
        again,
    )?;
    assert_eq!(
        opened["result"]["terminalId"],
        terminal.as_str(),
        "{opened}"
    );
    type_in(
        &mut host,
        &mut later,
        &terminal,
        "echo $$ > again.pid; cat late\n",
    )?;
    while !later.text().contains("late-42") {
        let frames = host
            .client
            .read_until(|frame| frame["method"] == "_yi/pty")?;
        frames
            .iter()
            .try_for_each(|frame| later.take(frame, &terminal))?;
    }
    assert_eq!(
        pid_in(&host.root, "again.pid")?,
        shell,
        "the same shell answered"
    );
    Ok(())
}

/// Dies with a shell for any connection that can name a session: a client that never joined the
/// session is refused each verb, and its refused input reaches no shell.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_client_not_attached_to_a_session_is_refused_a_terminal_on_it() -> TestResult {
    let mut host = host("yi-pty-refuse")?;
    let mut seen = Seen::default();
    let terminal = open(&mut host, &mut seen)?;
    let mut stranger = DaemonClient::connect(&host.socket)?;
    stranger.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let typed = base64(b"touch stolen\n");
    for (method, extra) in [
        ("_yi/pty_open", json!({})),
        ("_yi/pty_open", json!({"terminalId": terminal})),
        (
            "_yi/pty_input",
            json!({"terminalId": terminal, "data": typed}),
        ),
        (
            "_yi/pty_resize",
            json!({"terminalId": terminal, "cols": 10, "rows": 10}),
        ),
        ("_yi/pty_close", json!({"terminalId": terminal})),
    ] {
        let mut asked = extra;
        asked["sessionId"] = json!(host.session);
        let answer = stranger.request("x", method, asked)?;
        assert_eq!(answer["error"]["code"], -32002, "{method}: {answer}");
        let why = answer["error"]["message"].as_str().unwrap_or_default();
        assert!(
            why.contains("not attached") && why.contains("resume the session first"),
            "{why}"
        );
    }
    type_in(
        &mut host,
        &mut seen,
        &terminal,
        "echo still-$((6*7)) > mine\n",
    )?;
    wait_for("the owner's shell to answer", || {
        host.root.join("mine").exists()
    })?;
    assert!(
        !host.root.join("stolen").exists(),
        "a refused client's input ran"
    );
    Ok(())
}

/// Dies with a fifth shell on one session, or a cap that does not say itself.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_session_holds_four_terminals_and_the_fifth_is_refused_by_name() -> TestResult {
    let mut host = host("yi-pty-cap")?;
    let mut seen = Seen::default();
    let held = (0..4)
        .map(|_| open(&mut host, &mut seen))
        .collect::<Result<Vec<_>, _>>()?;
    let asked = json!({"sessionId": host.session});
    let fifth = host.client.request("5", "_yi/pty_open", asked.clone())?;
    let why = fifth["error"]["message"].as_str().unwrap_or_default();
    assert!(
        why.contains("already holds 4 terminals") && why.contains("_yi/pty_close"),
        "{fifth}"
    );
    let close = json!({"sessionId": host.session, "terminalId": held[0]});
    host.client.request("c", "_yi/pty_close", close)?;
    let again = host.client.request("6", "_yi/pty_open", asked)?;
    assert!(
        again["result"]["terminalId"].is_string(),
        "a closed shell frees its place: {again}"
    );
    Ok(())
}

/// Dies with a shell left behind by a closed session: a job that ignores its hangup goes too.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_closed_session_takes_its_shell_and_a_job_that_ignores_hangup() -> TestResult {
    let mut host = host("yi-pty-close")?;
    let pids = stubborn(&mut host)?;
    host.client
        .request("c", "session/close", json!({"sessionId": host.session}))?;
    gone(&pids)
}

/// Dies with a shell that outlives a stopped daemon, by SIGTERM as a service manager stops it.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_stopped_daemon_leaves_no_shell_behind() -> TestResult {
    let mut host = host("yi-pty-stop")?;
    let pids = stubborn(&mut host)?;
    signal(&host.daemon.0.id().to_string(), "TERM")?;
    let daemon: &mut Child = &mut host.daemon.0;
    assert_eq!(exit_within(daemon, Duration::from_secs(20))?, Some(0));
    gone(&pids)
}

/// Dies with a shell that outlives its worker: a session whose worker exits has ended.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_worker_that_exits_takes_its_sessions_shells() -> TestResult {
    let mut host = host("yi-pty-worker")?;
    let pids = stubborn(&mut host)?;
    let workers = crate::serve_daemon::worker_pids(&host.root)?;
    let worker = workers.first().ok_or("no worker")?;
    signal(worker, "KILL")?;
    gone(&pids)
}
