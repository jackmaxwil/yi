//! `yi host forget` as a person runs it: the pinned key leaves the config and the next
//! `yi host connect` refuses by name before it dials any relay.

use std::error::Error;

use crate::plan_ops::streams as text;
use crate::scratch::Scratch;
use crate::yi_bin::yi_command;

#[test]
fn after_forget_the_laptop_no_longer_connects_to_that_host() -> Result<(), Box<dyn Error>> {
    let scratch = Scratch::new("yi-host-forget")?;
    let home = scratch.join("home");
    std::fs::create_dir_all(home.join(".yi"))?;
    let key = "24".repeat(32);
    let config = format!(
        r#"{{"relay": {{"url": "127.0.0.1:9"}}, "hosts": {{"forge": {{"noiseKey": "{key}"}}}}}}"#
    );
    std::fs::write(home.join(".yi/config.json"), config)?;
    let forgot = yi_command(&home)
        .args(["host", "forget", "forge"])
        .output()?;
    assert!(forgot.status.success(), "{}", text(&forgot));
    let saved = std::fs::read_to_string(home.join(".yi/config.json"))?;
    assert!(!saved.contains(&key), "the key is still pinned: {saved}");
    let connect = yi_command(&home)
        .args(["host", "connect", "forge"])
        .output()?;
    assert_eq!(connect.status.code(), Some(1), "{}", text(&connect));
    let said = text(&connect);
    assert!(said.contains("pair with it first: yi host pair"), "{said}");
    assert!(
        !said.contains("relay"),
        "it dialed the relay for a forgotten host: {said}"
    );
    Ok(())
}

type Host = (Scratch, std::path::PathBuf, crate::reaped::Reaped, String);

/// A host whose relay nobody answers, with `paired` as its paired devices; the daemon goes first.
fn unreachable(tag: &str, paired: Option<&str>, flags: &[&str]) -> Result<Host, Box<dyn Error>> {
    let short = Scratch::new(tag)?;
    let home = short.join("home");
    std::fs::create_dir_all(home.join(".yi"))?;
    std::fs::write(
        home.join(".yi/config.json"),
        r#"{"relay": {"url": "127.0.0.1:9"}}"#,
    )?;
    if let Some(paired) = paired {
        std::fs::write(home.join(".yi/paired.json"), paired)?;
    }
    let (daemon, socket) = crate::daemon::spawn_daemon_with(&short, &home, flags)?;
    let daemon = crate::reaped::Reaped(daemon);
    Ok((short, home, daemon, socket.display().to_string()))
}

/// Dies when a host whose relay is out of reach still shows a code nobody can use.
#[test]
fn a_host_that_cannot_reach_its_relay_says_so_instead_of_showing_a_code()
-> Result<(), Box<dyn Error>> {
    let flags = ["--model", "faux/faux-1", "--relay"];
    let (_scratch, home, _daemon, socket) = unreachable("yh-r", None, &flags)?;
    let pair = yi_command(&home)
        .args(["daemon", "pair", "--socket", &socket])
        .output()?;
    let said = text(&pair);
    assert_eq!(pair.status.code(), Some(1), "{said}");
    assert!(
        said.contains("cannot reach the relay at 127.0.0.1:9"),
        "{said}"
    );
    assert!(said.contains("set `relay.url`"), "{said}");
    assert!(!said.contains("Pairing code"), "{said}");
    Ok(())
}

