//! The console's file editor over the host's drafts: keys go through the console's own reducer
//! and every `_yi/draft` it sends is answered by the host's own keeper over a real folder.

use std::collections::VecDeque;
use std::error::Error;
use std::io::{BufRead, BufReader};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_console::app::App;
use yi_console::client::{self, ClientEvent, Outbound};
use yi_console::model::{Editor, PaneContent};
use yi_console::{ConsoleStep, input_event, parse_script};
use yi_runtime::draft::{answer, changed};
use yi_runtime::timeline::Timeline;
use yi_tui::drive::Step;
use yi_types::draft::{DraftAsk, DraftParams};
use yi_types::history::HistoryParams;
use yi_types::settle::{BringParams, SettleParams};

use crate::scratch::Scratch;

mod search;
mod settle;

type TestResult = Result<(), Box<dyn Error>>;

const FILE: &str = "limit.rs";
const TEXT: &str = "fn limit() {\n    // 日本 naïve\n}\n";

pub(crate) struct Desk {
    pub(crate) app: App,
    outbound: Outbound,
    socket: BufReader<UnixStream>,
    /// `_yi/draft` asks the host has not answered.
    asks: VecDeque<Value>,
    pub(crate) held: bool,
    /// The searches and replaces a test answers itself; none is a server without them.
    found: Option<VecDeque<Value>>,
    /// An older server's answer to `_yi/draft`.
    pub(crate) refusal: Option<&'static str>,
    /// The server is from before clashes could be settled one at a time.
    unsettled: bool,
    /// A server swapping the folder's worker, which turns `_yi/history` away for now.
    pub(crate) busy: bool,
    /// `_yi/history` and `_yi/why` asks, in the order they came.
    pub(crate) looks: Vec<Value>,
    /// A session the server no longer knows.
    dead: Option<Value>,
    marks: u64,
    pub(crate) dir: Rc<Scratch>,
}

impl Desk {
    /// A console joined to a server with one session, in the folder of [`FILE`].
    pub(crate) fn new(text: impl AsRef<[u8]>) -> Result<Self, Box<dyn Error>> {
        let dir = Scratch::new("yi-desk")?;
        dir.home()?;
        std::fs::create_dir_all(dir.join("repo"))?;
        std::fs::write(dir.join("repo").join(FILE), text)?;
        Self::join(Rc::new(dir), "one.sock")
    }

    pub(crate) fn join(dir: Rc<Scratch>, socket: &str) -> Result<Self, Box<dyn Error>> {
        let path = dir.join(socket);
        let listener = UnixListener::bind(&path)?;
        let (events, received) = client::events();
        let (outbound, _threads) = client::spawn(path, events);
        let (stream, _) = listener.accept()?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        while !matches!(
            received.recv_timeout(Duration::from_secs(5))?,
            ClientEvent::Connected
        ) {}
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new(dir.join("repo").display().to_string(), theme);
        app.state.zone = yi_console::model::Zone::Panes;
        let mut desk = Self {
            app,
            outbound,
            socket: BufReader::new(stream),
            asks: VecDeque::new(),
            held: false,
            found: None,
            refusal: None,
            unsettled: false,
            busy: false,
            looks: Vec::new(),
            dead: None,
            marks: 0,
            dir,
        };
        desk.event(ClientEvent::Connected);
        for _ in 0..4 {
            desk.pump()?;
        }
        Ok(desk)
    }

    /// The console with [`FILE`] open and the host's word on it.
    pub(crate) fn open(text: impl AsRef<[u8]>) -> Result<Self, Box<dyn Error>> {
        let mut desk = Self::new(text)?;
        desk.show(FILE)?;
        desk.rest()?;
        Ok(desk)
    }

    pub(crate) fn show(&mut self, name: &str) -> TestResult {
        let path = self.root().join(name);
        self.play(&format!("key alt-/\ntype e {}\nkey enter", path.display()))
    }

    pub(crate) fn root(&self) -> PathBuf {
        self.dir.join("repo")
    }

    fn event(&mut self, event: ClientEvent) {
        self.app.reduce_client(&self.outbound, event);
    }

    pub(crate) fn play(&mut self, script: &str) -> TestResult {
        for step in parse_script(script)? {
            let events = match &step {
                ConsoleStep::Tui(Step::Type(text)) => yi_tui::drive::typed_events(text),
                step => input_event(step).into_iter().collect(),
            };
            for event in events {
                self.app.handle_event(&self.outbound, event);
            }
        }
        Ok(())
    }

    /// One tick, then every frame it sent; a marker of the test's own says where they end.
    pub(crate) fn pump(&mut self) -> TestResult {
        self.app.tick(&self.outbound);
        self.marks += 1;
        let mark = json!({"mark": self.marks});
        assert!(self.outbound.send(&mark));
        loop {
            let mut line = String::new();
            self.socket.read_line(&mut line)?;
            let frame: Value = serde_json::from_str(&line)?;
            if frame == mark {
                break;
            }
            let method = frame["method"].as_str().unwrap_or_default();
            let searches = matches!(method, "_yi/search" | "_yi/edits");
            if let Some(found) = self.found.as_mut().filter(|_| searches) {
                found.push_back(frame);
                continue;
            }
            let result = match method {
                "_yi/search" => {
                    let error = json!({"code": -32601, "message": "unknown method _yi/search"});
                    self.reply(&frame, json!({"error": error}));
                    continue;
                }
                "_yi/draft" | "_yi/settle" | "_yi/bring" => {
                    self.asks.push_back(frame);
                    continue;
                }
                "_yi/history" | "_yi/why" => {
                    self.looks.push(frame.clone());
                    let reply = self.past(&frame);
                    self.reply(&frame, reply);
                    continue;
                }
                "initialize" => json!({"protocolVersion": 2,
                    "info": {"name": "yi", "version": "test"},
                    "capabilities": {"session": {"delete": {}}}, "authMethods": []}),
                "session/list" => {
                    let row = |id: &str| {
                        json!({"sessionId": id, "cwd": self.root(), "title": id,
                               "_meta": {"yi": {"attached": false}}})
                    };
                    json!({"sessions": [row("s-1"), row("s-2")]})
                }
                "session/new" => json!({"sessionId": "s-3"}),
                _ => json!({}),
            };
            self.reply(&frame, json!({"result": result}));
        }
        while !self.held && self.answer_one()? {}
        Ok(())
    }

