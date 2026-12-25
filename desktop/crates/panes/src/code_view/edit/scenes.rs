//! The file being typed into: unsaved, changed on disk under the words, and both texts shown.
//! A stand-in for the server answers what the app really asks, so the state is the reducer's.

use yd_core::feed::{FILES, FeedEvent};
use yd_core::ids::{Millis, ThreadId};
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::benches::{self, AcpTestsChanged, Test, TestFile, TestState, TestsAct};
use yd_core::reduce::drafts::stand_in::Host;
use yd_core::reduce::drafts::{DraftAct, DraftId, DraftMsg};
use yd_core::row::Row;
use yd_core::wire::replay::play;
use yd_ui::pane::{SCENE_PANE, Scene, Stage};
use yd_ui::theme::scale::phone;
use yd_ui::win::Hub;

use super::super::pane::scenes::{FILE, file};
use super::Editor;
use crate::debugger::pane::scenes::marked;

pub(in crate::code_view) const SCENES: &[Scene; 9] = &[
    scene("code/unsaved", |hub| {
        unsaved(hub);
    }),
    scene("code/changed-under", |hub| {
        changed_under(hub);
    }),
    scene("code/compare", |hub| {
        changed_under(hub);
        if let Some(editor) = hub.panes.get_mut::<Editor>(Some(SCENE_PANE)) {
            editor.compare = Some(0);
        }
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
    scene("code/test-signs", |hub| {
        signed(hub);
    }),
    scene("code/test-signs-phone", |hub| {
        signed(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
    scene("code/breakpoints", marked),
    scene("code/breakpoints-phone", |hub| {
        marked(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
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

/// The session of the scenes, listed by a server that is there.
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

/// The mockup's file open in a session that a server lists, holding `text`; as it is for none.
pub(crate) fn opened(hub: &mut Hub, text: &str) -> Host {
    file(hub);
    if !text.is_empty() {
        let row = Row::new(format!("file:{FILE}"));
        let row = row.text("path", FILE).text("text", text);
        step(&mut hub.model, Msg::Feed(FILES, FeedEvent::Upsert(row)));
    }
    listed(hub);
    let text = super::read(hub, FILE).and_then(|row| row.words("text"));
    let mut host = Host::on(&shown_file(), FILE, text.unwrap_or_default());
    told(hub, &mut host, DraftAct::Open);
    host
}

/// Two lines changed and not saved.
fn unsaved(hub: &mut Hub) -> Host {
    let mut host = opened(hub, "");
    let typed = host.disk.replace("LIMIT: u32 = 20", "LIMIT: u32 = 30");
    let typed = typed.replace("Twenty uploads", "Thirty uploads");
    told(hub, &mut host, DraftAct::Type(typed));
    let now = Millis(hub.model.now.0.saturating_add(4_000));
    if let Some(editor) = hub.panes.get_mut::<Editor>(Some(SCENE_PANE)) {
        editor.now = now;
    }
    host
}

/// And the agent changed one of them in the file.
fn changed_under(hub: &mut Hub) {
    let mut host = unsaved(hub);
    let theirs = host.disk.replace("LIMIT: u32 = 20", "LIMIT: u32 = 25");
    host.yi_writes(&mut hub.model, &theirs);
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
