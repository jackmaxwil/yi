//! A person's shell on the host, asked for by a paired device through a local `yi relay`: what
//! is typed runs there, outlives the link, is shared, and never outlives its session or daemon.
use std::error::Error;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::host_pair::{Connection, Pair, paired_with, run};
use crate::scratch::Scratch;
use crate::serve_daemon::DaemonClient;
use crate::serve_signals::{alive, exit_within, signal};

type TestResult = Result<(), Box<dyn Error>>;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub(crate) fn base64(bytes: &[u8]) -> String {
    let mut text = String::new();
    for group in bytes.chunks(3) {
        let word = group
            .iter()
            .fold(0_u32, |word, byte| (word << 8) | u32::from(*byte))
            << (8 * (3 - group.len()));
        for place in 0..4 {
            let six = (word >> (18 - 6 * place)) & 63;
            let letter = char::from(ALPHABET[six as usize]);
            text.push(if place <= group.len() { letter } else { '=' });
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

/// One connection of the paired device: `yi host connect`, frames in and out as JSON.
struct Device(Connection);

impl Device {
    fn joined(pair: &Pair) -> Result<Self, Box<dyn Error>> {
        let mut device = Self(Connection::open(pair)?);
        device.request("i", "initialize", json!({"protocolVersion": 2}))?;
        Ok(device)
    }

    fn send(&mut self, id: &str, method: &str, params: Value) -> TestResult {
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(self.0.stdin, "{frame}")?;
        Ok(())
    }

    fn read_until(&mut self, stop: impl Fn(&Value) -> bool) -> Result<Vec<Value>, Box<dyn Error>> {
        let mut seen = Vec::new();
        loop {
            let line = self.0.lines.recv_timeout(Duration::from_secs(30));
            let line = line.map_err(|_| format!("no frame in 30 s; saw {seen:?}"))?;
            let frame: Value = serde_json::from_str(&line)?;
            let done = stop(&frame);
            seen.push(frame);
            if done {
                return Ok(seen);
            }
        }
    }

    fn request(&mut self, id: &str, method: &str, params: Value) -> Result<Value, Box<dyn Error>> {
        self.send(id, method, params)?;
        let frames = self.read_until(|frame| frame["id"] == id)?;
        frames.last().cloned().ok_or_else(|| "no answer".into())
    }
}

/// A host whose daemon leads its own session and runs `/bin/sh`, a device paired with it through
/// a local relay, and that device's connection attached to a new session.
struct Host {
    _dir: Scratch,
    pair: Pair,
    root: PathBuf,
    device: Device,
    session: String,
}

fn host(name: &str) -> Result<Host, Box<dyn Error>> {
    let dir = Scratch::new(name)?;
    let root = dir.join("repo");
    std::fs::create_dir_all(&root)?;
    // The daemon leads its own session, as one a service manager starts does: a session leader
    // that opens a terminal takes it as its own unless it says not to.
    let lead = "import os, sys; os.setsid(); os.execv(sys.argv[1], sys.argv[1:])";
    let pair = paired_with(&dir, |home| {
        let yi = crate::yi_bin::yi_command(home);
        let mut command = crate::yi_bin::yi_command_at(Path::new("python3"), home);
        command.args(["-c", lead]).arg(yi.get_program());
        command.env("SHELL", "/bin/sh").env("ENV", "/dev/null");
        command
    })?;
    let mut device = Device::joined(&pair)?;
    let new = device.request("n", "session/new", json!({"cwd": root}))?;
    let session = new["result"]["sessionId"].as_str();
    let session = session
        .ok_or_else(|| format!("no session: {new}"))?
        .to_owned();
    let root = root.canonicalize()?;
    Ok(Host {
        _dir: dir,
        pair,
        root,
        device,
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
        if seq > self.next + gap.unwrap_or(0) {
            return Err(format!("output at {seq} after {} with gap {gap:?}", self.next).into());
        }
        // An attach again may send once more what an earlier one already sent: it is kept once.
        let data = bytes(params["data"].as_str().ok_or("no data")?);
        let fresh = data
            .get((self.next.max(seq) - seq) as usize..)
            .unwrap_or_default();
        self.next = self.next.max(seq + data.len() as u64);
        self.gap += gap.unwrap_or(0);
        self.out.extend(fresh);
        self.ended |= params["ended"] == true;
        Ok(())
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.out).into_owned()
    }
}

/// One request, with every `_yi/pty` frame that came before its answer kept in `seen`.
fn ask(
    device: &mut Device,
    seen: &mut Seen,
    terminal: &str,
    method: &str,
    params: Value,
) -> Result<Value, Box<dyn Error>> {
    device.send("q", method, params)?;
    let frames = device.read_until(|frame| frame["id"] == "q")?;
    for frame in &frames {
        seen.take(frame, terminal)?;
    }
    frames.last().cloned().ok_or_else(|| "no answer".into())
}

/// Reads output frames into `seen` until `done` says so.
fn read_on(
    host: &mut Host,
    seen: &mut Seen,
    terminal: &str,
    done: impl Fn(&Seen) -> bool,
) -> TestResult {
    while !done(seen) {
        let frames = host
            .device
            .read_until(|frame| frame["method"] == "_yi/pty")?;
        frames
            .iter()
            .try_for_each(|frame| seen.take(frame, terminal))?;
    }
    Ok(())
}

fn open(host: &mut Host, seen: &mut Seen) -> Result<String, Box<dyn Error>> {
    let asked = json!({"sessionId": host.session, "cols": 80, "rows": 24});
    let opened = ask(&mut host.device, seen, "", "_yi/pty_open", asked)?;
    let id = opened["result"]["terminalId"].as_str();
    Ok(id
        .ok_or_else(|| format!("no terminal: {opened}"))?
        .to_owned())
}

fn type_in(host: &mut Host, seen: &mut Seen, terminal: &str, line: &str) -> TestResult {
    let data = base64(line.as_bytes());
    let asked = json!({"sessionId": host.session, "terminalId": terminal, "data": data});
    let answer = ask(&mut host.device, seen, terminal, "_yi/pty_input", asked)?;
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

fn stubborn_job(file: &str, tail: &str) -> String {
    format!("sh -c 'trap \"\" HUP; echo $$ > {file}; exec sleep 300'{tail}\n")
}

/// A shell with two jobs that ignore their hangup, one behind (`&`) and one in front: the cases
/// a closed stream, and a kill of the foreground group alone, each leave running. The three pids.
fn stubborn(host: &mut Host) -> Result<Vec<String>, Box<dyn Error>> {
    let mut seen = Seen::default();
    let terminal = open(host, &mut seen)?;
    type_in(host, &mut seen, &terminal, "echo $$ > shell.pid\n")?;
    let shell = pid_in(&host.root, "shell.pid")?;
    type_in(
        host,
        &mut seen,
        &terminal,
        &stubborn_job("behind.pid", " &"),
    )?;
    let behind = pid_in(&host.root, "behind.pid")?;
    type_in(host, &mut seen, &terminal, &stubborn_job("front.pid", ""))?;
    let front = pid_in(&host.root, "front.pid")?;
    let pids = vec![shell, behind, front];
    assert!(
        pids.iter().all(|pid| alive(pid)),
        "the shell and its jobs run"
    );
    Ok(pids)
}

fn gone(pids: &[String]) -> TestResult {
    let left = || {
        pids.iter()
            .filter(|pid| alive(pid))
            .cloned()
            .collect::<Vec<_>>()
    };
    let died = wait_for("the shell and both its jobs to die", || left().is_empty());
    let which = format!(
        "of [shell, behind, front] {pids:?} these live: {:?}",
        left()
    );
    died.map_err(|why| format!("{why}; {which}").into())
}

/// Dies with a terminal that runs on the client or nowhere: the marker is made in the session's
/// folder on the host, by the shell the bytes were sent to, and its echo comes back in order.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_command_sent_to_a_terminal_runs_in_the_sessions_folder_on_the_host() -> TestResult {
    let mut host = host("yp-run")?;
    let mut seen = Seen::default();
    let terminal = open(&mut host, &mut seen)?;
    let line = "pwd > marker && echo done-$((6*7))\n";
    type_in(&mut host, &mut seen, &terminal, line)?;
    let marker = host.root.join("marker");
    wait_for("the marker", || {
        std::fs::read_to_string(&marker).is_ok_and(|at| at.ends_with('\n'))
    })?;
    let at = std::fs::read_to_string(&marker)?;
    assert_eq!(
        Path::new(at.trim()).canonicalize()?,
        host.root,
        "it starts in the session's folder"
    );
    read_on(&mut host, &mut seen, &terminal, |seen| {
        seen.text().contains("done-42")
    })?;
    assert_eq!(seen.gap, 0, "nothing was skipped: {}", seen.text());
    Ok(())
}

/// Dies with a shell that goes when its link does, or an attach that starts a new one: the
/// command sent before the drop finishes after it, and its output is there for the next link.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_dropped_link_leaves_the_shell_running_and_the_next_attach_resumes_its_output() -> TestResult {
    let mut host = host("yp-drop")?;
    let mut seen = Seen::default();
    let terminal = open(&mut host, &mut seen)?;
    let line = "echo $$ > shell.pid; sleep 2; echo late-$((6*7)) > late\n";
    type_in(&mut host, &mut seen, &terminal, line)?;
    let shell = pid_in(&host.root, "shell.pid")?;
    host.device = Device::joined(&host.pair)?;
    assert!(
        !host.root.join("late").exists(),
        "the link dropped mid-command"
    );
    wait_for("the command to finish with nobody attached", || {
        host.root.join("late").exists()
    })?;
    assert!(alive(&shell), "the shell outlives its link");
    let resume = json!({"sessionId": host.session, "cwd": host.root});
    host.device.request("r", "session/resume", resume)?;
    let again = json!({"sessionId": host.session, "terminalId": terminal, "after": seen.next});
    let mut later = Seen {
        next: seen.next,
        ..Seen::default()
    };
    let opened = ask(
        &mut host.device,
        &mut later,
        &terminal,
        "_yi/pty_open",
        again,
    )?;
    assert_eq!(
        opened["result"],
        json!({"terminalId": terminal, "seq": seen.next}),
        "found, not started"
    );
    type_in(
        &mut host,
        &mut later,
        &terminal,
        "echo $$ > again.pid; cat late\n",
    )?;
    read_on(&mut host, &mut later, &terminal, |seen| {
        seen.text().contains("late-42")
    })?;
    assert_eq!(
        pid_in(&host.root, "again.pid")?,
        shell,
        "the same shell answered"
    );
    Ok(())
}

/// Dies with a shell for any connection that can name a session: the device's own second
/// connection, not attached, is refused each verb, and its refused input reaches no shell.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_connection_not_attached_to_a_session_is_refused_a_terminal_on_it() -> TestResult {
    let mut host = host("yp-refuse")?;
    let mut seen = Seen::default();
    let terminal = open(&mut host, &mut seen)?;
    let mut stranger = Device::joined(&host.pair)?;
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
            why.contains("is not attached to") && why.contains("resume the session first"),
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

/// Dies with a shell one client cannot pick up from another, a size an attach that reads on
/// resets, or a shared shell taken away when one device is unpaired: a client on the
/// host's own socket finds the device's shell, both read it, and it outlives the unpairing.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_devices_shell_is_picked_up_on_the_hosts_socket_and_outlives_the_devices_unpairing()
-> TestResult {
    let mut host = host("yp-shared")?;
    let mut seen = Seen::default();
    let terminal = open(&mut host, &mut seen)?;
    type_in(&mut host, &mut seen, &terminal, "echo $$ > shell.pid\n")?;
    let shell = pid_in(&host.root, "shell.pid")?;
    let mut local = DaemonClient::connect(Path::new(&host.pair.socket))?;
    local.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let resume = json!({"sessionId": host.session, "cwd": host.root});
    local.request("r", "session/resume", resume)?;
    let named = json!({"sessionId": host.session, "terminalId": terminal});
    let found = local.request("o", "_yi/pty_open", named.clone())?;
    let same = json!({"terminalId": terminal, "seq": 0});
    assert_eq!(found["result"], same, "found, not started");
    let mut wide = named.clone();
    (wide["cols"], wide["rows"]) = (json!(100), json!(30));
    let resized = local.request("z", "_yi/pty_resize", wide)?;
    assert_eq!(resized["result"], json!({}), "{resized}");
    // The device comes back to read on, as its timer does, naming the size it last had.
    let mut back = named.clone();
    (back["after"], back["cols"], back["rows"]) = (json!(seen.next), json!(50), json!(20));
    let again = ask(&mut host.device, &mut seen, &terminal, "_yi/pty_open", back)?;
    assert_eq!(again["result"]["terminalId"], terminal.as_str(), "{again}");
    let line = "stty size > size; echo $$ > local.pid; echo shared-$((6*7))\n";
    let mut typed = named.clone();
    typed["data"] = json!(base64(line.as_bytes()));
    local.request("t", "_yi/pty_input", typed)?;
    assert_eq!(
        pid_in(&host.root, "local.pid")?,
        shell,
        "one shell for both"
    );
    let size = std::fs::read_to_string(host.root.join("size"))?;
    assert_eq!(
        size, "30 100\n",
        "an attach that reads on left the last resize alone"
    );
    read_on(&mut host, &mut seen, &terminal, |seen| {
        seen.text().contains("shared-42")
    })?;
    let mut heard = Vec::new();
    while !String::from_utf8_lossy(&heard).contains("shared-42") {
        let frames = local.read_until(|frame| frame["method"] == "_yi/pty")?;
        let data = frames.iter().filter_map(|f| f["params"]["data"].as_str());
        heard.extend(data.flat_map(bytes));
    }
    let (name, socket) = (host.pair.name.clone(), host.pair.socket.clone());
    let unpair = ["daemon", "unpair", &name, "--socket", &socket];
    let said = run(&host.pair.host, &unpair)?;
    assert!(said.contains("closed 1 open connection"), "{said}");
    let mut after = named;
    after["data"] = json!(base64(b"echo $$ > after.pid\n"));
    local.request("a", "_yi/pty_input", after)?;
    assert_eq!(
        pid_in(&host.root, "after.pid")?,
        shell,
        "the shell outlived the unpairing"
    );
    Ok(())
}

/// Dies with a fifth shell on one session, a cap that does not say itself, or a shell that left
/// (`exit`) still holding its place: its end is said, its pid is gone, and the next open fits.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_session_holds_four_terminals_and_one_that_exits_frees_its_place_at_once() -> TestResult {
    let mut host = host("yp-cap")?;
    let held = (0..4)
        .map(|_| open(&mut host, &mut Seen::default()))
        .collect::<Result<Vec<_>, _>>()?;
    let asked = json!({"sessionId": host.session});
    let fifth = host.device.request("5", "_yi/pty_open", asked.clone())?;
    let why = fifth["error"]["message"].as_str().unwrap_or_default();
    let said = format!(
        "session {} already holds 4 terminals, the most one session may (PER_SESSION = 4); \
         close one with _yi/pty_close first",
        host.session
    );
    assert_eq!(why, said);
    let last = &held[3];
    let line = base64(b"echo $$ > leaving.pid; echo bye-$((6*7)); exit\n");
    let typed = json!({"sessionId": host.session, "terminalId": last, "data": line});
    host.device.send("t", "_yi/pty_input", typed)?;
    let shell = pid_in(&host.root, "leaving.pid")?;
    let of_last =
        |frame: &Value| frame["method"] == "_yi/pty" && frame["params"]["terminalId"] == **last;
    let frames = host
        .device
        .read_until(|frame| of_last(frame) && frame["params"]["ended"] == true)?;
    let said: Vec<u8> = (frames.iter().filter(|frame| of_last(frame)))
        .flat_map(|frame| bytes(frame["params"]["data"].as_str().unwrap_or_default()))
        .collect();
    let said = String::from_utf8_lossy(&said);
    assert!(
        said.contains("bye-42"),
        "its last output came before its end: {said}"
    );
    wait_for("the exited shell to be reaped", || !alive(&shell))?;
    let next = host.device.request("6", "_yi/pty_open", asked)?;
    assert_eq!(
        next["result"]["started"], true,
        "an exited shell frees its place: {next}"
    );
    Ok(())
}

/// Dies with a process left behind by a closed session: the shell, a job in front and a job
/// behind (`&`) that both ignore their hangup all go.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_closed_session_takes_its_shell_and_every_job_that_ignores_hangup() -> TestResult {
    let mut host = host("yp-close")?;
    let pids = stubborn(&mut host)?;
    let close = json!({"sessionId": host.session});
    host.device.request("c", "session/close", close)?;
    gone(&pids)
}