    /// What the host's own timeline of the folder answers.
    fn past(&self, frame: &Value) -> Value {
        let params = &frame["params"];
        if let Some(why) = self.refusal {
            return json!({"error": {"code": -32601, "message": why}});
        }
        if self.busy {
            return json!({"error": {"code": -32000, "message": "the folder is restarting"}});
        }
        let (home, sessions) = (self.dir.join("home"), self.dir.join("sessions"));
        let path = params["path"].as_str().unwrap_or_default();
        let told = Timeline::new(&home, &sessions, &self.root(), path).and_then(|past| {
            if frame["method"] == "_yi/why" {
                let line = params["lines"][0].as_u64().unwrap_or_default();
                let by = past.written()?;
                let by = by.by(u32::try_from(line).unwrap_or_default())?;
                let answer = json!({"line": line, "uncommitted": true, "by": by});
                return Ok(json!({"path": path, "answers": [answer], "cap": 8, "unasked": []}));
            }
            let ask: HistoryParams =
                serde_json::from_value(params.clone()).map_err(|e| e.to_string())?;
            Ok(json!(past.answer(ask.ask)?))
        });
        match told {
            Ok(result) => json!({"result": result}),
            Err(why) => json!({"error": {"code": -32602, "message": why}}),
        }
    }

    fn reply(&mut self, ask: &Value, mut reply: Value) {
        reply["jsonrpc"] = json!("2.0");
        reply["id"] = ask["id"].clone();
        self.event(ClientEvent::Frame(reply));
    }

    /// Answers the oldest ask as the server does, then tells the session of it.
    fn answer_one(&mut self) -> Result<bool, Box<dyn Error>> {
        let Some(frame) = self.asks.pop_front() else {
            return Ok(false);
        };
        if let Some(refusal) = self.refusal {
            self.reply(
                &frame,
                json!({"error": {"code": -32601, "message": refusal}}),
            );
            return Ok(true);
        }
        if self.dead.as_ref() == Some(&frame["params"]["sessionId"]) {
            self.reply(
                &frame,
                json!({"error": {"code": -32602, "message": "unknown session"}}),
            );
            return Ok(true);
        }
        let (home, root) = (self.dir.join("home"), self.root());
        if frame["method"] == "_yi/settle" {
            if self.unsettled {
                let refusal = json!({"code": -32601, "message": "unknown method: _yi/settle"});
                self.reply(&frame, json!({"error": refusal}));
                return Ok(true);
            }
            let ask: SettleParams = serde_json::from_value(frame["params"].clone())?;
            match yi_runtime::draft::settle(&home, &root, &ask.path, ask.ask) {
                Ok((result, _)) => self.reply(&frame, json!({"result": result})),
                Err(why) => self.reply(&frame, json!({"error": {"code": -32602, "message": why}})),
            }
            return Ok(true);
        }
        if frame["method"] == "_yi/bring" {
            let ask: BringParams = serde_json::from_value(frame["params"].clone())?;
            match yi_runtime::draft::bring(&home, &root, ask.ask) {
                Ok(result) => self.reply(&frame, json!({"result": result})),
                Err(why) => self.reply(&frame, json!({"error": {"code": -32602, "message": why}})),
            }
            return Ok(true);
        }
        let ask: DraftParams = serde_json::from_value(frame["params"].clone())?;
        let looked = matches!(ask.ask, DraftAsk::Open | DraftAsk::Peek);
        match answer(&self.dir.join("home"), &self.root(), &ask.path, ask.ask) {
            Ok(result) => {
                self.reply(&frame, json!({"result": result}));
                if !looked {
                    self.notice(json!(changed(&result)));
                }
            }
            Err(why) => self.reply(&frame, json!({"error": {"code": -32602, "message": why}})),
        }
        Ok(true)
    }

    fn notice(&mut self, mut update: Value) {
        update["sessionUpdate"] = json!("_yi/draft_changed");
        for session in ["s-1", "s-2"] {
            let params = json!({"sessionId": session, "update": update});
            self.event(ClientEvent::Frame(
                json!({"jsonrpc": "2.0", "method": "session/update", "params": params}),
            ));
        }
    }

    /// Writes [`FILE`] as another program does, and tells the console as the server's watch does.
    fn rewrite(&mut self, text: &str) -> TestResult {
        std::fs::write(self.root().join(FILE), text)?;
        self.stir()
    }

    pub(crate) fn stir(&mut self) -> TestResult {
        let root = self.root();
        let stands = answer(&self.dir.join("home"), &root, FILE, DraftAsk::Open)?;
        self.notice(json!(changed(&stands)));
        self.rest()
    }

    /// Runs past the pause after the last key until nothing more is asked.
    pub(crate) fn rest(&mut self) -> TestResult {
        std::thread::sleep(Duration::from_millis(160));
        for _ in 0..8 {
            self.pump()?;
        }
        Ok(())
    }

    /// Runs past the pause a clash waits for before it takes a key as its answer.
    fn pause(&mut self) -> TestResult {
        self.rest()?;
        std::thread::sleep(Duration::from_millis(720));
        Ok(())
    }

    pub(crate) fn file(&self) -> std::io::Result<String> {
        std::fs::read_to_string(self.root().join(FILE))
    }

    fn editor(&self) -> Result<&Editor, Box<dyn Error>> {
        match self.app.state.focused_pane().map(|pane| &pane.content) {
            Some(PaneContent::Editor(tabs)) => Ok(tabs),
            _ => Err("no editor in the focused pane".into()),
        }
    }

    pub(crate) fn text(&self) -> Result<String, Box<dyn Error>> {
        Ok(self.editor()?.text.lines().join("\n"))
    }

    pub(crate) fn rows(&mut self) -> Result<Vec<String>, Box<dyn Error>> {
        let mut area = self.editor()?.room;
        (area.width, area.height) = (180, 30);
        let theme = self.app.theme;
        focused_rows(yi_console::render::compute_view(
            &mut self.app,
            area,
            &theme,
        ))
    }

    /// The bar's first row: under the title, the tabs and a blank row.
    fn bar(&mut self) -> Result<String, Box<dyn Error>> {
        Ok(self.rows()?.get(3).cloned().unwrap_or_default())
    }

    pub(crate) fn says(&self) -> String {
        self.app.state.banner.clone().unwrap_or_default()
    }
}

/// The focused pane as drawn: its title with what is said after it, then its rows.
fn focused_rows(view: yi_console::render::ViewState) -> Result<Vec<String>, Box<dyn Error>> {
    let pane = view.panes.into_iter().find(|pane| pane.focused);
    let pane = pane.ok_or("no focused pane")?;
    let mut rows = vec![format!("{} {}", pane.title, pane.aside).trim().to_owned()];
    rows.extend(pane.lines.iter().map(|line| {
        let row: String = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        row.trim_end().to_owned()
    }));
    Ok(rows)
}

impl Drop for Desk {
    fn drop(&mut self) {
        self.outbound.shutdown();
    }
}

const SAFE: &str = "● This file changed on disk while you were typing. Your text is safe.";

