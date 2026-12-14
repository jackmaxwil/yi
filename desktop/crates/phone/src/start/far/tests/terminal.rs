//! A far terminal against the frames a real `yi serve` sent for one: what is typed goes to the
//! host and runs nothing here, output is drawn once and in order, and lost output is said.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yd_core::feed::{FeedStatus, SourceCmd, TERMINAL};
use yd_core::ids::{RowId, ThreadId};
use yd_core::inbox::{Inbox, inbox};
use yd_core::model::Model;
use yd_core::wire::client::{Client, Config, UnixLink};
use yd_sources::browser::decoded;
use yd_sources::pty::Screen;

use super::{Check, FILES_RECORDED, Host};
use crate::start::far;

/// Written by `tools/fixtures/far_terminal.py` against `yi serve` on `faux/faux-1`.
const RECORDED: &str = include_str!("../../../../../../fixtures/wire/far-terminal.jsonl");
const TAB: u32 = 3;
/// The session the terminal recording was made on.
const SESSION: &str = "01a2b0f4-7c1e-7d55-9a41-3f6c2d9e8b10";

/// The recorded host's frames; the device that recorded them named its shell as this tab does.
fn recorded() -> Result<Vec<(bool, Value)>, serde_json::Error> {
    let rows = RECORDED.lines().map(|line| {
        let row: Value = serde_json::from_str(line)?;
        Ok((row["dir"] == "send", row["frame"].clone()))
    });
    rows.collect()
}

/// A host that answers a terminal's calls as the recording did and, after an input, sends the
/// output frames at `after_input` (indexes among the recording's `_yi/pty` frames).
struct Shelled {
    hello: Value,
    frames: Vec<(bool, Value)>,
    after_input: Vec<usize>,
    /// The host no longer runs the shell: an open that reads on is refused as it was recorded.
    gone: bool,
    /// The byte a plain open is answered from: past 0 for a shell found already running.
    from: u64,
    /// The host's Yi predates shells: every `_yi/pty_*` call is an unknown method.
    old: bool,
    /// Plain opens still to refuse, as a host whose shell could not spawn refuses one.
    refusing: Arc<AtomicU64>,
    heard: Sender<Value>,
}

impl Shelled {
    /// Answers lines until the client hangs up or one cannot be answered.
    fn serve(&self, stream: &UnixStream) {
        let Ok(mut to) = stream.try_clone() else {
            return;
        };
        let lines = BufReader::new(stream).lines().map_while(Result::ok);
        for line in lines {
            if self.answer(&line, &mut to).is_none() {
                return;
            }
        }
    }

    /// The recorded reply to one call, then the output frames an input brings.
    fn answer(&self, line: &str, to: &mut UnixStream) -> Option<()> {
        let asked: Value = serde_json::from_str(line).ok()?;
        let method = asked["method"].as_str().unwrap_or_default();
        self.heard.send(asked.clone()).ok();
        let reads_on = asked["params"].get("after").is_some();
        if self.old && method.starts_with("_yi/pty") {
            let error = json!({"code": -32601, "message": format!("unknown method {method}")});
            let said = json!({"jsonrpc": "2.0", "id": asked["id"], "error": error});
            return writeln!(to, "{said}").ok();
        }
        let fresh = method == "_yi/pty_open" && !reads_on;
        if fresh && self.refusing.load(Ordering::SeqCst) > 0 {
            self.refusing.fetch_sub(1, Ordering::SeqCst);
            let error =
                json!({"code": -32603, "message": "the shell could not start: fork failed"});
            let said = json!({"jsonrpc": "2.0", "id": asked["id"], "error": error});
            return writeln!(to, "{said}").ok();
        }
        let reply = |call: &Value| {
            let of = |(sent, f): &&(bool, Value)| !sent && f["id"] == call["id"];
            self.frames.iter().find(of).map(|(_, reply)| reply.clone())
        };
        let calls = self.frames.iter().filter(|(sent, call)| {
            let same = call["params"].get("after").is_some() == reads_on;
            *sent && call["method"] == method && same
        });
        let refused = self.gone && reads_on;
        let mut replies = calls.filter_map(|(_, call)| reply(call));
        let recorded = replies.find(|reply| reply.get("error").is_some() == refused);
        let hello = (method == "initialize").then(|| self.hello.clone());
        // A call the recording does not hold gets no answer, as from a host that lacks the verb.
        let Some(mut answer) = hello.or(recorded) else {
            return Some(());
        };
        answer["id"] = asked["id"].clone();
        if method == "_yi/pty_open" && !reads_on && self.from > 0 {
            (answer["result"]["seq"], answer["result"]["started"]) =
                (self.from.into(), false.into());
        }
        writeln!(to, "{answer}").ok()?;
        let output = (self.frames.iter()).filter(|(_, frame)| frame["method"] == "_yi/pty");
        let output: Vec<&Value> = output.map(|(_, frame)| frame).collect();
        let after = (method == "_yi/pty_input").then_some(self.after_input.as_slice());
        after
            .unwrap_or_default()
            .iter()
            .try_for_each(|at| writeln!(to, "{}", output.get(*at)?).ok())
    }
}

