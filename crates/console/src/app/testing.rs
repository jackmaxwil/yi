//! Tests over the wire: what each session's list is asked and when, and what the keys and presses
//! of the Tests pane and of the signs in an open file do.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::KeyEvent;
use ratatui::layout::Direction;
use serde_json::Value;
use yi_types::testing::{
    AcpTestsChanged, BUSY, Bench, TESTS_METHOD, TestPlace, TestsAsk, TestsOf, refusal,
};

use super::editor::Show;
use super::{App, Outbound, RequestKind};
use crate::debugger::Debugger;
use crate::layout::PaneId;
use crate::model::{Editor, PaneContent, SessionId};
use crate::tests_view::{Act, Spot, TestsPane, asked};

/// How long a daemon that is swapping workers is left before it is asked again.
const AGAIN: Duration = Duration::from_secs(2);

/// Each session's tests, as its panes and open files last heard of them.
#[derive(Default)]
pub(crate) struct Tests {
    pub(crate) benches: BTreeMap<SessionId, Bench>,
    /// The daemon is swapping workers: no list is asked for before this.
    rest: Option<Instant>,
}

impl App {
    fn tests_of(&mut self, pane: PaneId) -> Option<(&mut TestsPane, &mut Bench)> {
        match &mut self.state.panes.get_mut(&pane)?.content {
            PaneContent::Tests(tests) => {
                let bench = self.tests.benches.entry(tests.session.clone());
                Some((tests, bench.or_default()))
            }
            _ => None,
        }
    }

    pub(super) fn on_tests(&self) -> bool {
        (self.state.focused_pane())
            .is_some_and(|pane| matches!(pane.content, PaneContent::Tests(_)))
    }

    fn shows_tests(&self, session: &SessionId) -> bool {
        let tab = self.state.tab().map(|tab| tab.layout.pane_ids());
        let mut panes = tab
            .iter()
            .flatten()
            .filter_map(|id| self.state.panes.get(id));
        panes.any(
            |pane| matches!(&pane.content, PaneContent::Tests(tests) if tests.session == *session),
        )
    }

    /// The session whose folder the focused pane is about.
    fn tested_session(&self) -> Option<SessionId> {
        let here = match &self.state.focused_pane()?.content {
            PaneContent::Child { session, .. } => Some(session.clone()),
            PaneContent::Editor(tabs) => tabs.draft.session.clone(),
            _ => self.chat_of(self.state.focused_pane_id()?),
        };
        let beside = || {
            let panes = self.state.tab()?.layout.pane_ids();
            let mut panes = panes.iter().filter_map(|id| self.state.panes.get(id));
            panes.find_map(|pane| pane.session().cloned())
        };
        here.or_else(beside)
    }

    /// The tab's Tests pane takes the keys, one opening beside the focused pane if there is none;
    /// from a file, on the test the cursor is in.
    pub(super) fn open_tests(&mut self) {
        let here = match self.state.focused_pane().map(|pane| &pane.content) {
            Some(PaneContent::Editor(tabs)) => tabs.test_here(),
            _ => None,
        };
        let session = self.tested_session();
        let panes = self.state.tab().map(|tab| tab.layout.pane_ids());
        let open = (panes.into_iter().flatten()).find(|id| self.tests_of(*id).is_some());
        let blank = session.map(|session| {
            let root = self.folder_of(&session).unwrap_or_default();
            let tests = TestsPane::new(session, root.display().to_string());
            PaneContent::Tests(Box::new(tests))
        });
        if open.is_none() && blank.is_none() {
            return self.note("start a chat in a folder to run its tests");
        }
        self.show_beside(open, blank);
        if let Some(pane) = self.state.focused_pane_id()
            && let Some((_, bench)) = self.tests_of(pane)
        {
            bench.want();
            if let Some((path, name)) = here {
                bench.go(&path, &name);
            }
        }
    }

    /// The pane `open` takes the keys, or a new one with `content` does, beside the focused pane.
    fn show_beside(&mut self, open: Option<PaneId>, content: Option<PaneContent>) {
        let home = self.state.focused_pane_id();
        match open {
            Some(pane) => self.focus_pane(pane),
            None => self.split_share(Direction::Horizontal, 0.5),
        }
        let made = self.state.focused_pane_id().filter(|id| Some(*id) != home);
        let made = made.filter(|_| open.is_none());
        if let (Some(id), Some(content)) = (made, content)
            && let Some(pane) = self.state.panes.get_mut(&id)
        {
            pane.content = content;
        }
        self.state.focus_panes();
        self.dirty = true;
    }