/// Dies with an edit the host is never sent, `kept safe` said before the host has it, a save that
/// drops the draft's words or a changed line left unmarked.
#[test]
fn typed_text_is_kept_by_the_host_then_saved() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    assert_eq!(desk.rows()?.first().map(String::as_str), Some("✎ limit.rs"));
    desk.held = true;
    desk.play("key down\nkey end\ntype  é漢")?;
    desk.rest()?;
    let rows = desk.rows()?;
    assert_eq!(rows[0], "✎ limit.rs ● unsaved · not kept yet");
    assert_eq!(rows[3], "2▎    // 日本 naïve é漢");
    assert_eq!(rows[2], "1 fn limit() {");
    let kept = answer(&desk.dir.join("home"), &desk.root(), FILE, DraftAsk::Open)?;
    assert!(!kept.dirty, "nothing reached the host yet");
    desk.held = false;
    desk.rest()?;
    assert_eq!(desk.rows()?[0], "✎ limit.rs ● unsaved · kept safe just now");
    let typed = TEXT.replace("naïve", "naïve é漢");
    let kept = answer(&desk.dir.join("home"), &desk.root(), FILE, DraftAsk::Open)?;
    assert_eq!(kept.text.as_deref(), Some(typed.as_str()));
    assert_eq!(desk.file()?, TEXT, "nothing is written before the save");
    desk.play("cmd-s")?;
    desk.rest()?;
    assert_eq!(desk.file()?, typed);
    assert_eq!(desk.rows()?[0], "✎ limit.rs");
    assert_eq!(desk.says(), "saved limit.rs");
    Ok(())
}

/// Dies with keys typed before the host has answered lost under its answer, or with edits held
/// back for as long as someone types without a pause.
#[test]
fn typing_waits_for_the_host_and_goes_out_while_it_goes_on() -> TestResult {
    let mut desk = Desk::new(TEXT)?;
    desk.held = true;
    desk.show(FILE)?;
    desk.play("type early")?;
    assert_eq!(desk.text()?, TEXT);
    assert_eq!(desk.rows()?[0], "✎ limit.rs read-only · waiting for Yi");
    desk.held = false;
    desk.rest()?;
    let began = Instant::now();
    let mut asked = None;
    desk.held = true;
    while began.elapsed() < Duration::from_millis(900) {
        desk.play("type x")?;
        desk.pump()?;
        if !desk.asks.is_empty() {
            asked = asked.or(Some(began.elapsed()));
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let asked = asked.ok_or("no edit went out while typing")?;
    assert!(asked >= Duration::from_millis(400), "{asked:?}");
    assert_eq!(desk.asks.len(), 1, "one ask at a time");
    // A slow answer comes just after a key: what waited for it goes out without another pause.
    desk.play("type z")?;
    desk.answer_one()?;
    desk.pump()?;
    assert_eq!(desk.asks.len(), 1, "sent with the answer");
    desk.held = false;
    desk.rest()?;
    let kept = answer(&desk.dir.join("home"), &desk.root(), FILE, DraftAsk::Open)?;
    assert_eq!(kept.text, Some(desk.text()?), "the last keys went out too");
    Ok(())
}

/// Dies with a save over a file that changed, the clash unseen, a word typed as it came up read as
/// its answer, or `keep mine` not letting the next save through.
#[test]
fn a_file_changed_under_typing_is_written_only_after_keep_mine() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    desk.play("type // mine:")?;
    desk.rest()?;
    let theirs = TEXT.replace("limit", "theirs");
    desk.play("type a")?;
    desk.rewrite(&theirs)?;
    desk.play("type rk")?;
    desk.rest()?;
    let mine = format!("// mine:ark{TEXT}");
    assert_eq!(desk.text()?, mine, "a word goes on past the bar");
    let rows = desk.rows()?;
    assert_eq!(rows[3], SAFE);
    assert_eq!(
        rows[4],
        "  ↵ compare   k keep mine   r take the file's   esc keep typing"
    );
    desk.play("key esc")?;
    assert_eq!(desk.bar()?, "2     // 日本 naïve");
    desk.play("type !\ncmd-s")?;
    desk.rest()?;
    assert_eq!(desk.bar()?, SAFE, "a save shows the bar again");
    assert_eq!(desk.file()?, theirs, "and writes nothing");
    desk.pause()?;
    desk.play("key enter")?;
    desk.rest()?;
    let rows = desk.rows()?;
    let holds = |needle: &str| rows.iter().any(|row| row.contains(needle));
    assert!(
        holds("│ fn theirs() {") && holds("│ // mine:ark!fn limit() {"),
        "{rows:#?}"
    );
    desk.play("key esc")?;
    desk.pause()?;
    desk.play("type k")?;
    desk.rest()?;
    assert_eq!(desk.bar()?, "2     // 日本 naïve");
    assert_eq!(desk.file()?, theirs, "keep mine alone writes nothing");
    desk.play("cmd-s")?;
    desk.rest()?;
    assert_eq!(desk.file()?, format!("// mine:ark!{TEXT}"));
    Ok(())
}

/// Dies with a letter meant as text taken as the answer to a bar that just came back.
#[test]
fn a_bar_that_comes_back_waits_before_it_takes_an_answer() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    desk.play("type mine:")?;
    desk.rest()?;
    desk.rewrite("theirs\n")?;
    desk.play("key esc")?;
    std::thread::sleep(Duration::from_millis(720));
    desk.play("cmd-s\ntype r")?;
    desk.rest()?;
    assert_eq!(desk.text()?, format!("mine:r{TEXT}"), "after a save");
    desk.play("key esc")?;
    std::thread::sleep(Duration::from_millis(720));
    desk.rewrite("theirs again\n")?;
    desk.play("type r")?;
    desk.rest()?;
    assert_eq!(
        desk.text()?,
        format!("mine:rr{TEXT}"),
        "after another write"
    );
    Ok(())
}

/// Dies with a paste into a file ignored, or its lines run together.
#[test]
fn a_paste_goes_into_the_file() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    let paste = input_event(&ConsoleStep::Paste("// 一\r// two\r\n".to_owned()));
    desk.app
        .handle_event(&desk.outbound, paste.ok_or("a paste")?);
    desk.rest()?;
    assert_eq!(desk.text()?, format!("// 一\n// two\n{TEXT}"));
    let kept = answer(&desk.dir.join("home"), &desk.root(), FILE, DraftAsk::Open)?;
    assert_eq!(kept.text, Some(desk.text()?));
    Ok(())
}

/// Dies with `take theirs` past undo, or with the bar naming Yi for a write it did not make or
/// not naming it for one it did.
#[test]
fn taking_the_files_text_can_be_undone_and_the_bar_names_yi_only_for_its_write() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    desk.play("type mine:")?;
    desk.rest()?;
    let theirs = TEXT.replace("limit", "yis");
    let path = desk.root().join(FILE);
    std::fs::write(&path, &theirs)?;
    let patch = format!(
        "--- a/{0}\n+++ b/{0}\n@@ -1,1 +1,1 @@\n-x\n+y\n",
        path.display()
    );
    let update = json!({"sessionUpdate": "tool_call_update", "toolCallId": "t", "title": "edit",
        "kind": "edit", "status": "completed",
        "rawOutput": {"patch": patch, "added": 1, "removed": 1}});
    desk.event(ClientEvent::Frame(
        json!({"jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": "s-1", "update": update}}),
    ));
    desk.pause()?;
    let rows = desk.rows()?;
    assert_eq!(
        rows[3],
        "● Yi changed this file while you were typing. Your text is safe."
    );
    assert!(rows[4].contains("r take Yi's"), "{}", rows[4]);
    desk.play("type r")?;
    desk.rest()?;
    assert_eq!(desk.text()?, theirs);
    assert_eq!(desk.rows()?[0], "✎ limit.rs");
    desk.play("cmd-u")?;
    while desk.text()? == theirs || !desk.text()?.contains("limit") {
        desk.play("cmd-u")?;
        if desk.says() == "nothing to undo" {
            break;
        }
    }
    assert_eq!(desk.text()?, format!("mine:{TEXT}"));
    Ok(())
}