/// Dies with a job left running on no terminal by a console pane that was closed: its hang-up went
/// to the shell alone, and a job that ignored it was never killed.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_closed_console_pane_takes_its_shell_and_every_job_that_ignores_hangup() -> TestResult {
    let root = Scratch::new("yp-pane")?;
    let yi = crate::yi_bin::yi_command(&root.home()?);
    let yi = Path::new(yi.get_program());
    let shell = ["/bin/sh".to_owned()];
    let cwd = root.display().to_string();
    let mut pane = yi_console::pty::Pty::spawn(yi, &shell, &cwd, None)?;
    let mut pids = Vec::new();
    for (file, line) in [
        ("shell.pid", "echo $$ > shell.pid\n".to_owned()),
        ("behind.pid", stubborn_job("behind.pid", " &")),
        ("front.pid", stubborn_job("front.pid", "")),
    ] {
        pane.send(line.as_bytes())?;
        pids.push(pid_in(&root, file)?);
    }
    assert!(pids.iter().all(|pid| alive(pid)), "the shell and its jobs");
    drop(pane);
    gone(&pids)
}

/// Dies with a shell that outlives a stopped daemon, by SIGTERM as a service manager stops it.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_stopped_daemon_leaves_no_shell_behind() -> TestResult {
    let mut host = host("yp-stop")?;
    let pids = stubborn(&mut host)?;
    let daemon = &mut host.pair.guards[1].0;
    signal(&daemon.id().to_string(), "TERM")?;
    assert_eq!(exit_within(daemon, Duration::from_secs(20))?, Some(0));
    gone(&pids)
}

