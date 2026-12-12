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

fn run(home: &std::path::Path, words: &[&str]) -> Result<String, Box<dyn Error>> {
    let out = yi_command(home).args(words).output()?;
    let said = text(&out);
    if !out.status.success() {
        return Err(format!("yi {}: {said}", words.join(" ")).into());
    }
    Ok(said)
}

/// Dies when a host and a laptop, two processes on this machine, cannot pair and speak ACP
/// through a local `yi relay`, which is the road a host made from yi-host has to the laptop.
#[test]
fn a_laptop_pairs_and_speaks_acp_to_a_host_through_a_local_yi_relay() -> Result<(), Box<dyn Error>>
{
    use std::io::{BufRead, Write};
    let short = Scratch::new("yh-p")?;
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
    let (daemon, socket) = crate::daemon::spawn_daemon_with(&short, &host, &flags)?;
    let _daemon = crate::reaped::Reaped(daemon);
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
    let shown = run(&host, &["daemon", "pair", "--socket", &socket])?;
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
    let _relay = crate::reaped::Reaped(relay);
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
        .ok_or(format!("not paired: {paired}"))?;
    let mut connect = yi_command(&laptop)
        .args(["host", "connect", name])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    let mut stdin = connect.stdin.take().ok_or("no stdin")?;
    let stdout = connect.stdout.take().ok_or("no stdout")?;
    let _connect = crate::reaped::Reaped(connect);
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":2}}}}"#
    )?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx.recv_timeout(std::time::Duration::from_secs(20))?;
    assert!(
        line.contains(r#""id":1"#) && line.contains(r#""result""#),
        "{line}"
    );
    Ok(())
}