/// Dies with a file deleted under typed words closed, emptied or not made again by the save.
#[test]
fn a_file_gone_from_disk_is_made_again_by_keep_mine_and_save() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    desk.play("type x")?;
    desk.rest()?;
    std::fs::remove_file(desk.root().join(FILE))?;
    desk.stir()?;
    desk.pause()?;
    assert_eq!(
        desk.bar()?,
        "● This file is gone from disk, or no longer text. Your text is safe."
    );
    desk.play("type k")?;
    desk.rest()?;
    assert!(desk.file().is_err());
    desk.play("cmd-s")?;
    desk.rest()?;
    assert_eq!(desk.file()?, format!("x{TEXT}"));
    // A save right after the answer waits for it; it is not taken for one over the clash.
    desk.play("type y")?;
    desk.rest()?;
    desk.rewrite("other\n")?;
    desk.pause()?;
    desk.play("type k\ncmd-s")?;
    desk.rest()?;
    assert_eq!(desk.file()?, format!("xy{TEXT}"));
    Ok(())
}

/// Dies with words typed around a dropped connection lost, sent twice, or typing refused while
/// the server is away.
#[test]
fn a_dropped_connection_loses_no_typed_text() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    desk.held = true;
    desk.play("type one:")?;
    desk.rest()?;
    assert_eq!(desk.asks.len(), 1);
    // The server made the edit; its answer died with the socket.
    let ask: DraftParams = serde_json::from_value(desk.asks[0]["params"].clone())?;
    answer(&desk.dir.join("home"), &desk.root(), &ask.path, ask.ask)?;
    desk.asks.clear();
    let reason = "gone".to_owned();
    desk.event(ClientEvent::Disconnected { reason });
    desk.play("type two:")?;
    desk.rest()?;
    assert!(desk.asks.is_empty(), "nothing is asked of a closed socket");
    assert_eq!(desk.rows()?[0], "✎ limit.rs ● unsaved · not kept yet");
    desk.held = false;
    desk.event(ClientEvent::Connected);
    desk.rest()?;
    assert_eq!(desk.text()?, format!("one:two:{TEXT}"));
    let kept = answer(&desk.dir.join("home"), &desk.root(), FILE, DraftAsk::Open)?;
    assert_eq!(kept.text, Some(desk.text()?));
    Ok(())
}

/// Dies with one file open in two consoles telling two stories, or one's keys lost under the
/// other's.
#[test]
fn two_editors_on_one_file_hold_one_text() -> TestResult {
    let mut left = Desk::open(TEXT)?;
    let mut right = Desk::join(Rc::clone(&left.dir), "two.sock")?;
    right.show(FILE)?;
    right.rest()?;
    right.play("type right:")?;
    right.rest()?;
    // Both type before either hears of the other: neither line is lost.
    left.play("key down\nkey end\ntype :left")?;
    left.rest()?;
    right.stir()?;
    left.stir()?;
    let both = format!("right:{}", TEXT.replace("naïve", "naïve:left"));
    assert_eq!((left.text()?, right.text()?), (both.clone(), both.clone()));
    assert_eq!(left.editor()?.text.cursor(), (1, 20));
    left.play("cmd-s")?;
    left.rest()?;
    right.stir()?;
    assert_eq!(left.file()?, both);
    assert_eq!(right.rows()?[0], "✎ limit.rs", "saved here is saved there");
    Ok(())
}

/// Dies with undo taking another app's line, here or on the host, the words typed here left behind,
/// or an edit that undo can no longer take back not said.
#[test]
fn undo_takes_back_only_what_was_typed_in_this_app() -> TestResult {
    let start = "fn limit() {\r\n    // 日本 🦀\r\n}\r\n";
    let mut left = Desk::open(start)?;
    let mut right = Desk::join(Rc::clone(&left.dir), "two.sock")?;
    right.show(FILE)?;
    right.rest()?;
    left.play("key down\nkey end\ntype Q")?;
    left.rest()?;
    right.stir()?;
    right.play("type // new\nkey enter")?;
    right.rest()?;
    left.stir()?;
    let start = start.replace("\r\n", "\n");
    let both = format!("// new\n{}", start.replace("🦀", "🦀Q"));
    assert_eq!(left.text()?, both);
    left.play("cmd-u")?;
    left.rest()?;
    let theirs = format!("// new\n{start}");
    assert_eq!(left.text()?, theirs);
    let kept = answer(&left.dir.join("home"), &left.root(), FILE, DraftAsk::Open)?;
    assert_eq!(kept.text, Some(theirs.clone()));
    left.play("cmd-u")?;
    assert_eq!(
        (left.text()?, left.says().as_str()),
        (theirs, "nothing to undo")
    );
    left.play("cmd-shift-u")?;
    assert_eq!(left.text()?, both);
    // The other app takes the letter away: there is nothing left to undo, and it says so.
    left.rest()?;
    right.stir()?;
    right.play("key down\nkey end\nkey backspace")?;
    right.rest()?;
    left.stir()?;
    let said = "undo skips some of your edits";
    assert_eq!(left.says(), said);
    left.play("cmd-u")?;
    assert_eq!(left.says(), "nothing to undo");
    assert_eq!(left.text()?, right.text()?);
    Ok(())
}

