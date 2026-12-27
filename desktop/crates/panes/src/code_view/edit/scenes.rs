//! The file being typed into: unsaved, changed on disk under the words, and both texts shown.
//! A stand-in for the server answers what the app really asks, so the state is the reducer's.

use yd_core::address::uri::Address;
use yd_core::command::table::{OPEN_FILE, Route, Run, Target};
use yd_core::feed::{FILES, FeedEvent, LSP};
use yd_core::ids::{Millis, ThreadId};
use yd_core::kind::Kind;
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::benches::{
    self, AcpTestsChanged, RunState, Test, TestFile, TestRun, TestState, TestsAct,
};
use yd_core::reduce::drafts::clashes::Side;
use yd_core::reduce::drafts::stand_in::Host;
use yd_core::reduce::drafts::{DraftAct, DraftId, DraftMsg, SettleAct};
use yd_core::reduce::langs::LangMsg;
use yd_core::reduce::past::{PastAct, stand_in as past};
use yd_core::row::{Dot, Row, Value};
use yd_core::wire::replay::play;
use yd_ui::pane::{Scene, Stage};
use yd_ui::theme::scale::phone;
use yd_ui::win::Hub;

use super::super::help::scenes::{shown as served, wrong};
use super::super::pane::scenes::{FILE, file};
use crate::debugger::pane::scenes::{marked, marks};