/// Dies when a server started without `--relay`, as the console starts one, strands a paired phone.
#[test]
fn a_host_with_a_paired_device_waits_at_the_relay_without_the_flag() -> Result<(), Box<dyn Error>> {
    let key = "24".repeat(32);
    let paired =
        format!(r#"{{"version": 1, "clients": {{"phone": {{"key": "{key}", "pairedMs": 1}}}}}}"#);
    let flags = ["--model", "faux/faux-1"];
    let (_scratch, home, _daemon, socket) = unreachable("yh-p", Some(&paired), &flags)?;
    let status = yi_command(&home)
        .args(["daemon", "status", "--socket", &socket])
        .output()?;
    let said = text(&status);
    assert!(said.contains("127.0.0.1:9"), "{said}");
    Ok(())
}

/// Dies when status is silent about a kept relay whose connections open and then answer nothing.
#[test]
fn status_names_a_kept_relay_that_answers_no_other_device() -> Result<(), Box<dyn Error>> {
    let flags = ["--model", "faux/faux-1"];
    let (_scratch, home, _daemon, socket) = unreachable("yh-n", None, &flags)?;
    let mute = std::net::TcpListener::bind("127.0.0.1:0")?;
    let at = mute.local_addr()?;
    let config = format!(r#"{{"relay": {{"url": "127.0.0.1:9", "listen": "{at}"}}}}"#);
    std::fs::write(home.join(".yi/config.json"), config)?;
    crate::threads::spawn(move || mute.incoming().for_each(drop));
    let said = run(&home, &["daemon", "status", "--socket", &socket])?;
    assert!(
        said.contains(&format!("\nrelay: no answer at {at}")),
        "{said}"
    );
    Ok(())
}

/// Joins the relay at `at` as a host nobody will meet, once it answers; `None` while it does not.
fn waiting_host(at: &str) -> Option<std::net::TcpStream> {
    use std::io::{Read, Write};
    let mut peer = std::net::TcpStream::connect(at).ok()?;
    let within = Some(std::time::Duration::from_secs(5));
    peer.set_read_timeout(within).ok()?;
    peer.write_all(b"YI-RELAY 1 peer connect ab\n").ok()?;
    let mut said = String::new();
    peer.read_to_string(&mut said).ok()?;
    said.starts_with("refused no host is waiting")
        .then_some(())?;
    let mut host = std::net::TcpStream::connect(at).ok()?;
    host.set_read_timeout(Some(std::time::Duration::from_millis(100)))
        .ok()?;
    host.write_all(b"YI-RELAY 1 host connect ab\n").ok()?;
    Some(host)
}

/// Incident: a relay started before an update kept the replaced file, and the macOS firewall took
/// a phone's connections to it and dropped their bytes. The server that kept it was busy and old.
#[test]
fn a_server_keeps_its_relay_on_the_installed_file_and_takes_it_down_with_itself()
-> Result<(), Box<dyn Error>> {
    use std::io::Read;
    let short = Scratch::new("yh-k")?;
    let home = short.join("home");
    std::fs::create_dir_all(home.join(".yi"))?;
    let at = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .to_string();
    let config = format!(r#"{{"relay": {{"url": "{at}", "listen": "{at}"}}}}"#);
    std::fs::write(home.join(".yi/config.json"), config)?;
    let (installed, update) = (short.join("yi"), short.join("yi.new"));
    for copy in [&installed, &update] {
        std::fs::copy(yi_command(&home).get_program(), copy)?;
    }
    let command = crate::yi_bin::yi_command_at(&installed, &home);
    let flags = ["--model", "faux/faux-1"];
    let (daemon, socket) = crate::daemon::spawn_daemon_from(command, &short, &home, &flags)?;
    let mut daemon = crate::reaped::Reaped(daemon);
    let soon = || std::time::Instant::now() + std::time::Duration::from_secs(30);
    let mut held = None;
    let answers = |held: &mut Option<std::net::TcpStream>| {
        crate::serve_daemon::wait_until(soon(), || {
            *held = waiting_host(&at);
            Ok(held.is_some())
        })
    };
    answers(&mut held).map_err(|_| "no relay without a hand-run one")?;
    let status = [
        "daemon",
        "status",
        "--socket",
        &socket.display().to_string(),
    ]
    .map(str::to_owned);
    let waits = || {
        let said = yi_command(&home).args(&status).output()?;
        Ok(text(&said).contains("relay: waiting at"))
    };
    crate::serve_daemon::wait_until(soon(), waits).map_err(|_| "it never dialed its own relay")?;
    std::fs::rename(&update, &installed)?;
    let mut before = held.take().ok_or("no connection to the first relay")?;
    let cut = || Ok(matches!(before.read(&mut [0u8; 64]), Ok(0)));
    crate::serve_daemon::wait_until(soon(), cut)
        .map_err(|_| "the relay kept running the replaced file")?;
    answers(&mut held).map_err(|_| "no relay came back on the new file")?;
    assert!(daemon.0.try_wait()?.is_none(), "the server went with it");
    daemon.0.kill()?;
    let gone = || Ok(std::net::TcpStream::connect(&at).is_err());
    crate::serve_daemon::wait_until(soon(), gone).map_err(|_| "a killed server left its relay")?;
    Ok(())
}

/// `yi host pair` with `link` pasted at its prompt, as a person copies it from the host.
fn pasted(home: &std::path::Path, link: &str) -> Result<String, Box<dyn Error>> {
    use std::io::Write;
    let mut child = yi_command(home)
        .args(["host", "pair"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    writeln!(child.stdin.take().ok_or("no stdin")?, "{link}")?;
    let out = child.wait_with_output()?;
    let said = text(&out);
    if !out.status.success() {
        return Err(format!("yi host pair <pasted>: {said}").into());
    }
    Ok(said)
}

pub(crate) fn run(home: &std::path::Path, words: &[&str]) -> Result<String, Box<dyn Error>> {
    let out = yi_command(home).args(words).output()?;
    let said = text(&out);
    if !out.status.success() {
        return Err(format!("yi {}: {said}", words.join(" ")).into());
    }
    Ok(said)
}

/// A host daemon and a paired laptop, two homes on this machine, joined by a local `yi relay`.
pub(crate) struct Pair {
    pub(crate) laptop: std::path::PathBuf,
    pub(crate) host: std::path::PathBuf,
    pub(crate) socket: String,
    pub(crate) name: String,
    /// The relay, then the daemon.
    pub(crate) guards: [crate::reaped::Reaped; 2],
}

fn paired_through_a_local_relay(short: &Scratch) -> Result<Pair, Box<dyn Error>> {
    paired_with(short, yi_command)
}

/// [`paired_through_a_local_relay`] with the host's daemon started by `daemon`, given its home.
pub(crate) fn paired_with(
    short: &Scratch,
    daemon: impl FnOnce(&std::path::Path) -> std::process::Command,
) -> Result<Pair, Box<dyn Error>> {
    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    let url = format!("127.0.0.1:{port}");
    let (host, laptop) = (short.join("host"), short.join("laptop"));
    for home in [&host, &laptop] {
        std::fs::create_dir_all(home.join(".yi"))?;
        let config = format!(r#"{{"relay": {{"url": "{url}"}}}}"#);
        std::fs::write(home.join(".yi/config.json"), config)?;
    }
    let quiet = std::process::Stdio::null;
    let relay = yi_command(&host)
        .args(["relay", &url])
        .stdout(quiet())
        .stderr(quiet())
        .spawn()?;
    let relay = crate::reaped::Reaped(relay);
    let flags = ["--model", "faux/faux-1", "--relay"];
    let (daemon, socket) = crate::daemon::spawn_daemon_from(daemon(&host), short, &host, &flags)?;
    let daemon = crate::reaped::Reaped(daemon);
    let socket = socket.display().to_string();
    let status = ["daemon", "status", "--socket", &socket];
    let soon = || std::time::Instant::now() + std::time::Duration::from_secs(20);
    let reached = || Ok(run(&host, &status)?.contains("relay: waiting at"));
    crate::serve_daemon::wait_until(soon(), reached).map_err(|_| {
        let row = run(&host, &status).unwrap_or_default();
        format!("the daemon never reached the relay: {row}")
    })?;
    let shown = run(&host, &["daemon", "pair", "code", "--socket", &socket])?;
    let code = shown.split_whitespace().nth(2).ok_or("no code shown")?;
    let last = if code.ends_with('Z') { "Y" } else { "Z" };
    let wrong = format!(
        "{}{last}",
        code.get(..code.len().saturating_sub(1))
            .ok_or("a short code")?
    );
    // Incident: `daemon pair` prints the code before the host's wait reaches the relay, so a
    // guess sent at once can find no host there; that refusal spends no try, so guess again.
    let mut told = String::new();
    let heard = || {
        let refused = run(&laptop, &["host", "pair", &wrong]).map_err(|why| why.to_string());
        told = refused.err().ok_or("a wrong secret paired")?;
        Ok(!told.contains("no host is waiting under this id"))
    };
    crate::serve_daemon::wait_until(soon(), heard).map_err(|_| "the host never waited")?;
    assert!(
        told.contains("the code did not match; 2 tries left"),
        "{told}"
    );
    drop(relay);
    let relay = yi_command(&host)
        .args(["relay", &url])
        .stdout(quiet())
        .stderr(quiet())
        .spawn()?;
    let relay = crate::reaped::Reaped(relay);
    let mut paired = None;
    let again = || {
        paired = run(&laptop, &["host", "pair", code]).ok();
        Ok(paired.is_some())
    };
    crate::serve_daemon::wait_until(soon(), again).map_err(|_| "the host never waited again")?;
    let paired = paired.ok_or("the host never waited again")?;
    let name = paired
        .strip_prefix("Paired with ")
        .and_then(|rest| rest.split(" (").next())
        .ok_or(format!("not paired: {paired}"))?
        .to_owned();
    Ok(Pair {
        laptop,
        host,
        socket,
        name,
        guards: [relay, daemon],
    })
}

/// The laptop's `yi host connect`: lines in on stdin, lines out through a channel.
pub(crate) struct Connection {
    pub(crate) stdin: std::process::ChildStdin,
    pub(crate) lines: std::sync::mpsc::Receiver<String>,
    child: crate::reaped::Reaped,
}

impl Connection {
    pub(crate) fn open(pair: &Pair) -> Result<Self, Box<dyn Error>> {
        let mut connect = yi_command(&pair.laptop)
            .args(["host", "connect", &pair.name])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        let stdin = connect.stdin.take().ok_or("no stdin")?;
        let stdout = connect.stdout.take().ok_or("no stdout")?;
        let (tx, lines) = std::sync::mpsc::channel();
        crate::threads::spawn(move || {
            use std::io::BufRead;
            let mut reader = std::io::BufReader::new(stdout);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            stdin,
            lines,
            child: crate::reaped::Reaped(connect),
        })
    }

    fn ask(&mut self, id: u32, method: &str, params: &str) -> Result<String, Box<dyn Error>> {
        use std::io::Write;
        let request =
            format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{params}}}"#);
        writeln!(self.stdin, "{request}")?;
        let line = self
            .lines
            .recv_timeout(std::time::Duration::from_secs(20))?;
        Ok(line)
    }
}

/// Dies when a host and a laptop, two processes on this machine, cannot pair and speak ACP
/// through a local `yi relay`, which is the road a host made from yi-host has to the laptop.
#[test]
fn a_laptop_pairs_and_speaks_acp_to_a_host_through_a_local_yi_relay() -> Result<(), Box<dyn Error>>
{
    let short = Scratch::new("yh-p")?;
    let pair = paired_through_a_local_relay(&short)?;
    let line = Connection::open(&pair)?.ask(1, "initialize", r#"{"protocolVersion":2}"#)?;
    assert!(
        line.contains(r#""id":1"#) && line.contains(r#""result""#),
        "{line}"
    );
    // The link under a square pairs a laptop again with nothing typed and no relay read, once;
    // another home here would take the same machine name, which the host refuses.
    let shown = run(&pair.host, &["daemon", "pair", "--socket", &pair.socket])?;
    let link = shown
        .split_whitespace()
        .find(|part| part.starts_with("yi://pair/"));
    let link = link.ok_or(format!("no link: {shown}"))?;
    let second = &pair.laptop;
    std::fs::remove_file(second.join(".yi/config.json"))?;
    let in_argv = run(second, &["host", "pair", link]).map_err(|why| why.to_string());
    let in_argv = in_argv.err().ok_or("a link was taken from argv")?;
    assert!(
        in_argv.contains("paste the link at its prompt"),
        "{in_argv}"
    );
    let paired = pasted(second, link)?;
    assert!(paired.contains("Paired with "), "{paired}");
    let again = pasted(second, link).map_err(|why| why.to_string());
    let again = again.err().ok_or("one link paired twice")?;
    assert!(
        again.contains("no host is waiting under this id"),
        "{again}"
    );
    Ok(())
}

/// Dies when a paired device can make the host start an app on its own screen, or when
/// `yi daemon unpair` leaves the device's open connection alive or its next connect allowed.
#[test]
fn a_paired_device_cannot_open_an_app_and_unpair_cuts_its_live_connection()
-> Result<(), Box<dyn Error>> {
    let short = Scratch::new("yh-u")?;
    let pair = paired_through_a_local_relay(&short)?;
    let mut live = Connection::open(&pair)?;
    let opened = live.ask(1, "_yi/open", r#"{"name":"copier","text":"x"}"#)?;
    let sentence = format!("refused for {}, a paired device", pair.name);
    assert!(opened.contains(&sentence), "{opened}");
    let mut idle = Connection::open(&pair)?;
    idle.ask(1, "_yi/open", r#"{"name":"copier","text":"x"}"#)?;
    let said = run(
        &pair.host,
        &["daemon", "unpair", &pair.name, "--socket", &pair.socket],
    )?;
    assert!(said.contains("closed 2 open connection"), "{said}");
    // Its stdin is still open and nobody types, which is how an app leaves it.
    crate::serve_signals::exit_within(&mut idle.child.0, std::time::Duration::from_secs(10))
        .map_err(|why| format!("`yi host connect` outlived the host: {why}"))?;
    // A local client is answered to any `_yi/open`, so no answer means the line was never run.
    let request =
        r#"{"jsonrpc":"2.0","id":2,"method":"_yi/open","params":{"name":"copier","text":"x"}}"#;
    // A refused write says the same: nobody carries the line any more.
    let _ = std::io::Write::write_all(&mut live.stdin, format!("{request}\n").as_bytes());
    let wait = std::time::Duration::from_secs(5);
    let heard: Vec<String> = std::iter::from_fn(|| live.lines.recv_timeout(wait).ok()).collect();
    assert!(
        !heard.iter().any(|line| line.contains(r#""id":2"#)),
        "the unpaired device still hears the host: {heard:?}"
    );
    let twice = yi_command(&pair.host)
        .args(["daemon", "unpair", &pair.name, "--socket", &pair.socket])
        .output()?;
    let said = text(&twice);
    assert!(!twice.status.success(), "{said}");
    assert!(
        said.contains(&format!("no client named {} is paired", pair.name)),
        "{said}"
    );
    assert!(said.contains("closed 0 open connection"), "{said}");
    let again = yi_command(&pair.laptop)
        .args(["host", "connect", &pair.name])
        .output()?;
    assert!(!again.status.success(), "{}", text(&again));
    Ok(())
}

/// The bodies a gateway on this machine receives, each answered 200.
fn gateway() -> Result<(String, std::sync::mpsc::Receiver<String>), Box<dyn Error>> {
    use std::io::{BufRead, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let url = format!("http://{}/v1/push", listener.local_addr()?);
    let (said, bodies) = std::sync::mpsc::channel();
    crate::threads::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = std::io::BufReader::new(stream);
            let (mut length, mut header) = (0, String::new());
            while reader.read_line(&mut header).unwrap_or(0) > 2 {
                if let Some(value) = header.to_ascii_lowercase().strip_prefix("content-length:") {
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

impl Connection {
    /// Sends one request and reads past notifications to its answer.
    fn answer(&mut self, id: u32, method: &str, params: &str) -> Result<String, Box<dyn Error>> {
        let mut line = self.ask(id, method, params)?;
        let needle = format!(r#""id":{id}"#);
        while !line.contains(&needle) {
            line = self
                .lines
                .recv_timeout(std::time::Duration::from_secs(30))?;
        }
        Ok(line)
    }
}

/// Dies when a run that ends with no client attached reaches no registered phone, reaches it
/// twice, or drops the session's name or carries any field past the six of the body.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_paired_phone_is_pushed_once_when_a_session_nobody_watches_finishes()
-> Result<(), Box<dyn Error>> {
    let short = Scratch::new("yh-push")?;
    let (url, bodies) = gateway()?;
    let pair = paired_through_a_local_relay(&short)?;
    let mut phone = Connection::open(&pair)?;
    phone.answer(1, "initialize", r#"{"protocolVersion":2}"#)?;
    let register = format!(r#"{{"gateway":"{url}","token":"t-phone","environment":"sandbox"}}"#);
    let taken = phone.answer(2, "_yi/push_register", &register)?;
    assert!(taken.contains(r#""result""#), "{taken}");
    drop(phone);
    let repo = short.join("repo");
    std::fs::create_dir_all(&repo)?;
    let session = crate::serve_daemon::mailed_session(&short.join("sessions"), &repo)?;
    let body = bodies.recv_timeout(std::time::Duration::from_secs(90))?;
    let body: serde_json::Value = serde_json::from_str(&body)?;
    let fields: Vec<&String> = body.as_object().ok_or("not an object")?.keys().collect();
    assert_eq!(
        fields,
        [
            "token",
            "environment",
            "host",
            "sessionId",
            "sessionName",
            "kind"
        ],
        "{body}"
    );
    assert_eq!(body["sessionId"], session.as_str());
    assert_eq!(body["sessionName"], "sleeper");
    assert_eq!(body["host"], pair.name.as_str());
    assert_eq!(body["kind"], "done");
    let wait = std::time::Duration::from_secs(25);
    assert!(
        bodies.recv_timeout(wait).is_err(),
        "a second post for one turn"
    );
    let status = run(&pair.host, &["daemon", "status", "--socket", &pair.socket])?;
    assert!(status.contains(": the last post was delivered"), "{status}");
    Ok(())
}