/// Dies with words git put back since they were taken out put in once more by undo, or with undo
/// said to skip an edit when nothing of it was lost.
#[test]
fn undo_puts_in_nothing_a_piece_put_back_brought_already() -> TestResult {
    let old = "a\nx é\nx é\n{\n  日本\n}\nend\n";
    let block = "key down\nkey down\nkey down\nkey shift-down\nkey shift-down\nkey shift-down";
    let last = "key down\nkey down\nkey shift-down";
    let first = "key down\nkey shift-down";
    let two = "key down\nkey shift-down\nkey backspace\nkey shift-down";
    let letters = "key down\nkey end\nkey backspace\nkey backspace";
    for take in ["key down\nkey end", first, last, block, two, letters] {
        let mut desk = Desk::new(old)?;
        let (home, root) = (desk.dir.join("home"), desk.root());
        let git = |args: &[&str]| -> TestResult {
            let who = ["-c", "user.name=t", "-c", "user.email=t@t"];
            let mut git = yi_tools::keyless_command("git");
            let done = git.current_dir(&root).args(who).args(args).status()?;
            done.success().then_some(()).ok_or("git failed".into())
        };
        git(&["init", "-q"])?;
        git(&["add", "."])?;
        git(&["commit", "-q", "-m", "one"])?;
        desk.show(FILE)?;
        desk.rest()?;
        desk.play(&format!("{take}\nkey backspace"))?;
        desk.rest()?;
        desk.play("cmd-s")?;
        desk.rest()?;
        assert!(desk.file()?.len() < old.len(), "{take}");
        let looked = yi_runtime::commit::changes(&home, &root, &[], None);
        let id = &looked.files.first().ok_or("nothing to put back")?.id;
        yi_runtime::commit::put_back(&home, &root, FILE, id)?;
        desk.stir()?;
        assert_eq!(desk.text()?, old, "{take}");
        assert!(desk.says().contains("undo skips"), "{}", desk.says());
        desk.play("cmd-u")?;
        desk.rest()?;
        let seen = (desk.text()?, desk.file()?, desk.says());
        let nothing = "nothing to undo".to_owned();
        assert_eq!(seen, (old.to_owned(), old.to_owned(), nothing), "{take}");
    }
    Ok(())
}

/// Dies with the file's text taken, or a block pasted over a selection, moving another app's line
/// when undone, or taking more than one press.
#[test]
fn undoing_a_change_of_many_lines_leaves_the_lines_between() -> TestResult {
    let start = "use(LIMIT);\nb = 2;\nc = 3;\nuse(LIMIT);\n";
    let theirs = |text: &str| text.replace("b = 2;\n", "b = 25;\n// 漢\n");
    for paste in [false, true] {
        let mut left = Desk::open(start)?;
        let mut right = Desk::join(Rc::clone(&left.dir), "two.sock")?;
        right.show(FILE)?;
        right.rest()?;
        let after = start.replace("LIMIT", "CAP");
        let mut before = start.to_owned();
        if paste {
            left.play("key shift-down\nkey shift-down\nkey shift-down\nkey shift-down")?;
            let paste = input_event(&ConsoleStep::Paste(after.clone()));
            left.app
                .handle_event(&left.outbound, paste.ok_or("no paste")?);
        } else {
            left.play("key end\ntype Q\nkey down\nkey down\nkey down\nkey end\ntype Q")?;
            left.rest()?;
            before = left.text()?;
            assert_eq!(before.matches(";Q\n").count(), 2, "{before}");
            std::fs::write(left.root().join(FILE), &after)?;
            left.stir()?;
            left.pause()?;
            left.play("type r")?;
        }
        left.rest()?;
        assert_eq!(left.text()?, after);
        right.stir()?;
        right.play("key down\nkey end\nkey backspace\ntype 5;\nkey enter\ntype // 漢")?;
        right.rest()?;
        left.stir()?;
        assert_eq!(left.text()?, theirs(&after));
        left.play("cmd-u")?;
        assert_eq!(left.text()?, theirs(&before), "pasted: {paste}");
    }
    Ok(())
}

/// Dies with a file nobody may edit blanked by the host's empty text, taking keys, or not saying
/// why it does not.
#[test]
fn a_file_that_cannot_be_edited_stays_on_screen_and_says_why() -> TestResult {
    let mut desk = Desk::open(b"na\xefve\nsecond\n")?;
    desk.play("type x\nkey down\nkey end")?;
    desk.rest()?;
    assert_eq!(desk.text()?, "na\u{fffd}ve\nsecond\n");
    assert_eq!(desk.editor()?.text.cursor(), (1, 6), "it still scrolls");
    assert_eq!(desk.rows()?[0], "✎ limit.rs read-only");
    assert!(desk.bar()?.starts_with("● Read-only: "), "{}", desk.bar()?);
    assert!(desk.bar()?.contains("UTF-8"), "{}", desk.bar()?);

    let mut old = Desk::new(TEXT)?;
    old.refusal = Some("unknown method _yi/draft");
    old.show(FILE)?;
    old.play("type x")?;
    old.rest()?;
    assert_eq!(old.text()?, TEXT);
    assert_eq!(
        old.bar()?,
        "● Read-only: this Yi server is older and cannot keep edits; restart it to edit"
    );
    // The server comes back newer: the same open file is asked about again and takes keys.
    old.refusal = None;
    let reason = "restarted".to_owned();
    old.event(ClientEvent::Disconnected { reason });
    old.event(ClientEvent::Connected);
    old.rest()?;
    assert_eq!(old.rows()?[0], "✎ limit.rs", "an untouched file is clean");
    old.play("type x")?;
    assert_eq!(old.text()?, format!("x{TEXT}"));

    let outside = Desk::new(TEXT)?.dir.join("elsewhere.rs");
    let mut far = Desk::new(TEXT)?;
    std::fs::create_dir_all(outside.parent().ok_or("a folder")?)?;
    std::fs::write(&outside, TEXT)?;
    far.play(&format!(
        "key alt-/\ntype e {}\nkey enter",
        outside.display()
    ))?;
    far.rest()?;
    let folder = outside
        .parent()
        .unwrap_or(Path::new("/"))
        .display()
        .to_string();
    let said: String = far.rows()?[3..6].join("");
    assert!(
        said.replace(' ', "")
            .contains(&format!("startachatin{folder}toeditit")),
        "{said}"
    );
    std::fs::remove_dir_all(folder)?;
    Ok(())
}

/// Dies with a Search pane that waits for ever on an older server, or that loses a field or its
/// words in a small terminal.
#[test]
fn an_older_server_is_named_in_a_narrow_search_pane() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    let mut area = desk.editor()?.room;
    (area.width, area.height) = (80, 24);
    desk.play("key alt-f\ntype 日本")?;
    desk.rest()?;
    let theme = desk.app.theme;
    let rows = focused_rows(yi_console::render::compute_view(
        &mut desk.app,
        area,
        &theme,
    ))?;
    let all: Vec<&str> = rows.iter().flat_map(|row| row.split_whitespace()).collect();
    let all = all.join(" ");
    for said in [
        "find 日本",
        "replace",
        "This Yi is too old to search files.",
    ] {
        assert!(all.contains(said), "{said:?} in\n{all}");
    }
    assert!(rows.iter().all(|row| row.chars().count() <= 80), "{all}");
    Ok(())
}

