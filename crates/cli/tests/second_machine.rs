//! A daemon on a second machine, joined the way the remote-hosts design's first stage does it: a
//! Linux container running sshd, a static Linux `yi serve` in it, and an OpenSSH socket forward.
//! The run prints the design's transport numbers; `just second-machine` builds what it needs.

use std::cell::Cell;
use std::error::Error;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::reaped::Reaped;
use crate::scratch::Scratch;
use crate::serve_daemon::{DaemonClient, new_session};

type TestResult = Result<(), Box<dyn Error>>;

const IMAGE: &str = "yi-second-machine:dev";
const NAME: &str = "yi-second-machine";
const SOCKET: &str = "/tmp/yi.sock";
const ROOT: &str = "/home/yi/work";
const PROMPTS: usize = 20;
const FILL: usize = 150;
const FILL_TEXT: usize = 16 * 1024;
const RECONNECTS: usize = 5;

#[expect(
    clippy::disallowed_methods,
    reason = "the journey drives docker, ssh and ssh-keygen on the machine running it"
)]
fn tool(name: &str) -> Command {
    Command::new(name)
}

fn run(command: &mut Command) -> Result<String, Box<dyn Error>> {
    let out = command.stdin(Stdio::null()).output()?;
    if out.status.success() {
        return Ok(String::from_utf8(out.stdout)?.trim().to_owned());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    Err(format!("{command:?}: {}", stderr.trim()).into())
}

fn poll(what: &str, mut ready: impl FnMut() -> Result<(), Box<dyn Error>>) -> TestResult {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match ready() {
            Ok(()) => return Ok(()),
            Err(error) if Instant::now() > deadline => {
                return Err(format!("{what} not ready after 60 s: {error}").into());
            }
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// The static Linux yi `just second-machine` builds into the same target dir as this binary.
fn linux_yi() -> Option<PathBuf> {
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).parent()?;
    let triple = format!("{}-unknown-linux-musl", std::env::consts::ARCH);
    Some(target.join(triple).join("debug/yi")).filter(|path| path.is_file())
}

fn prerequisites() -> Option<PathBuf> {
    // Incident: Docker Desktop's resource saver 404s an inspect of a present image while its VM sleeps,
    // and a VM it stopped answers EOF while it starts; an engine call that succeeds wakes it for sure.
    let engine = match tool("docker").arg("--version").output() {
        Err(error) => Err(format!("no docker: {error}").into()),
        Ok(_) => poll("the docker engine", || {
            run(tool("docker").args(["rm", "-f", NAME])).map(drop)
        }),
    };
    let inspect = ["image", "inspect", "--format", "{{.Id}}", IMAGE];
    let image = engine.and_then(|()| run(tool("docker").args(inspect)));
    match (image, linux_yi()) {
        (Ok(_), Some(yi)) => Some(yi),
        (image, yi) => {
            let image = image.err().map_or(String::new(), |error| error.to_string());
            eprintln!(
                "SKIP second machine: no {IMAGE} or no static Linux yi ({image}; linux yi {yi:?}); \
                 `just second-machine` builds both and runs this journey"
            );
            None
        }
    }
}

struct Container(String);

impl Drop for Container {
    fn drop(&mut self) {
        let _ = tool("docker").args(["rm", "-f", &self.0]).output();
    }
}

struct Machine {
    key: PathBuf,
    port: String,
}

impl Machine {
    /// Options before the destination; the caller appends the remote command.
    fn ssh(&self, extra: &[&str]) -> Command {
        let mut ssh = tool("ssh");
        // Incident: the developer's agent keys were offered first and spent sshd's login tries.
        ssh.args(["-F", "/dev/null", "-i"])
            .arg(&self.key)
            .args(["-p", &self.port]);
        for option in [
            "IdentitiesOnly=yes",
            "BatchMode=yes",
            "StrictHostKeyChecking=no",
            "UserKnownHostsFile=/dev/null",
            "LogLevel=ERROR",
            "ServerAliveInterval=15",
            "ServerAliveCountMax=3",
        ] {
            ssh.args(["-o", option]);
        }
        ssh.args(extra).arg("yi@127.0.0.1");
        ssh
    }

    /// A fresh forward and an initialized client over it, the console's `--socket` path.
    fn attach(&self, local: &Path) -> Result<(Reaped, DaemonClient), Box<dyn Error>> {
        let _ = std::fs::remove_file(local);
        let spec = format!("{}:{SOCKET}", local.display());
        let mut forward = self.ssh(&[
            "-N",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "StreamLocalBindUnlink=yes",
            "-L",
            &spec,
        ]);
        let forward = Reaped(forward.stdin(Stdio::null()).spawn()?);
        poll("the forward", || Ok(UnixStream::connect(local).map(drop)?))?;
        let mut client = DaemonClient::connect(local)?;
        let init = client.request("i", "initialize", json!({"protocolVersion": 2}))?;
        if init["result"]["protocolVersion"] != 2 {
            return Err(format!("initialize over the forward: {init}").into());
        }
        Ok((forward, client))
    }
}

fn prompt(session: &str, text: &str) -> Value {
    json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]})
}