    /// The debugger has the test asked for here: its pane takes the keys, unless the person went
    /// on to something else while the test was built.
    fn show_debugger(&mut self, session: &SessionId) {
        let here = self.state.focused_pane().map(|pane| &pane.content);
        let waits = matches!(here, Some(PaneContent::Tests(tests)) if tests.session == *session);
        if !waits {
            let said = "the debugger has the test · ⌥d shows it".to_owned();
            self.flash = Some((said, self.clock.now()));
            return;
        }
        let ids = self.state.tab().map(|tab| tab.layout.pane_ids());
        let open = ids.into_iter().flatten().find(|id| {
            let content = self.state.panes.get(id).map(|pane| &pane.content);
            matches!(content, Some(PaneContent::Debugger(pane)) if pane.session == *session)
        });
        let blank = PaneContent::Debugger(Box::new(Debugger::new(session.clone())));
        self.show_beside(open, Some(blank));
    }

    pub(super) fn tests_key(&mut self, key: KeyEvent) {
        let Some(pane) = self.state.focused_pane_id() else {
            return;
        };
        let Some((tests, bench)) = self.tests_of(pane) else {
            return;
        };
        let act = tests.key(bench, key);
        self.dirty = true;
        if let Some(act) = act {
            self.tests_act(pane, act);
        }
    }

    pub(super) fn tests_press(&mut self, pane: PaneId, spot: Spot) {
        self.focus_pane(pane);
        self.state.focus_panes();
        self.dirty = true;
        let Some((_, bench)) = self.tests_of(pane) else {
            return;
        };
        match spot {
            Spot::Act(act) => self.tests_act(pane, act),
            Spot::Run(row) => {
                bench.pick(row);
                self.tests_act(pane, Act::RunPicked);
            }
            Spot::Row(row) => {
                // A press on the row picked already does what Enter does, or folds its file.
                let again = bench.picked().is_some_and(|(at, _)| at == row);
                bench.pick(row);
                let file = bench
                    .picked()
                    .is_some_and(|(_, row)| bench.file(row).is_some());
                match (again, file) {
                    (_, true) => self.tests_act(pane, Act::Fold),
                    (true, false) => self.tests_act(pane, Act::Open),
                    (false, false) => {}
                }
            }
        }
    }

    pub(super) fn tests_wheel(&mut self, pane: PaneId, delta: isize) -> bool {
        let Some((tests, bench)) = self.tests_of(pane) else {
            return false;
        };
        tests.walk(bench, delta.saturating_neg());
        self.dirty = true;
        true
    }