/// Dies with a file left read-only since the first session asked was gone while another holds it.
#[test]
fn a_refused_file_is_asked_of_the_next_session_in_its_folder() -> TestResult {
    let mut desk = Desk::new(TEXT)?;
    desk.held = true;
    desk.show(FILE)?;
    desk.pump()?;
    desk.dead = desk
        .asks
        .front()
        .map(|ask| ask["params"]["sessionId"].clone());
    desk.held = false;
    desk.rest()?;
    desk.play("type x")?;
    assert_eq!(desk.text()?, format!("x{TEXT}"));
    // The chat it settled on is deleted while the file is open.
    desk.rest()?;
    desk.held = true;
    desk.play("type y")?;
    desk.rest()?;
    let ask = desk.asks.front().ok_or("an edit")?;
    desk.dead = Some(ask["params"]["sessionId"].clone());
    desk.held = false;
    desk.rest()?;
    std::thread::sleep(Duration::from_millis(2_100));
    desk.rest()?;
    let kept = answer(&desk.dir.join("home"), &desk.root(), FILE, DraftAsk::Open)?;
    assert_eq!(kept.text, Some(format!("xy{TEXT}")));
    Ok(())
}

/// Dies with a save dropped, or told as refused, because its project restarted before the answer.
#[test]
fn a_save_its_worker_did_not_answer_is_made_again() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    desk.play("type é")?;
    desk.rest()?;
    desk.held = true;
    desk.play("cmd-s")?;
    desk.pump()?;
    let save = desk.asks.pop_front().ok_or("no save")?;
    assert_eq!(save["params"]["do"], "save");
    let ended = json!({"code": -32603, "message": yi_types::acp_update::LEFT_OPEN});
    desk.reply(&save, json!({ "error": ended }));
    assert!(
        !desk.says().contains(yi_types::acp_update::LEFT_OPEN),
        "{}",
        desk.says()
    );
    desk.held = false;
    std::thread::sleep(Duration::from_millis(2_100));
    desk.rest()?;
    assert_eq!(desk.file()?, format!("é{TEXT}"));
    Ok(())
}

/// Dies with typed text lost to the lists, the folder list or the chat list opened over a file, or
/// to the chat started in the file's place.
#[test]
fn the_lists_and_a_chat_started_elsewhere_lose_no_typed_text() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    desk.held = true;
    desk.play("type é1\nkey alt-shift-f\ntype 2\nkey alt-shift-n\nkey esc\ntype 3")?;
    desk.play("key alt-shift-a\nkey esc\ntype 4")?;
    let typed = format!("é1234{TEXT}");
    assert_eq!(desk.text()?, typed);
    desk.play("key alt-/\ntype in repo\nkey enter")?;
    desk.pump()?;
    assert!(desk.editor().is_err(), "the chat is in the file's place");
    desk.held = false;
    desk.rest()?;
    let kept = answer(&desk.dir.join("home"), &desk.root(), FILE, DraftAsk::Open)?;
    assert_eq!(kept.text.as_deref(), Some(typed.as_str()));
    desk.show(FILE)?;
    desk.rest()?;
    assert_eq!(desk.text()?, typed);
    Ok(())
}

/// Dies with a file an older server could not edit left read-only once Yi there is updated.
#[test]
fn a_file_an_older_yi_only_showed_is_edited_once_it_is_updated() -> TestResult {
    let mut desk = Desk::new(TEXT)?;
    desk.refusal = Some("unknown method _yi/draft");
    desk.show(FILE)?;
    desk.rest()?;
    desk.play("type x")?;
    assert_eq!(desk.text()?, TEXT);
    desk.refusal = None;
    for id in ["s-1", "s-2"] {
        let update =
            json!({"sessionUpdate": "_yi/worker_replaced", "binary": "yi", "generation": 2});
        let params = json!({"sessionId": id, "update": update});
        desk.event(ClientEvent::Frame(
            json!({"jsonrpc": "2.0", "method": "session/update", "params": params}),
        ));
    }
    desk.rest()?;
    desk.play("type x")?;
    assert_eq!(desk.text()?, format!("x{TEXT}"));
    Ok(())
}

/// Dies with the text of a closed file lost, a quit that leaves before the last keys are kept, or
/// one that can never leave a server that does not answer.
#[test]
fn closing_and_quitting_wait_for_the_host_to_keep_the_last_keys() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    desk.held = true;
    desk.play("type last:\nkey alt-x")?;
    assert!(desk.editor().is_err(), "the file closed at once");
    desk.held = false;
    desk.rest()?;
    let kept = answer(&desk.dir.join("home"), &desk.root(), FILE, DraftAsk::Open)?;
    assert_eq!(kept.text, Some(format!("last:{TEXT}")));
    assert_eq!(
        desk.says(),
        "limit.rs: your unsaved text is kept; open the file again to go on"
    );
    desk.show(FILE)?;
    desk.rest()?;
    assert_eq!(desk.text()?, format!("last:{TEXT}"));

    desk.held = true;
    desk.play("type more:\nkey alt-q")?;
    desk.pump()?;
    assert!(!desk.app.state.quit, "the last keys are not kept yet");
    desk.answer_one()?;
    desk.pump()?;
    desk.answer_one()?;
    desk.pump()?;
    assert!(desk.app.state.quit, "kept, so it leaves");
    assert_eq!(
        desk.app.kept_line().as_deref(),
        Some("limit.rs: unsaved text is kept; open the file again to go on")
    );

    let mut mute = Desk::open(TEXT)?;
    mute.held = true;
    mute.play("type x\nkey alt-q")?;
    mute.pump()?;
    std::thread::sleep(Duration::from_millis(2_050));
    mute.pump()?;
    assert!(!mute.app.state.quit);
    assert!(
        mute.says().ends_with("quit again to lose it"),
        "{}",
        mute.says()
    );
    mute.play("key alt-q")?;
    assert!(mute.app.state.quit, "a second press leaves");
    Ok(())
}

/// Dies with a save of an untouched file changing a byte of it, or writing it again at all.
#[test]
fn a_save_with_no_change_rewrites_nothing() -> TestResult {
    use std::os::unix::fs::MetadataExt;
    for text in ["a\r\nb\r\n", "no final newline", "", "a\r\nb\n", TEXT] {
        let mut desk = Desk::open(text)?;
        let stamp = |desk: &Desk| -> std::io::Result<(u64, std::time::SystemTime)> {
            let meta = std::fs::metadata(desk.root().join(FILE))?;
            Ok((meta.ino(), meta.modified()?))
        };
        let before = stamp(&desk)?;
        desk.play("cmd-s")?;
        desk.rest()?;
        assert_eq!(desk.says(), "saved limit.rs", "{text:?}");
        assert_eq!(desk.file()?, text);
        assert_eq!(stamp(&desk)?, before, "{text:?} was written again");
    }
    Ok(())
}

/// Dies with a save in the line ends read at open: a file the agent rewrote as CRLF went back LF.
#[test]
fn a_save_after_taking_in_a_rewrite_keeps_its_line_ends() -> TestResult {
    let mut desk = Desk::open("")?;
    desk.rewrite("hello\r\nworld\r\n")?;
    assert_eq!(desk.text()?, "hello\nworld\n");
    desk.play("type X\ncmd-s")?;
    desk.rest()?;
    assert_eq!(desk.file()?, "Xhello\r\nworld\r\n");
    desk.rewrite("hello\nworld")?;
    desk.play("type Y\ncmd-s")?;
    desk.rest()?;
    let saved = desk.file()?;
    assert!(
        saved.contains('Y') && !saved.contains('\r') && !saved.ends_with('\n'),
        "{saved:?}"
    );
    Ok(())
}

