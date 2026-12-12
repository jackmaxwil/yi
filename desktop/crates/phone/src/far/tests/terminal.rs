//! A far terminal against the frames a real `yi serve` sent for one: what is typed goes to the
//! host and runs nothing here, output is drawn once and in order, and lost output is said.

use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use serde_json::Value;
use yd_core::feed::{FeedStatus, SourceCmd, TERMINAL};
use yd_core::ids::{RowId, ThreadId};
use yd_core::inbox::{Inbox, inbox};
use yd_core::model::Model;
use yd_core::wire::client::{Client, Config, Link, Stream};
use yd_core::wire::event::Down;
use yd_sources::browser::decoded;
use yd_sources::pty::Screen;

use super::{Check, Host, SESSION};
use crate::far;

/// Written by `tools/fixtures/far_terminal.py` against `yi serve` on `faux/faux-1`.
const RECORDED: &str = include_str!("../../../../../fixtures/wire/far-terminal.jsonl");
const TAB: u32 = 3;

/// The recorded host's frames with its shell named as this tab names it.
fn recorded() -> Result<Vec<(bool, Value)>, serde_json::Error> {
    let text = RECORDED.replace("\"t1\"", "\"tab-3\"");
    let rows = text.lines().map(|line| {
        let row: Value = serde_json::from_str(line)?;
        Ok((row["dir"] == "send", row["frame"].clone()))
    });
    rows.collect()
}

/// A host that answers a terminal's calls as the recording did and, after an input, sends the
/// output frames at `after_input` (indexes among the recording's `_yi/pty` frames).
#[derive(Clone)]
struct Shelled {
    hello: Value,
    frames: Vec<(bool, Value)>,
    after_input: Vec<usize>,
    heard: Sender<Value>,
}

impl Shelled {
    fn serve(&self, stream: &UnixStream) -> Option<()> {
        let mut to = stream.try_clone().ok()?;
        let output: Vec<&Value> = (self.frames.iter())
            .filter(|(_, frame)| frame["method"] == "_yi/pty")
            .map(|(_, frame)| frame)
            .collect();
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            let asked: Value = serde_json::from_str(&line).ok()?;
            let method = asked["method"].as_str().unwrap_or_default().to_owned();
            self.heard.send(asked.clone()).ok();
            let mut answer = match method.as_str() {
                "initialize" => self.hello.clone(),
                _ => {
                    let call =
                        (self.frames.iter()).find(|(sent, f)| *sent && f["method"] == method);
                    let Some((_, call)) = call else { continue };
                    let reply = |(sent, f): &&(bool, Value)| !sent && f["id"] == call["id"];
                    self.frames.iter().find(reply)?.1.clone()
                }
            };
            answer["id"] = asked["id"].clone();
            writeln!(to, "{answer}").ok()?;
            if method == "_yi/pty_input" {
                for at in &self.after_input {
                    writeln!(to, "{}", output.get(*at)?).ok()?;
                }
            }
        }
        Some(())
    }
}

impl Link for Shelled {
    fn open(&mut self) -> Result<Stream, Down> {
        let failed = |error: std::io::Error| Down::Closed(error.to_string());
        let (ours, theirs) = UnixStream::pair().map_err(failed)?;
        let host = self.clone();
        std::thread::spawn(move || host.serve(&theirs));
        let (read, shut) = (
            ours.try_clone().map_err(failed)?,
            ours.try_clone().map_err(failed)?,
        );
        Ok(Stream {
            read: Box::new(read),
            write: Box::new(ours),
            close: Arc::new(move || drop(shut.shutdown(Shutdown::Both))),
        })
    }

    fn far(&self) -> Option<String> {
        Some("studio".to_owned())
    }
}

/// One far terminal tab running against the recorded host.
struct Tab {
    screen: Screen,
    cmds: std::sync::mpsc::SyncSender<SourceCmd>,
    heard: Receiver<Value>,
    inbox: Inbox,
    model: Model,
    _client: Client,
}