/// Dies with a shell that outlives its worker, or one put back behind the person: once the
/// worker exits the shell is gone, an open that reads on is refused, and a plain open says it
/// started a new one.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_worker_that_exits_takes_its_shells_and_a_reopen_starts_none_unasked() -> TestResult {
    let mut host = host("yp-worker")?;
    let pids = stubborn(&mut host)?;
    let workers = crate::serve_daemon::worker_pids(&host.root)?;
    signal(workers.first().ok_or("no worker")?, "KILL")?;
    gone(&pids)?;
    let resume = json!({"sessionId": host.session, "cwd": host.root});
    host.device.request("r", "session/resume", resume)?;
    let reads_on = json!({"sessionId": host.session, "terminalId": "t1", "after": 5});
    let refused = host.device.request("a", "_yi/pty_open", reads_on)?;
    let why = refused["error"]["message"].as_str().unwrap_or_default();
    let said =
        "terminal \"t1\" has ended on the host; open it without `after` to start a new shell";
    assert_eq!(why, said, "{refused}");
    let mut seen = Seen::default();
    let plain = json!({"sessionId": host.session, "terminalId": "t1"});
    let opened = ask(&mut host.device, &mut seen, "t1", "_yi/pty_open", plain)?;
    assert_eq!(opened["result"]["started"], true, "{opened}");
    type_in(&mut host, &mut seen, "t1", "echo $$ > new.pid\n")?;
    assert_ne!(
        pid_in(&host.root, "new.pid")?,
        pids[0],
        "a new shell, said as one"
    );
    Ok(())
}