pub(in crate::code_view) const SCENES: &[Scene; 17] = &[
    scene("code/unsaved", |hub| {
        unsaved(hub);
    }),
    scene("code/changed-under", |hub| {
        changed_under(hub);
    }),
    scene("code/settle", |hub| {
        clashing(hub, &[Side::Yours]);
    }),
    scene("code/settled", |hub| {
        clashing(hub, &[Side::Yours, Side::Theirs]);
    }),
    scene("code/settle-phone", |hub| {
        clashing(hub, &[Side::Yours]);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
    scene("code/settled-phone", |hub| {
        clashing(hub, &[Side::Yours, Side::Both]);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
    scene("code/unsaved-long", |hub| {
        opened(
            hub,
            &"    let left = bucket.take(now, 3)?; // why\n".repeat(10_000),
        );
    }),
    scene("code/changed-under-phone", |hub| {
        changed_under(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
    scene("code/test-signs", beside),
    scene("code/test-signs-phone", |hub| {
        beside(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
    scene("code/test-signs-unbuilt", unbuilt),
    scene("code/test-signs-unbuilt-phone", |hub| {
        unbuilt(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
    scene("code/breakpoints", marked),
    scene("code/breakpoints-phone", |hub| {
        marked(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
    scene("code/margin", margin),
    scene("code/margin-phone", |hub| {
        margin(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
    scene("code/margin-narrow", margin),
];

const fn scene(name: &'static str, setup: fn(&mut Hub)) -> Scene {
    Scene {
        name,
        stage: Stage::Pane(PaneKind::Code),
        setup,
    }
}

pub(crate) const THREAD: &str = "019fb48d-5f2a-7c31-9d10-6f1f5a0c2b77";

/// The file of the scenes by its thread and its whole path.
pub(in crate::code_view) fn shown_file() -> DraftId {
    DraftId {
        thread: ThreadId::new(THREAD),
        path: format!("/work/atlas-api/{FILE}"),
    }
}

fn told(hub: &mut Hub, host: &mut Host, act: DraftAct) {
    let mut effects = step(&mut hub.model, Msg::Draft(DraftMsg::Act(shown_file(), act)));
    let began = hub.model.now.0;
    for later in [1_000, 2_000] {
        let now = Msg::Draft(DraftMsg::Now(Millis(began.saturating_add(later))));
        effects.extend(step(&mut hub.model, now));
        host.answer(&mut hub.model, std::mem::take(&mut effects));
    }
}

/// The mockup's file open in a session that a server lists, holding `text`; as it is for none.
pub(crate) fn opened(hub: &mut Hub, text: &str) -> Host {
    file(hub);
    if !text.is_empty() {
        let row = Row::new(format!("file:{FILE}"));
        let row = row.text("path", FILE).text("text", text);
        step(&mut hub.model, Msg::Feed(FILES, FeedEvent::Upsert(row)));
    }
    listed(hub);
    let root = LangMsg::Root(ThreadId::new(THREAD), "/work/atlas-api".to_owned());
    step(&mut hub.model, Msg::Lang(root));
    let text = super::read(hub, FILE).and_then(|row| row.words("text"));
    let mut host = Host::on(&shown_file(), FILE, text.unwrap_or_default());
    told(hub, &mut host, DraftAct::Open);
    host
}

/// A server that lists the scene's session, which the panes then show.
pub(crate) fn listed(hub: &mut Hub) {
    let sessions = format!(
        r#"{{"dir":"recv","frame":{{"jsonrpc":"2.0","id":2,"result":{{"sessions":[{{"sessionId":"{THREAD}","cwd":"/work/atlas-api","title":"Rate-limit uploads"}}]}}}}}}"#
    );
    let listed = [
        r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":2}}}"#,
        r#"{"dir":"recv","frame":{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"0"},"capabilities":{},"authMethods":[]}}}"#,
        r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":2,"method":"session/list","params":{}}}"#,
        &sessions,
    ];
    let _ = play(&mut hub.model, &listed.join("\n"));
}

/// A path of 62 letters: longer than one line of any phone.
pub const LONG: &str = "crates/panes/src/code_view/help/tests/über_the_long_way/mod.rs";

/// The mockup's file for a whole phone's screen, read or typed into, the thread it is of.
pub fn on_phone(hub: &mut Hub, typed: bool) -> ThreadId {
    match typed {
        true => unsaved(hub),
        false => served(hub, "[]"),
    };
    ThreadId::new(THREAD)
}

/// [`on_phone`]'s text under [`LONG`], in a folder no server keeps drafts of.
pub fn long(hub: &mut Hub) -> ThreadId {
    let thread = on_phone(hub, false);
    let text = super::read(hub, FILE).and_then(|row| row.words("text"));
    let row = Row::new(format!("file:{LONG}")).text("path", LONG);
    let row = row.text("text", text.unwrap_or_default());
    step(&mut hub.model, Msg::Feed(FILES, FeedEvent::Upsert(row)));
    if let Ok(file) = Address::new(Kind::File, LONG) {
        let run = Run::new(OPEN_FILE).on(Target::Thing(file));
        step(&mut hub.model, Msg::Command(Route::Model, run));
    }
    thread
}

/// Two lines changed and not saved.
fn unsaved(hub: &mut Hub) -> Host {
    let mut host = opened(hub, "");
    let typed = host.disk.replace("LIMIT: u32 = 20", "LIMIT: u32 = 30");
    let typed = typed.replace("Twenty uploads", "Thirty uploads");
    told(hub, &mut host, DraftAct::Type(typed));
    host
}

/// And the agent changed one of them in the file.
fn changed_under(hub: &mut Hub) -> Host {
    let mut host = unsaved(hub);
    let theirs = host.disk.replace("LIMIT: u32 = 20", "LIMIT: u32 = 25");
    host.yi_writes(&mut hub.model, &theirs);
    host
}

/// Everything a file's margin and its bars show at once: problems, breakpoints, lines not saved,
/// who wrote one, and a change made under them.
fn margin(hub: &mut Hub) {
    let mut host = changed_under(hub);
    let rows = [(14, (12, 15), "warning"), (20, (25, 45), "error")];
    wrong(hub, &mut host, rows);
    marks(hub);
    let server = Row::new("server:rust-analyzer")
        .cell("state", Value::Dot(Dot::Run))
        .text("server", "rust-analyzer")
        .text("language", "Rust")
        .text("status", "running");
    step(&mut hub.model, Msg::Feed(LSP, FeedEvent::Upsert(server)));
    let asks = step(&mut hub.model, Msg::Past(shown_file(), PastAct::Who(1)));
    past::answers(&mut hub.model, asks);
}

/// Two clashes and a change only Yi made, the clashes shown and the first ones settled so.
pub(in crate::code_view) fn clashing(hub: &mut Hub, sides: &[Side]) -> Host {
    let mut host = opened(hub, "");
    let refill = "None => Err(self.refill_at - now),";
    let typed = host.disk.replace("LIMIT: u32 = 20", "LIMIT: u32 = 30");
    let yours = "None => Err(self.refill_at\n                .saturating_duration_since(now)),";
    let theirs = "None => Err(self.refill_at\n                .checked_duration_since(now)\n                .unwrap_or_default()),";
    told(hub, &mut host, DraftAct::Type(typed.replace(refill, yours)));
    let wrote = host.disk.replace("LIMIT: u32 = 20", "LIMIT: u32 = 25");
    let wrote = wrote.replace(refill, theirs);
    let wrote = wrote.replace("Twenty uploads a minute", "Uploads a minute");
    host.yi_writes(&mut hub.model, &wrote);
    let picks = sides.iter().cloned().map(SettleAct::Pick);
    for act in std::iter::once(SettleAct::Open).chain(picks) {
        told(hub, &mut host, DraftAct::Settle(act));
    }
    host
}

/// The file with tests in it: one passed, one failed and one not run yet.
pub(crate) const TESTED: &str = "\
//! 日本: how many uploads a user gets.

pub fn left(used: u32) -> u32 {
    LIMIT.saturating_sub(used)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_the_burst() {
        assert_eq!(left(0), 20);
    }

    #[test]
    fn refuses_past_it() {
        assert_eq!(left(19), 0);
    }

    #[test]
    fn refills() {}
}
";

/// Its tests' signs beside breakpoints, problems and a line that is not saved.
fn beside(hub: &mut Hub) {
    let (mut host, _) = signed(hub);
    marks(hub);
    let typed = host
        .disk
        .replace("refuses_past_it() {", "refuses_past_it() { // é");
    told(hub, &mut host, DraftAct::Type(typed));
    let rows = [(13, (20, 27), "warning"), (17, (8, 23), "error")];
    wrong(hub, &mut host, rows);
}

/// Its signs after all of them were run again and did not build.
fn unbuilt(hub: &mut Hub) {
    let (_, mut bench) = signed(hub);
    let mut files = bench.list.files.clone();
    for test in files.iter_mut().flat_map(|file| &mut file.tests) {
        match test.state.finished() {
            true => (test.old, test.missed) = (true, true),
            false => test.run = 2,
        }
    }
    let run = TestRun {
        id: 2,
        what: FILE.to_owned(),
        state: RunState::Done,
        why: Some("The tests did not build".to_owned()),
        ..TestRun::default()
    };
    let news = AcpTestsChanged {
        files,
        run: Some(run),
        ..AcpTestsChanged::default()
    };
    bench.tell(&mut hub.model, news);
}

/// That file open, its tests' signs as the last run left them.
pub(crate) fn signed(hub: &mut Hub) -> (Host, benches::stand_in::Host) {
    let host = opened(hub, TESTED);
    let test = |name: &str, line, state| Test {
        name: format!("tests::{name}"),
        line,
        state,
        run: 1,
        ..Test::default()
    };
    let tests = vec![
        test("allows_the_burst", 12, TestState::Passed),
        test("refuses_past_it", 17, TestState::Failed),
        test("refills", 22, TestState::Idle),
    ];
    let list = AcpTestsChanged {
        files: vec![TestFile {
            path: FILE.to_owned(),
            tests,
            ..TestFile::default()
        }],
        ..AcpTestsChanged::default()
    };
    let thread = ThreadId::new(THREAD);
    let mut bench = benches::stand_in::Host::on(thread.clone(), list);
    let want = step(&mut hub.model, Msg::Tests(thread, TestsAct::Want));
    bench.answer(&mut hub.model, want);
    (host, bench)
}