/// Time from `sent` to the prompt's `messageId` answer (the acknowledgement) and to the idle that
/// ends its turn; `on` sees every frame read on the way, a replay's included.
fn timed_prompt(
    client: &mut DaemonClient,
    id: &str,
    sent: Instant,
    on: &dyn Fn(&Value),
) -> Result<(Duration, Duration), Box<dyn Error>> {
    let ack = Cell::new(None);
    client.read_until(|frame| {
        on(frame);
        if frame["id"] == id {
            ack.set(Some(sent.elapsed()));
        }
        ack.get().is_some() && frame["params"]["update"]["state"] == "idle"
    })?;
    let ack = ack
        .get()
        .ok_or_else(|| format!("prompt {id} was never acknowledged"))?;
    Ok((ack, sent.elapsed()))
}

fn quantile(samples: &[Duration], percent: usize) -> Duration {
    let mut sorted = samples.to_vec();
    sorted.sort();
    let at = (sorted.len().saturating_mul(percent))
        .div_ceil(100)
        .saturating_sub(1);
    sorted.get(at).copied().unwrap_or_default()
}

fn row(name: &str, samples: &[Duration]) {
    let (p50, p95) = (quantile(samples, 50), quantile(samples, 95));
    let n = samples.len();
    eprintln!("  {name:<44} p50 {p50:>9.1?}  p95 {p95:>9.1?}  n={n}");
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_daemon_on_a_second_machine_answers_through_an_ssh_forward() -> TestResult {
    let Some(yi) = prerequisites() else {
        return Ok(());
    };
    let dir = Scratch::new("ysm")?;
    let key = dir.join("key");
    run(tool("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key))?;
    let public = std::fs::read_to_string(key.with_extension("pub"))?;
    let container = Container(run(tool("docker").args([
        "run",
        "-d",
        "--rm",
        "--name",
        NAME,
        "-p",
        "127.0.0.1::22",
        "-e",
        &format!("AUTHORIZED_KEY={}", public.trim()),
        "-v",
        &format!("{}:/usr/local/bin/yi:ro", yi.display()),
        IMAGE,
    ]))?);
    let port = run(tool("docker").args(["port", &container.0, "22"]))?;
    let port = (port.lines().next())
        .and_then(|line| line.rsplit(':').next())
        .ok_or_else(|| format!("no published port: {port}"))?;
    let machine = Machine {
        key,
        port: port.to_owned(),
    };
    poll("sshd", || run(machine.ssh(&[]).arg("true")).map(drop))?;
    let setup = format!(
        "mkdir -p ~/.yi {ROOT} && echo '{{\"kernel\":{{\"prewarm\":false}}}}' > ~/.yi/config.json \
         && git init -q {ROOT} && git -C {ROOT} -c user.name=yi -c user.email=yi@example.invalid \
         commit -q --allow-empty -m base"
    );
    run(machine.ssh(&[]).arg(setup))?;
    let log = std::fs::File::create(dir.join("daemon.log"))?;
    let serve = ["yi", "serve", "--socket", SOCKET, "--model", "faux/faux-1"];
    let _daemon = Reaped(
        machine
            .ssh(&[])
            .args(serve)
            .stdin(Stdio::null())
            .stderr(log)
            .spawn()?,
    );
    poll("the remote daemon", || {
        run(machine.ssh(&[]).args(["test", "-S", SOCKET])).map(drop)
    })?;

    let local = dir.join("f.sock");
    let started = Instant::now();
    let (forward, mut client) = machine.attach(&local)?;
    let first_attach = started.elapsed();

    let mut round_trips = Vec::new();
    for n in 0..PROMPTS {
        let sent = Instant::now();
        client.request(&format!("l{n}"), "session/list", json!({}))?;
        round_trips.push(sent.elapsed());
    }
    let laptop_cwd = client.request(
        "c",
        "session/new",
        json!({"cwd": dir.display().to_string()}),
    )?;
    let session = new_session(&mut client, "n", Path::new(ROOT))?;
    let (mut acks, mut turns) = (Vec::new(), Vec::new());
    let fill = "x".repeat(FILL_TEXT);
    for n in 0..PROMPTS.saturating_add(FILL) {
        let (id, text) = (format!("p{n}"), if n < PROMPTS { "ping" } else { &fill });
        let sent = Instant::now();
        client.send(&id, "session/prompt", prompt(&session, text))?;
        let (ack, done) = timed_prompt(&mut client, &id, sent, &|_| {})?;
        if n < PROMPTS {
            acks.push(ack);
            turns.push(done);
        }
    }
    drop((client, forward));

    let (mut firsts, mut replays, mut during) = (Vec::new(), Vec::new(), Vec::new());
    for n in 0..RECONNECTS {
        let started = Instant::now();
        let (_forward, mut client) = machine.attach(&local)?;
        let resume = json!({"sessionId": session, "cwd": ROOT, "replayFrom": 0});
        client.send("r", "session/resume", resume)?;
        let (id, typed) = (format!("q{n}"), Instant::now());
        client.send(&id, "session/prompt", prompt(&session, "ping"))?;
        let (first, replayed, users) = (Cell::new(None), Cell::new(None), Cell::new(0_usize));
        let on = |frame: &Value| {
            let replay = frame["params"]["_meta"]["yi"]["replayTo"].is_string();
            if replay && first.get().is_none() {
                first.set(Some(started.elapsed()));
            }
            if replay && frame["params"]["update"]["sessionUpdate"] == "user_message" {
                users.set(users.get().saturating_add(1));
            }
            if frame["id"] == "r" {
                replayed.set(Some(started.elapsed()));
            }
        };
        let (_, done) = timed_prompt(&mut client, &id, typed, &on)?;
        let expected = PROMPTS.saturating_add(FILL).saturating_add(n);
        assert_eq!(
            users.get(),
            expected,
            "a full replay over the forward carries every user message once"
        );
        firsts.push(
            first
                .get()
                .ok_or("no replay frame came back after the reconnect")?,
        );
        replays.push(
            replayed
                .get()
                .ok_or("the resume was not answered before the prompt")?,
        );
        during.push(done);
    }

    let rtt = quantile(&round_trips, 50);
    let baseline = quantile(&turns, 50);
    let delays: Vec<Duration> = during.iter().map(|d| d.saturating_sub(baseline)).collect();
    eprintln!(
        "second machine: {IMAGE} over OpenSSH, port {port}; this host: {}",
        run(&mut tool("uptime"))?
    );
    eprintln!("  first attach (ssh start to initialize answer)  {first_attach:.1?}");
    row("request round trip (session/list)", &round_trips);
    row("prompt acknowledgement (messageId answer)", &acks);
    row("prompt turn to idle (faux model)", &turns);
    row("reconnect to first frame (no sleep)", &firsts);
    row(
        &format!(
            "full replay ({} user messages)",
            PROMPTS.saturating_add(FILL)
        ),
        &replays,
    );
    row("prompt to idle, typed during a full replay", &during);
    row("  delay over the plain turn's p50", &delays);
    eprintln!(
        "  design pass lines: ack p95 < {:.1?}; reconnect p95 < 2 s; replay delay p95 < 250 ms",
        rtt.saturating_add(Duration::from_millis(100))
    );
    let laptop_cwd = match laptop_cwd["error"]["message"].as_str() {
        Some(refused) => format!("refused: {refused}"),
        None => "accepted, for a path the home does not have".to_owned(),
    };
    eprintln!("  session/new with the laptop's own cwd: {laptop_cwd}");
    drop(container);
    Ok(())
}
