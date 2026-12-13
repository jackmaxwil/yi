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

/// Dies when a host whose relay is out of reach still shows a code nobody can use.
#[test]
fn a_host_that_cannot_reach_its_relay_says_so_instead_of_showing_a_code()
-> Result<(), Box<dyn Error>> {
    let short = Scratch::new("yh-r")?;
    let home = short.join("home");
    std::fs::create_dir_all(home.join(".yi"))?;
    std::fs::write(
        home.join(".yi/config.json"),
        r#"{"relay": {"url": "127.0.0.1:9"}}"#,
    )?;
    let flags = ["--model", "faux/faux-1", "--relay"];
    let (daemon, socket) = crate::daemon::spawn_daemon_with(&short, &home, &flags)?;
    let _daemon = crate::reaped::Reaped(daemon);
    let socket = socket.display().to_string();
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

fn run(home: &std::path::Path, words: &[&str]) -> Result<String, Box<dyn Error>> {
    let out = yi_command(home).args(words).output()?;
    let said = text(&out);
    if !out.status.success() {
        return Err(format!("yi {}: {said}", words.join(" ")).into());
    }
    Ok(said)
}

/// A host daemon and a paired laptop, two homes on this machine, joined by a local `yi relay`.
struct Pair {
    laptop: std::path::PathBuf,
    host: std::path::PathBuf,
    socket: String,
    name: String,
    _guards: [crate::reaped::Reaped; 2],
}

fn paired_through_a_local_relay(short: &Scratch) -> Result<Pair, Box<dyn Error>> {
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
    let (daemon, socket) = crate::daemon::spawn_daemon_with(short, &host, &flags)?;
    let daemon = crate::reaped::Reaped(daemon);
    let socket = socket.display().to_string();
    let status = ["daemon", "status", "--socket", &socket];
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !run(&host, &status)?.contains("relay: waiting at") {
        if std::time::Instant::now() > deadline {
            return Err(format!(
                "the daemon never reached the relay: {}",
                run(&host, &status)?
            )
            .into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let shown = run(&host, &["daemon", "pair", "code", "--socket", &socket])?;
    let code = shown.split_whitespace().nth(2).ok_or("no code shown")?;
    let last = if code.ends_with('Z') { "Y" } else { "Z" };
    let wrong = format!(
        "{}{last}",
        code.get(..code.len().saturating_sub(1))
            .ok_or("a short code")?
    );
    let refused = run(&laptop, &["host", "pair", &wrong]).map_err(|why| why.to_string());
    let told = refused.err().ok_or("a wrong secret paired")?;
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
    let back = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let paired = loop {
        match run(&laptop, &["host", "pair", code]) {
            Err(_) if std::time::Instant::now() < back => {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            Err(why) => return Err(format!("the host never waited again: {why}").into()),
            Ok(paired) => break paired,
        }
    };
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
        _guards: [relay, daemon],
    })
}

/// The laptop's `yi host connect`: lines in on stdin, lines out through a channel.
struct Connection {
    stdin: std::process::ChildStdin,
    lines: std::sync::mpsc::Receiver<String>,
    _child: crate::reaped::Reaped,
}

impl Connection {
    fn open(pair: &Pair) -> Result<Self, Box<dyn Error>> {
        let mut connect = yi_command(&pair.laptop)
            .args(["host", "connect", &pair.name])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        let stdin = connect.stdin.take().ok_or("no stdin")?;
        let stdout = connect.stdout.take().ok_or("no stdout")?;
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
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
            _child: crate::reaped::Reaped(connect),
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
    let said = run(
        &pair.host,
        &["daemon", "unpair", &pair.name, "--socket", &pair.socket],
    )?;
    assert!(said.contains("closed 1 open connection"), "{said}");
    // A local client is answered to any `_yi/open`, so no answer means the line was never run.
    let request =
        r#"{"jsonrpc":"2.0","id":2,"method":"_yi/open","params":{"name":"copier","text":"x"}}"#;
    std::io::Write::write_all(&mut live.stdin, format!("{request}\n").as_bytes())?;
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
