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