fn tab(after_input: &[usize]) -> Result<Tab, Box<dyn std::error::Error>> {
    let (heard, said) = channel();
    let hello = Host::recorded(Path::new("/nowhere"), Some("studio"))?
        .0
        .hello;
    let host = Shelled {
        hello,
        frames: recorded()?,
        after_input: after_input.to_vec(),
        heard,
    };
    let (sender, inbox) = inbox(|| {});
    let config = Config {
        link: Box::new(host),
        poll: None,
        client: "yi-phone",
    };
    let client = Client::spawn(config, sender.clone(), yd_sources::server::clock())?;
    let far = far::Host::new(client.asker());
    far.aim(Some(ThreadId::new(SESSION)));
    let screen = Screen::new(24, 80);
    let (cmds, asks) = std::sync::mpsc::sync_channel(16);
    let (shared, out) = (screen.clone(), sender.feed(TERMINAL.instance(TAB)));
    std::thread::spawn(move || far::terminal(&far, TAB, &shared, out, asks).ok());
    Ok(Tab {
        screen,
        cmds,
        heard: said,
        inbox,
        model: Model::default(),
        _client: client,
    })
}

impl Tab {
    fn until(&mut self, what: &str, done: impl Fn(&str, &Model) -> bool) -> Check {
        let began = Instant::now();
        loop {
            self.inbox.drain(&mut self.model);
            if done(&self.screen.text(), &self.model) {
                return Ok(());
            }
            if began.elapsed() > Duration::from_secs(20) {
                return Err(format!("never: {what}; the screen: {:?}", self.screen.text()).into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// Dies with a terminal that runs on the phone, or one that types into nothing: the typed line
/// goes to the host as bytes for this tab's shell in the shown session, the host's own output
/// is what the screen shows, and the command made nothing on this machine.
#[test]
fn what_is_typed_goes_to_the_hosts_shell_and_runs_nothing_here() -> Check {
    let scratch = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/far-scratch/terminal");
    std::fs::create_dir_all(&scratch)?;
    let marker = scratch.join("ran-here");
    let _stale = std::fs::remove_file(&marker);
    let typed = format!("touch {}\n", marker.display());
    let mut tab = tab(&[0, 1])?;
    tab.cmds.send(SourceCmd::Resize { cols: 80, rows: 24 })?;
    tab.cmds
        .send(SourceCmd::Input(typed.clone().into_bytes()))?;
    tab.until("the host's output is drawn", |screen, _| {
        screen.contains("host-42")
    })?;
    let shown = tab.screen.text();
    assert_eq!(shown.matches("host-42").count(), 1, "{shown}");
    let calls: Vec<Value> = tab.heard.try_iter().collect();
    let of = |method: &str| calls.iter().find(|call| call["method"] == method);
    let opened = of("_yi/pty_open").ok_or("no open")?;
    assert_eq!(opened["params"]["sessionId"], SESSION);
    assert_eq!(opened["params"]["terminalId"], "tab-3");
    assert_eq!(
        opened["params"].get("after"),
        None,
        "a first open asks for all the host kept"
    );
    let input = of("_yi/pty_input").ok_or("the typed line never reached the host")?;
    let data = input["params"]["data"].as_str().ok_or("no data")?;
    assert_eq!(decoded(data)?, typed.as_bytes(), "the host got the bytes");
    assert_eq!(input["params"]["terminalId"], "tab-3");
    assert!(!marker.exists(), "the command ran on this machine");
    let table = tab.model.tables.get(TERMINAL.instance(TAB));
    assert_eq!(table.map(|t| t.status().clone()), Some(FeedStatus::Live));
    Ok(())
}

/// Dies with lost output drawn as if nothing were missing, or kept output drawn twice: the
/// host's frames at bytes 0 and 61 leave 41 unsent, and a whole replay after them adds nothing.
#[test]
fn output_that_never_came_is_said_in_a_row_and_a_replay_draws_nothing_twice() -> Check {
    let mut tab = tab(&[0, 2, 3, 4])?;
    tab.cmds.send(SourceCmd::Input(b"x".to_vec()))?;
    tab.until("the shell's end is said", |_, model| {
        let table = model.tables.get(TERMINAL.instance(TAB));
        table.is_some_and(|t| *t.status() == FeedStatus::Offline)
    })?;
    let shown = tab.screen.text();
    let cut = "[… 41 bytes of output were not kept: the host keeps a terminal's last 256 KiB";
    assert!(shown.contains(cut), "{shown}");
    assert!(
        !shown.contains("host-42"),
        "the replay was drawn over the gap: {shown}"
    );
    assert_eq!(shown.matches("echo host-$((6*7))").count(), 1, "{shown}");
    let table = tab.model.tables.get(TERMINAL.instance(TAB));
    let row = table.and_then(|t| t.find(&RowId::new("shell")));
    assert_eq!(row.and_then(|row| row.words("exit")), Some("unknown"));
    Ok(())
}