/// Serves `host` on a socket of its own, which the app's own link dials as it dials a daemon.
fn listening(host: Shelled) -> std::io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("yi-far-terminal-{}-{n}.sock", std::process::id());
    let socket = std::env::temp_dir().join(name);
    let _stale = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)?;
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            host.serve(&stream);
        }
    });
    Ok(socket)
}

/// One far terminal tab running against the recorded host.
struct Tab {
    screen: Screen,
    cmds: std::sync::mpsc::SyncSender<SourceCmd>,
    heard: Receiver<Value>,
    inbox: Inbox,
    model: Model,
    refusing: Arc<AtomicU64>,
    _client: Client,
    socket: PathBuf,
}

impl Drop for Tab {
    fn drop(&mut self) {
        let _gone = std::fs::remove_file(&self.socket);
    }
}

fn tab(after_input: &[usize], gone: bool) -> Result<Tab, Box<dyn std::error::Error>> {
    tab_from(after_input, gone, 0, false)
}

fn tab_from(
    after_input: &[usize],
    gone: bool,
    from: u64,
    old: bool,
) -> Result<Tab, Box<dyn std::error::Error>> {
    let (heard, said) = channel();
    let refusing = Arc::new(AtomicU64::new(0));
    let hello = Host::recorded(FILES_RECORDED, Path::new("/nowhere"), Some("studio"))?.hello;
    let host = Shelled {
        hello,
        frames: recorded()?,
        after_input: after_input.to_vec(),
        gone,
        from,
        old,
        refusing: Arc::clone(&refusing),
        heard,
    };
    let socket = listening(host)?;
    let (sender, inbox) = inbox(|| {});
    let config = Config {
        link: Box::new(UnixLink::new(socket.clone(), None)),
        poll: None,
        client: "yi-phone",
    };
    let client = Client::spawn(config, sender.clone(), yd_sources::server::clock())?;
    let far = far::Host::new(client.asker(), "studio".to_owned());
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
        refusing,
        _client: client,
        socket,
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

/// Dies with a terminal that runs on the phone, or one that types into nothing: the typed bytes
/// go to this tab's shell on the host, whose output is drawn, and nothing is made on this machine.
#[test]
fn what_is_typed_goes_to_the_hosts_shell_and_runs_nothing_here() -> Check {
    let scratch = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/far-scratch/terminal");
    std::fs::create_dir_all(&scratch)?;
    let marker = scratch.join("ran-here");
    let _stale = std::fs::remove_file(&marker);
    let typed = format!("touch {}\n", marker.display());
    let mut tab = tab(&[0, 1, 2], false)?;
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
    let mut tab = tab(&[0, 3, 4, 5], false)?;
    tab.cmds.send(SourceCmd::Input(b"x".to_vec()))?;
    tab.until("the shell's end is said", |_, model| {
        let table = model.tables.get(TERMINAL.instance(TAB));
        table.is_some_and(|t| *t.status() == FeedStatus::Offline)
    })?;
    let shown = tab.screen.text();
    let cut = "[… 41 bytes of output were dropped here: this client fell more than 256 frames";
    assert!(shown.contains(cut), "{shown}");
    assert!(
        !shown.contains("host-42"),
        "the replay was drawn over the gap: {shown}"
    );
    assert_eq!(shown.matches("echo host-$((6*7))").count(), 1, "{shown}");
    assert!(shown.contains(far::ENDED_ROW.trim()), "{shown}");
    let table = tab.model.tables.get(TERMINAL.instance(TAB));
    let row = table.and_then(|t| t.find(&RowId::new("shell")));
    assert_eq!(row.and_then(|row| row.words("exit")), Some("unknown"));
    Ok(())
}

/// Dies with a shell put back behind the person: the timer's open of an ended shell is refused
/// and said in a row; only a key starts another, said as new, and that key is not typed into it.
#[test]
fn a_shell_that_ended_is_replaced_only_on_a_key_and_said_as_new() -> Check {
    let mut tab = tab(&[], true)?;
    tab.cmds.send(SourceCmd::Resize { cols: 80, rows: 24 })?;
    tab.until("the timer's open is refused", |screen, model| {
        let table = model.tables.get(TERMINAL.instance(TAB));
        let offline = table.is_some_and(|t| *t.status() == FeedStatus::Offline);
        offline && screen.contains(far::ENDED_ROW.trim())
    })?;
    std::thread::sleep(far::ATTACH_EVERY + Duration::from_millis(500));
    let before: Vec<Value> = tab.heard.try_iter().collect();
    let opens = |calls: &[Value]| -> Vec<bool> {
        let opens = calls.iter().filter(|call| call["method"] == "_yi/pty_open");
        opens
            .map(|call| call["params"].get("after").is_some())
            .collect()
    };
    assert_eq!(
        opens(&before),
        [false, true],
        "one open, one that reads on, then none"
    );
    let reads_on = before
        .iter()
        .find(|call| call["params"].get("after").is_some());
    let sized = reads_on.map(|call| call["params"].get("cols").or(call["params"].get("rows")));
    assert_eq!(sized, Some(None), "an attach that reads on names no size");
    tab.cmds.send(SourceCmd::Input(b"rm -rf x\n".to_vec()))?;
    tab.until("the new shell is said", |screen, model| {
        let table = model.tables.get(TERMINAL.instance(TAB));
        let live = table.is_some_and(|t| *t.status() == FeedStatus::Live);
        live && screen.contains(far::NEW_ROW.trim())
    })?;
    let after: Vec<Value> = tab.heard.try_iter().collect();
    assert_eq!(
        opens(&after),
        [false],
        "the key asked for a shell without reading on"
    );
    let typed = after.iter().any(|call| call["method"] == "_yi/pty_input");
    assert!(
        !typed,
        "the key that asked for a new shell was typed into it"
    );
    Ok(())
}

/// Dies with a tab that reads on into another shell under its name: the host answers a read-on
/// attach from a byte before those drawn, so the tab says the shell ended and draws no more.
#[test]
fn a_read_on_answered_from_an_earlier_byte_is_another_shell_and_said_as_ended() -> Check {
    let mut tab = tab(&[0, 1, 2], false)?;
    tab.cmds.send(SourceCmd::Resize { cols: 80, rows: 24 })?;
    tab.cmds.send(SourceCmd::Input(b"x".to_vec()))?;
    tab.until("the host's output is drawn", |screen, _| {
        screen.contains("host-42")
    })?;
    tab.until("the timer's attach finds another shell", |screen, model| {
        let table = model.tables.get(TERMINAL.instance(TAB));
        let offline = table.is_some_and(|t| *t.status() == FeedStatus::Offline);
        offline && screen.contains(far::ENDED_ROW.trim())
    })?;
    let calls: Vec<Value> = tab.heard.try_iter().collect();
    let read_on = calls
        .iter()
        .find(|call| call["params"].get("after").is_some());
    let after = read_on.and_then(|call| call["params"]["after"].as_u64());
    assert_eq!(
        after,
        Some(61),
        "it read on from the 61 bytes drawn; the host answered byte 0"
    );
    Ok(())
}

/// Dies with this client's own dropped frames blamed on the host: of 100 bytes missing before a
/// frame, the 60 the host says it no longer keeps and the 40 that never arrived get a row each.
#[test]
fn the_hosts_gap_and_this_clients_own_drop_are_each_said_as_what_they_are() -> Check {
    let screen = Screen::new(24, 80);
    let (sender, _inbox) = inbox(|| {});
    let out = sender.feed(TERMINAL.instance(TAB));
    let (drawn, ended) = (AtomicU64::new(0), AtomicBool::new(false));
    let frame = serde_json::json!({"terminalId": "tab-3", "seq": 100, "data": "", "gap": 60});
    far::terminal::draw(&frame, "tab-3", &screen, (&drawn, &ended), &out)?;
    let shown = screen.text();
    let kept = "[… 60 bytes of output were not kept: the host keeps a terminal's last 256 KiB";
    let dropped = "[… 40 bytes of output were dropped here: this client fell more than 256 frames";
    assert!(shown.contains(kept), "{shown}");
    assert!(shown.contains(dropped), "{shown}");
    assert_eq!(drawn.load(Ordering::Relaxed), 100);
    Ok(())
}

/// Dies with a shell found already running drawn under a row that blames this client: the host
/// answers the first open from byte 61, its next frame starts there, and nothing was dropped.
#[test]
fn a_shell_found_running_is_drawn_from_where_the_host_starts_with_no_drop_row() -> Check {
    let mut tab = tab_from(&[3], false, 61, false)?;
    tab.cmds.send(SourceCmd::Resize { cols: 80, rows: 24 })?;
    tab.cmds.send(SourceCmd::Input(b"x".to_vec()))?;
    tab.until("the frame at byte 61 is drawn", |screen, _| {
        screen.contains('$')
    })?;
    let shown = tab.screen.text();
    assert!(!shown.contains("dropped here"), "{shown}");
    assert!(!shown.contains("were not kept"), "{shown}");
    Ok(())
}

/// Dies with a closed tab's shell left running on the host, where four of them fill a session:
/// closing the tab asks the host to close its shell, and a tab that merely went away asks nothing.
#[test]
fn closing_a_tab_closes_its_shell_on_the_host_and_going_away_does_not() -> Check {
    let closes = |tab: &Tab| -> Vec<Value> {
        let calls = tab.heard.try_iter();
        calls
            .filter(|call| call["method"] == "_yi/pty_close")
            .collect()
    };
    let opened = |tab: &mut Tab| {
        tab.until("the shell is open", |_, model| {
            let table = model.tables.get(TERMINAL.instance(TAB));
            table.is_some_and(|t| *t.status() == FeedStatus::Live)
        })
    };
    let mut closed = tab(&[], false)?;
    closed.cmds.send(SourceCmd::Resize { cols: 80, rows: 24 })?;
    opened(&mut closed)?;
    closed.cmds.send(SourceCmd::Close)?;
    let began = Instant::now();
    let asked = loop {
        if let Some(call) = closes(&closed).pop() {
            break call;
        }
        if began.elapsed() > Duration::from_secs(20) {
            return Err("closing the tab never reached the host".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(asked["params"]["terminalId"], "tab-3");
    assert_eq!(asked["params"]["sessionId"], SESSION);
    let mut away = tab(&[], false)?;
    away.cmds.send(SourceCmd::Resize { cols: 80, rows: 24 })?;
    opened(&mut away)?;
    // The tab's source goes away with its last sender: nobody closed the tab.
    let (spare, _unread) = std::sync::mpsc::sync_channel::<SourceCmd>(1);
    drop(std::mem::replace(&mut away.cmds, spare));
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        closes(&away).is_empty(),
        "a tab that went away closed its shell"
    );
    Ok(())
}

/// Dies with "the server refused: unknown method _yi/pty_open (-32601)" over the terminal: a host
/// whose Yi predates shells says to update it, in words.
#[test]
fn a_host_too_old_for_shells_says_to_update_its_yi() -> Check {
    let mut tab = tab_from(&[], false, 0, true)?;
    tab.cmds.send(SourceCmd::Input(b"x".to_vec()))?;
    let said = |model: &Model| match model.tables.get(TERMINAL.instance(TAB)).map(|t| t.status()) {
        Some(FeedStatus::Error(why)) => Some(why.clone()),
        _ => None,
    };
    tab.until("the terminal fails", |_, model| said(model).is_some())?;
    let why = said(&tab.model).unwrap_or_default();
    assert_eq!(
        why,
        "Yi on studio is older than this app: update it there to use this"
    );
    Ok(())
}

/// Dies with a shell that could not start once left at its error until the person presses
/// Start: a start the host refuses is tried once more on its own, and a second refusal is said.
#[test]
fn a_refused_start_is_tried_once_more_before_the_error_shows() -> Check {
    let mut tab = tab(&[], false)?;
    tab.refusing.store(1, Ordering::SeqCst);
    tab.cmds.send(SourceCmd::Resize { cols: 80, rows: 24 })?;
    let status = |model: &Model| {
        model
            .tables
            .get(TERMINAL.instance(TAB))
            .map(|t| t.status().clone())
    };
    tab.until("the second try starts it", |_, model| {
        status(model) == Some(FeedStatus::Live)
    })?;
    let opens = |tab: &Tab| {
        let calls: Vec<Value> = tab.heard.try_iter().collect();
        calls
            .iter()
            .filter(|c| c["method"] == "_yi/pty_open")
            .count()
    };
    assert_eq!(opens(&tab), 2, "one refused start and one more try");
    let mut twice = tab_from(&[], false, 0, false)?;
    twice.refusing.store(2, Ordering::SeqCst);
    twice.cmds.send(SourceCmd::Resize { cols: 80, rows: 24 })?;
    twice.until("the error", |_, model| {
        matches!(status(model), Some(FeedStatus::Error(_)))
    })?;
    assert_eq!(opens(&twice), 2, "tried once more, not again and again");
    Ok(())
}