/// Dies with a file that moved under a clean editor left stale, or its cursor thrown to the top.
#[test]
fn a_clean_editor_follows_the_file_and_keeps_its_place() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    desk.play("key down\nkey down")?;
    desk.rewrite(&format!("// new\n// rows\n{TEXT}"))?;
    assert_eq!(desk.text()?, format!("// new\n// rows\n{TEXT}"));
    assert_eq!(desk.editor()?.text.cursor(), (4, 0), "still on the brace");
    assert_eq!(desk.rows()?[0], "✎ limit.rs");
    Ok(())
}

/// Dies with a Windows file's line ends changed by an edit, or `\r` drawn or typed past.
#[test]
fn line_ends_survive_an_edit() -> TestResult {
    let mut desk = Desk::open("one\r\ntwo\r\n")?;
    desk.play("key end\ntype !\ncmd-s")?;
    desk.rest()?;
    assert_eq!(desk.file()?, "one!\r\ntwo\r\n");
    let mut mixed = Desk::open("one\r\ntwo\n")?;
    mixed.play("key end\ntype !\ncmd-s")?;
    mixed.rest()?;
    assert_eq!(mixed.file()?, "one!\r\ntwo\n");
    Ok(())
}

/// Dies with an unsaved file behind another tab repainting the screen on every tick.
#[test]
fn an_unsaved_file_behind_a_tab_repaints_once_a_second() -> TestResult {
    let mut desk = Desk::open(TEXT)?;
    std::fs::write(desk.root().join("other.rs"), "other\n")?;
    desk.play("type x")?;
    desk.rest()?;
    desk.show("other.rs")?;
    desk.rest()?;
    assert_eq!(desk.rows()?[1], " limit.rs ●  ✕  other.rs  ✕");
    let mut painted = 0;
    for _ in 0..20 {
        desk.app.dirty = false;
        desk.app.tick(&desk.outbound);
        painted += usize::from(desk.app.dirty);
    }
    assert!(painted <= 1, "{painted} of 20 ticks repainted");
    Ok(())
}

/// Dies with ⌘U, ⌘⇧U or their ctrl keys not undoing, a click landing off the character under it, or
/// a dragged selection not taken by the next key.
#[test]
fn undo_redo_and_the_mouse_edit_the_kept_text() -> TestResult {
    let mut desk = Desk::open("abcdef\nsecond\n")?;
    for (undo, redo) in [("cmd-u", "cmd-shift-u"), ("key ctrl-z", "key ctrl-r")] {
        desk.play("key end\ntype !")?;
        desk.play(undo)?;
        assert_eq!(desk.text()?, "abcdef\nsecond\n", "{undo}");
        desk.play(redo)?;
        assert_eq!(desk.text()?, "abcdef!\nsecond\n", "{redo}");
        desk.play(undo)?;
    }
    desk.rows()?;
    let room = desk.editor()?.room;
    let (x, y) = (room.x + 2, room.y);
    desk.play(&format!(
        "mouse down {0} {y}\nmouse up {0} {y}\ntype X",
        x + 2
    ))?;
    assert_eq!(desk.text()?, "abXcdef\nsecond\n");
    desk.play(&format!(
        "mouse down {x} {y}\nmouse drag {0} {y}\nmouse up {0} {y}\nkey backspace\nkey ctrl-s",
        x + 2
    ))?;
    desk.rest()?;
    assert_eq!(desk.file()?, "Xcdef\nsecond\n");
    Ok(())
}

/// Dies with a find that does not say which match it is on, or a hint naming a dead key.
#[test]
fn the_foot_names_the_find_and_the_keys_that_work() -> TestResult {
    let mut desk = Desk::open("limit\nx limit limit\n")?;
    desk.play("key down\nkey alt-/\ntype /limit\nkey enter")?;
    let rows = desk.rows()?;
    let foot = rows.iter().rev().take(2).rev().collect::<Vec<_>>();
    assert_eq!(foot[0], "find limit  2 of 3");
    assert_eq!(
        foot[1],
        "ctrl+s save   ⌥/ / find   ctrl+z undo   ctrl+r redo   ⌥h timeline   ⌥l who wrote it"
    );
    desk.app.cmd_hints = true;
    let rows = desk.rows()?;
    let hints = "⌘S save   ⌘⇧L find   ⌘U undo   ⌘⇧U redo   ⌥h timeline   ⌥l who wrote it";
    assert_eq!(rows.last().map(String::as_str), Some(hints));
    Ok(())
}

/// What this thread has run for. A wait is not in it, its own or for a busy machine's processor.
fn ran() -> Result<Duration, Box<dyn Error>> {
    let time = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
    Ok(Duration::new(
        time.tv_sec.try_into()?,
        time.tv_nsec.try_into()?,
    ))
}

/// Dies with a key slowed by the length of its file: every line was looked up in a table once two
/// edits lay far apart, some 70 times a short file's key where 5 or 6 is what reading it costs.
#[test]
fn a_key_in_the_largest_file_costs_little_more_than_one_in_a_short_file() -> TestResult {
    let file = |lines: usize| -> String {
        (0..lines)
            .map(|n| format!("let row_{n:06} = fetch({n:06});\n"))
            .collect()
    };
    // Both limits, 65,536 lines and 2 MiB, less room for what is typed here.
    let (mut short, mut long) = (Desk::open(file(100))?, Desk::open(file(63_400))?);
    for (before, pasted) in [
        ("cmd-down\ntype x\ncmd-up", 0),
        ("key enter", 0),
        ("cmd-down\nkey enter\ncmd-up", 2_000),
    ] {
        long.held = false;
        long.play(before)?;
        let paste = input_event(&ConsoleStep::Paste(
            "let pasted_line = put(1);\n".repeat(pasted),
        ));
        long.app
            .handle_event(&long.outbound, paste.ok_or("no paste")?);
        long.rest()?;
        long.rows()?;
        long.held = true;
        assert!(long.text()?.contains("\nx"), "typed at the end as well");
        assert!(long.editor()?.text.cursor().0 < 2_010, "back at the top");
        // Incident: a busy forge took 17 to 27 ms for a key held to 16, and its own time on the
        // processor grew as well, so the two files take turns and the machine's speed cancels out.
        let mut least = [Duration::MAX; 2];
        for _ in 0..20 {
            for (desk, least) in [&mut short, &mut long].into_iter().zip(&mut least) {
                let began = ran()?;
                desk.play("type y")?;
                desk.app.tick(&desk.outbound);
                desk.rows()?;
                *least = ran()?.saturating_sub(began).min(*least);
            }
        }
        let [brief, whole] = least;
        println!("a key after {before:?}: {brief:?} in the short file, {whole:?} in the long one");
        assert!(whole < brief * 8, "{before:?}: {brief:?}, {whole:?}");
    }
    Ok(())
}