    fn tests_act(&mut self, pane: PaneId, act: Act) {
        let Some((tests, bench)) = self.tests_of(pane) else {
            return;
        };
        let session = tests.session.clone();
        match asked(bench, act) {
            Some(Ok(ask)) => return self.press_tests(&session, ask),
            Some(Err(why)) => return self.note(why),
            None => {}
        }
        let row = bench.picked().map(|(_, row)| row);
        match act {
            Act::OnlyFailed => bench.show_failed_only(!bench.failed_only()),
            Act::Whole => tests.toggle_whole(),
            Act::Fold => {
                let file = row.and_then(|row| {
                    let of_test = || bench.test(row).map(|(file, _)| file);
                    Some(bench.file(row).or_else(of_test)?.path.clone())
                });
                if let Some(path) = file {
                    bench.turn(&path);
                }
            }
            Act::Open => {
                let place = row.and_then(|row| bench.place(row));
                let root = tests.root.clone();
                self.open_place(&root, place);
            }
            Act::AddToChat => {
                let text = row.and_then(|row| bench.for_chat(row));
                match text {
                    Some(text) => {
                        self.add_to_chat(&session, &text, "added to the chat".to_owned());
                    }
                    None => self.note("pick a test to add it to the chat"),
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    /// Runs, lists or stops in `session`'s folder.
    fn press_tests(&mut self, session: &SessionId, ask: TestsAsk) {
        if !self.connected() {
            return self.note("not connected, so nothing was run");
        }
        let bench = self.tests.benches.entry(session.clone()).or_default();
        bench.press(ask);
        self.tests.rest = None;
        self.say_tests(session);
        self.dirty = true;
    }

    /// A refusal is the pane's to show; with none on screen it is a note.
    fn say_tests(&mut self, session: &SessionId) {
        if self.shows_tests(session) {
            return;
        }
        let said = self.tests.benches.get(session).and_then(Bench::said);
        if let Some(said) = said.map(str::to_owned) {
            self.note(&said);
        }
    }

    fn open_place(&mut self, root: &str, place: Option<TestPlace>) {
        if let Some(why) = self.files_off() {
            return self.note(&why);
        }
        let Some(place) = place else {
            return self.note("nothing says which file this is in");
        };
        let path = Path::new(root).join(&place.path).display().to_string();
        if let Err(why) = self.show_file(&path, root.to_owned(), Some(place.line), Show::default())
        {
            self.note(&why);
        }
    }

    /// Writes `text` into the session's chat box, which the person sends, and says `said`.
    pub(super) fn add_to_chat(&mut self, session: &SessionId, text: &str, said: String) {
        let Some(chat) = self.state.chats_mut(session).into_iter().next() else {
            return self.note("open the chat of this folder to add to it");
        };
        if !yi_tui::input::add_to_prompt(&mut chat.app, text) {
            return self.note("the chat waits for something else; close that, then add this");
        }
        self.flash = Some((said, self.clock.now()));
        self.dirty = true;
    }

    /// The sign before a test in an open file runs that test.
    pub(super) fn press_sign(&mut self, pane: PaneId, at: usize) {
        let tabs = self.state.panes.get(&pane).map(|pane| &pane.content);
        let Some(PaneContent::Editor(tabs)) = tabs else {
            return;
        };
        let (session, one) = (tabs.draft.session.clone(), tabs.test_at(at));
        if let (Some(session), Some((path, name))) = (session, one) {
            self.press_tests(&session, TestsAsk::Run(TestsOf::One { path, name }));
        }
    }

    /// Sends what each session's list is due. An open file with tests in it wants the list once.
    pub(super) fn pump_tests(&mut self, outbound: &Outbound, now: Instant) {
        if !self.connected() || self.tests.rest.is_some_and(|until| now < until) {
            return;
        }
        self.tests.rest = None;
        let tested = |editor: &mut Editor| {
            let session = editor.draft.session.clone()?;
            editor.test_at(0).map(|_| session)
        };
        let tested: Vec<SessionId> = self.editors().filter_map(tested).collect();
        for session in tested {
            if !self.tests.benches.contains_key(&session) {
                self.tests.benches.entry(session).or_default().want();
            }
        }
        let mut due = Vec::new();
        for (session, bench) in &mut self.tests.benches {
            while let Some((ask, params)) = bench.ask(&session.0) {
                due.push((RequestKind::Tests(session.clone(), ask), params));
            }
        }
        for (kind, params) in due {
            let params = serde_json::to_value(params).unwrap_or_default();
            self.send_request(outbound, kind, TESTS_METHOD, params);
        }
    }

    pub(super) fn tests_answered(&mut self, session: &SessionId, ask: u64, reply: &Value) {
        let Some(bench) = self.tests.benches.get_mut(session) else {
            return;
        };
        self.dirty = true;
        let had = bench.debugs();
        match reply.get("error") {
            Some(error) if error.get("code").and_then(Value::as_i64) == Some(BUSY) => {
                bench.unanswered(ask);
                self.tests.rest = Some(Instant::now() + AGAIN);
            }
            Some(error) => bench.answered(ask, Err(refusal(error))),
            None => {
                let body = reply.get("result").cloned().unwrap_or_default();
                let body = serde_json::from_value(body)
                    .map_err(|error| format!("Yi's answer could not be read: {error}"));
                bench.answered(ask, body);
            }
        }
        if bench.debugs() != had {
            self.show_debugger(session);
        }
        self.say_tests(session);
    }

    pub(super) fn tests_changed(&mut self, session: &SessionId, notice: AcpTestsChanged) {
        let Some(bench) = self.tests.benches.get_mut(session) else {
            return;
        };
        let ran = bench.going();
        bench.changed(notice);
        let ended = (ran && !bench.going()).then(|| bench.headline());
        if let Some(said) = ended.filter(|_| !self.shows_tests(session)) {
            self.flash = Some((format!("{said} · ⌥⇧T shows the tests"), self.clock.now()));
        }
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc::Receiver;

    use ratatui::crossterm::event::KeyCode;
    use yi_types::testing::{RunState, Test, TestFile, TestRun, TestState, TestsParams};

    use super::*;

    type Fallible = Result<(), Box<dyn std::error::Error>>;

    const PATH: &str = "src/limit.rs";

    /// A console on a chat of a folder, its Tests pane opened beside it with a run on it.
    struct Desk {
        app: App,
        outbound: Outbound,
        sent: Receiver<String>,
        dir: PathBuf,
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            let _left_for_the_system = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Desk {
        /// `state` is the run's; the second row, a test that failed, is picked.
        fn open(tag: &str, state: RunState) -> Result<Self, Box<dyn std::error::Error>> {
            let dir = std::env::temp_dir().join(format!("yi-tests-{tag}-{}", std::process::id()));
            std::fs::create_dir_all(dir.join("src"))?;
            let text = "#[test]\nfn refuses() {}\n#[test]\nfn refills() {}\n";
            std::fs::write(dir.join(PATH), text)?;
            let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
            let mut app = App::new(dir.display().to_string(), theme);
            app.state.link = crate::model::Link::Connected;
            let session = SessionId("s-1".to_owned());
            let chat = Some(app.make_chat(&session));
            app.state.focused_pane_mut().ok_or("no pane")?.content = PaneContent::Session {
                session: Some(session.clone()),
                chat,
            };
            app.open_tests();
            let (outbound, sent) = Outbound::capture();
            let mut desk = Self {
                app,
                outbound,
                sent,
                dir,
            };
            assert_eq!(
                desk.asked()?,
                [TestsAsk::Open],
                "opening it asks for the list"
            );
            let test = |name: &str, line, state| Test {
                name: name.to_owned(),
                line,
                state,
                run: 7,
                message: Some("429 is not 200".to_owned()),
                ..Test::default()
            };
            let list = AcpTestsChanged {
                rev: 1,
                full: true,
                files: vec![TestFile {
                    path: PATH.to_owned(),
                    tests: vec![
                        test("refuses", 2, TestState::Failed),
                        test("refills", 4, TestState::Passed),
                    ],
                    ..TestFile::default()
                }],
                run: Some(TestRun {
                    id: 7,
                    state,
                    ..TestRun::default()
                }),
                ..AcpTestsChanged::default()
            };
            let list = serde_json::json!({"result": list});
            desk.app.tests_answered(&session, 1, &list);
            desk.bench()?.pick(1);
            Ok(desk)
        }

        fn bench(&mut self) -> Result<&mut Bench, &'static str> {
            let mut benches = self.app.tests.benches.values_mut();
            benches.next().ok_or("no tests")
        }

        /// What goes to the host now.
        fn asked(&mut self) -> Result<Vec<TestsAsk>, serde_json::Error> {
            self.app.pump_tests(&self.outbound, Instant::now());
            let asks = self.sent.try_iter().map(|line| {
                let line: Value = serde_json::from_str(&line)?;
                let params: TestsParams = serde_json::from_value(line["params"].clone())?;
                Ok(params.ask)
            });
            asks.collect()
        }

        fn pane(&self) -> Result<PaneId, &'static str> {
            self.app.state.focused_pane_id().ok_or("no pane")
        }

        fn key(&mut self, key: char) {
            self.app.tests_key(KeyEvent::from(KeyCode::Char(key)));
        }
    }

    fn one(name: &str) -> TestsAsk {
        let (path, name) = (PATH.to_owned(), name.to_owned());
        TestsAsk::Run(TestsOf::One { path, name })
    }

    /// Dies with a key or a press that starts something else than it names, or starts a thing in
    /// the middle of a run.
    #[test]
    fn each_key_and_press_asks_for_what_it_names() -> Fallible {
        let file = || {
            let path = PATH.to_owned();
            TestsAsk::Run(TestsOf::File { path })
        };
        let debug = TestsAsk::Debug {
            path: PATH.to_owned(),
            name: "refuses".to_owned(),
        };
        let keys = [
            ('a', Some(TestsAsk::Run(TestsOf::All))),
            ('f', Some(TestsAsk::Run(TestsOf::Failed))),
            ('r', Some(one("refuses"))),
            ('l', Some(TestsAsk::List)),
            ('d', Some(debug)),
            ('s', None),
        ];
        for (key, wanted) in keys {
            let mut desk = Desk::open("keys", RunState::Done)?;
            desk.key(key);
            assert_eq!(desk.asked()?, Vec::from_iter(wanted), "{key}");
            let mut desk = Desk::open("keys", RunState::Running)?;
            desk.key(key);
            let stops = (key == 's').then_some(TestsAsk::Stop { run: 7 });
            assert_eq!(desk.asked()?, Vec::from_iter(stops), "{key} during a run");
        }
        let presses = [
            (Spot::Act(Act::RunAll), Some(TestsAsk::Run(TestsOf::All))),
            (Spot::Run(0), Some(file())),
            (Spot::Run(2), Some(one("refills"))),
            (Spot::Row(2), None),
        ];
        for (spot, wanted) in presses {
            let mut desk = Desk::open("presses", RunState::Done)?;
            let pane = desk.pane()?;
            desk.app.tests_press(pane, spot);
            assert_eq!(desk.asked()?, Vec::from_iter(wanted), "{spot:?}");
        }
        Ok(())
    }

    /// Dies with a key that shows nothing, a second press of a test that does not open its file, or
    /// the sign there running another test.
    #[test]
    fn a_test_is_looked_at_opened_and_put_in_the_chat() -> Fallible {
        let mut desk = Desk::open("look", RunState::Done)?;
        let pane = desk.pane()?;
        let rows = |desk: &mut Desk| desk.bench().map(|bench| bench.rows().len());
        assert_eq!(rows(&mut desk)?, 3);
        for (key, left) in [('v', 2), ('v', 3)] {
            desk.key(key);
            assert_eq!(rows(&mut desk)?, left, "only what failed");
        }
        for left in [1, 3] {
            desk.app.tests_press(pane, Spot::Row(0));
            assert_eq!(rows(&mut desk)?, left, "a press folds a file");
        }
        desk.app.tests_press(pane, Spot::Row(1));
        desk.key('@');
        let session = SessionId("s-1".to_owned());
        let chat = desk.app.state.chat(&session).ok_or("no chat")?;
        let said = chat.app.composer_text();
        assert!(said.contains("src/limit.rs#L2 test refuses failed") && said.contains("429"));
        assert_eq!(desk.asked()?, [], "nothing of it is sent");

        desk.app.tests_press(pane, Spot::Row(1));
        let editor = desk.pane()?;
        let tabs = desk
            .app
            .editor_mut()
            .ok_or("the second press opens no file")?;
        // The host's answer to the draft says whose file it is.
        tabs.draft.place = Some(PATH.to_owned());
        tabs.draft.session = Some(session);
        tabs.sign(None);
        assert_eq!(
            tabs.test_here(),
            Some((PATH.to_owned(), "refuses".to_owned()))
        );
        desk.app.press_sign(editor, 1);
        assert_eq!(desk.asked()?, [one("refills")]);
        Ok(())
    }

    /// Dies with the debugger left for the person to find, or put over what they went on to.
    #[test]
    fn the_debugger_takes_the_keys_only_from_the_tests_pane() -> Fallible {
        for stays in [true, false] {
            let mut desk = Desk::open("debug", RunState::Done)?;
            desk.key('d');
            assert_eq!(desk.asked()?.len(), 1);
            if !stays {
                desk.app.tests_press(desk.pane()?, Spot::Row(1));
            }
            let taken = serde_json::json!({"result": AcpTestsChanged::default()});
            let session = SessionId("s-1".to_owned());
            desk.app.tests_answered(&session, 2, &taken);
            let content = desk.app.state.focused_pane().map(|pane| &pane.content);
            let shown = matches!(content, Some(PaneContent::Debugger(_)));
            assert_eq!(shown, stays);
            assert_eq!(desk.app.flash.is_some(), !stays, "a note says where it is");
        }
        Ok(())
    }
}