/// Under `repo`, in a folder that can go with it.
const DEEP: &str = "repo/src/limit.rs";
pub(crate) const NEW: &str = "wait-frame 8000 no sessions for this root\nkey alt-n\n\
                   wait-frame 8000 ask below, or start with";
const AGAIN: &str = "wait-frame 8000 !connecting…\nwait-frame 8000 !no sessions";

/// The built console in a process of its own, drawing into `<name>` under `dir`.
pub(crate) struct Drive {
    child: crate::reaped::Reaped,
    frames: PathBuf,
}

impl Drive {
    /// Opens [`DEEP`] over the whole screen, then plays `script`.
    pub(crate) fn start(
        dir: &Scratch,
        socket: &Path,
        name: &str,
        opening: &str,
        script: &str,
    ) -> Result<Self, Box<dyn Error>> {
        let (keys, frames) = (dir.join(format!("{name}.keys")), dir.join(name));
        let file = dir.join(DEEP);
        let open = format!("key alt-/\ntype e {}\nkey enter\nkey alt-z", file.display());
        std::fs::write(&keys, format!("{opening}\n{open}\n{script}\n"))?;
        let child = crate::yi_bin::yi_command(&dir.join("home"))
            .args(["console", "--headless", "--size", "120x24", "--socket"])
            .arg(socket)
            .arg("--cwd")
            .arg(dir.join("repo"))
            .arg("--keys")
            .arg(&keys)
            .arg("--frames")
            .arg(&frames)
            .stdin(std::process::Stdio::null())
            .spawn()?;
        let child = crate::reaped::Reaped(child);
        Ok(Self { child, frames })
    }

    /// Waits until a frame has a row that holds `needle`, and returns that row.
    pub(crate) fn row(&self, needle: &str) -> Result<String, Box<dyn Error>> {
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(20) {
            let frames = crate::session_files::frame_entries(&self.frames).unwrap_or_default();
            for frame in frames {
                let text = std::fs::read_to_string(frame.path())?;
                if let Some(row) = text.lines().find(|row| row.contains(needle)) {
                    return Ok(row.to_owned());
                }
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        Err(format!("no row held {needle:?}").into())
    }

    pub(crate) fn finish(mut self) -> TestResult {
        let status = self.child.0.wait()?;
        assert!(status.success(), "the console exited {status}");
        Ok(())
    }
}

pub(crate) fn served(
    name: &str,
) -> Result<(Scratch, crate::reaped::Reaped, PathBuf), Box<dyn Error>> {
    let dir = Scratch::new(name)?;
    dir.home()?;
    std::fs::create_dir_all(dir.join("repo/src"))?;
    std::fs::write(dir.join(DEEP), TEXT)?;
    let (daemon, socket) = crate::daemon::spawn_daemon(&dir)?;
    Ok((dir, crate::reaped::Reaped(daemon), socket))
}

/// Dies with typed text living in the console alone: a killed one took it along.
#[test]
fn text_typed_in_a_killed_console_is_there_in_the_next_and_saves() -> TestResult {
    let (dir, _daemon, socket) = served("yi-editor-crash")?;
    let script = "wait-frame 9000 !read-only\ntype // mine é \nwait 60000";
    let mut first = Drive::start(&dir, &socket, "first", NEW, script)?;
    let title = first.row("unsaved · kept safe")?;
    assert!(title.contains("✎ limit.rs ● "), "{title}");
    first.child.0.kill()?;
    first.child.0.wait()?;
    let file = dir.join(DEEP);
    assert_eq!(std::fs::read_to_string(&file)?, TEXT, "nothing was saved");
    let script =
        "wait-frame 9000 // mine éfn limit() {\ncmd-s\nwait-frame 9000 saved limit.rs\nquit";
    let next = Drive::start(&dir, &socket, "next", AGAIN, script)?;
    next.row("1▎// mine éfn limit() {")?;
    next.finish()?;
    assert_eq!(
        std::fs::read_to_string(&file)?,
        format!("// mine é{TEXT}"),
        "the save wrote the text the killed console held"
    );
    Ok(())
}

/// Dies with words typed into a file that is gone since out of reach: opening it only failed.
#[test]
fn words_typed_in_a_deleted_file_open_again() -> TestResult {
    let (dir, _daemon, socket) = served("yi-editor-gone")?;
    let script = "wait-frame 9000 !read-only\ntype // mine é \nwait 60000";
    let mut first = Drive::start(&dir, &socket, "first", NEW, script)?;
    first.row("unsaved · kept safe")?;
    first.child.0.kill()?;
    first.child.0.wait()?;
    let file = dir.join(DEEP);
    std::fs::remove_dir_all(file.parent().ok_or("a folder")?)?;
    let script = "wait-frame 9000 k keep mine\nwait 1000\ntype k\nwait-frame 3000 !k keep mine\n\
                  cmd-s\nwait-frame 9000 saved limit.rs\nquit";
    let next = Drive::start(&dir, &socket, "next", AGAIN, script)?;
    next.row("This file is gone from disk")?;
    next.finish()?;
    assert_eq!(std::fs::read_to_string(&file)?, format!("// mine é{TEXT}"));
    Ok(())
}

/// Dies with a save landing over a file changed on disk, or with the clash forgotten by the next
/// console, compared nowhere or never settled.
#[test]
fn a_file_changed_while_typing_is_compared_kept_and_saved_through_the_binary() -> TestResult {
    let (dir, _daemon, socket) = served("yi-editor-clash")?;
    let file = dir.join(DEEP);
    let script = "wait-frame 9000 !read-only\ntype // mine:\n\
                  wait-frame 15000 k keep mine\nkey esc\nwait-frame 3000 !k keep mine\ncmd-s\n\
                  wait-frame 3000 k keep mine\nwait 1000\nkey enter\n\
                  wait-frame 9000 1 left before you can save\nwait 300\nquit";
    let first = Drive::start(&dir, &socket, "first", NEW, script)?;
    first.row("unsaved · kept safe")?;
    let theirs = TEXT.replace("limit", "theirs");
    std::fs::write(&file, &theirs)?;
    let bar = first.row("This file changed on disk")?;
    assert!(bar.contains(SAFE), "{bar}");
    first.row("│ fn theirs() {")?;
    first.row("│ // mine:fn limit() {")?;
    first.finish()?;
    assert_eq!(
        std::fs::read_to_string(&file)?,
        theirs,
        "the save wrote nothing"
    );
    let script = "wait-frame 9000 k keep mine\nwait 1000\ntype k\nwait-frame 3000 !k keep mine\n\
                  cmd-s\nwait-frame 9000 saved limit.rs\nquit";
    Drive::start(&dir, &socket, "next", AGAIN, script)?.finish()?;
    assert_eq!(std::fs::read_to_string(&file)?, format!("// mine:{TEXT}"));
    Ok(())
}
