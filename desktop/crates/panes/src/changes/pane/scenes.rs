//! The pane's scenes: the mockup's two files (record 4.2) fed through the `changes` feed, and
//! the comment the frame draws under line 20.

use rune::{Cx, El};
use yd_core::feed::FeedEvent;
use yd_core::ids::{PaneId, RowId, ThreadId, WindowId};
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::commits::stand_in;
use yd_core::reduce::drafts::clashes::{BringFile, BringResult};
use yd_core::row::rows_from_json;
use yd_core::wire::replay::play;
use yd_ui::pane::{PaneCx, SCENE_PANE, Scene, Stage};
use yd_ui::win::{Hub, Win};

use crate::files::pane::frame::framed;
use crate::files::pane::scenes::feed;

use super::back::Back;
use super::{FEED, State, meta};

pub const SCENES: &[Scene] = &[
    Scene {
        name: "changes/empty",
        stage: Stage::Pane(PaneKind::Changes),
        setup: |hub| {
            let none = Msg::Feed(FEED, FeedEvent::Reset(Vec::new()));
            step(&mut hub.model, none);
        },
    },
    Scene {
        name: "changes/mockup",
        stage: Stage::View(mockup),
        setup: sample,
    },
    Scene {
        name: "changes/revert-asked",
        stage: Stage::Pane(PaneKind::Changes),
        setup: |hub| {
            session(hub);
            uncommitted(hub);
            let id = shown(hub);
            stand_in::looked(&mut hub.model, &id, GONE);
            if let Some(state) = hub.panes.get_mut::<State>(Some(SCENE_PANE)) {
                state.put_back = Some(Back::of_file("src/limit_old.rs", "g".to_owned()));
            }
        },
    },
    Scene {
        name: "changes/bring",
        stage: Stage::View(mockup),
        setup: |hub| bringing(hub, 8),
    },
    Scene {
        name: "changes/uncommitted",
        stage: Stage::Pane(PaneKind::Changes),
        setup: |hub| {
            session(hub);
            uncommitted(hub);
        },
    },
    Scene {
        name: "changes/bring-uncommitted",
        stage: Stage::Pane(PaneKind::Changes),
        setup: |hub| {
            session(hub);
            uncommitted(hub);
            brings(hub, 3);
        },
    },
    Scene {
        name: "changes/hook-running",
        stage: Stage::Pane(PaneKind::Changes),
        setup: |hub| {
            session(hub);
            uncommitted(hub);
            let id = shown(hub);
            stand_in::hook(&mut hub.model, &id);
        },
    },
    Scene {
        name: "changes/hook-refused",
        stage: Stage::Pane(PaneKind::Changes),
        setup: |hub| {
            session(hub);
            uncommitted(hub);
            let id = shown(hub);
            stand_in::refused(&mut hub.model, &id);
        },
    },
];

/// A deleted file, which has no piece to revert, and a renamed one with unsaved words.
const GONE: &str = r#"{"id": "gone", "branch": "rate-limit-uploads", "push": {"remote": "origin", "branch": "rate-limit-uploads", "ahead": 0},
 "files": [
  {"path": "src/limit_old.rs", "state": "deleted", "id": "g", "added": 0, "removed": 41, "patch": ""},
  {"path": "src/limit.rs", "state": "renamed", "from": "src/limits.rs", "id": "r", "added": 0, "removed": 0, "patch": "", "unsaved": true}]}"#;

/// Main clashing in `files` files with the shown thread's work, one of them settled.
pub fn bringing(hub: &mut Hub, files: usize) {
    sample(hub);
    let changes = hub.model.tables.get(FEED);
    let repo = changes.and_then(|table| table.find(&RowId::new("repo")).cloned());
    if let Some(repo) = repo {
        let moved = FeedEvent::Upsert(repo.text("moved", "2"));
        step(&mut hub.model, Msg::Feed(FEED, moved));
    }
    crate::code_view::edit::scenes::listed(hub);
    let thread = ThreadId::new(crate::code_view::edit::scenes::THREAD);
    clash(hub, thread, files);
}

/// Main on its way into the work of the session shown, as [`bringing`] has it.
pub fn brings(hub: &mut Hub, files: usize) {
    let id = shown(hub);
    clash(hub, id, files);
}

fn clash(hub: &mut Hub, thread: ThreadId, files: usize) {
    let name = |n: usize| match n {
        0 => "src/日本.rs".to_owned(),
        n => format!("src/part_{n}.rs"),
    };
    let files = (0..files).map(|n| BringFile {
        path: name(n),
        left: n,
    });
    let stands = BringResult {
        from: "main".to_owned(),
        into: "yi/1".to_owned(),
        active: true,
        files: files.collect(),
        ..BringResult::default()
    };
    let bring = hub.model.wire.brings.entry(thread).or_default();
    bring.stands = Some(stands);
}

/// A session a server lists, which the pane shows.
pub(super) fn session(hub: &mut Hub) {
    let up = r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":2}}}
{"dir":"recv","frame":{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":2,"info":{"name":"yi","version":"0"},"capabilities":{},"authMethods":[]}}}
{"dir":"send","frame":{"jsonrpc":"2.0","id":2,"method":"session/list","params":{}}}
{"dir":"recv","frame":{"jsonrpc":"2.0","id":2,"result":{"sessions":[{"sessionId":"019fb48d-5f2a-7c31-9d10-6f1f5a0c2b77","cwd":"/work/atlas-api","title":"Rate-limit uploads"}]}}}"#;
    let _ = play(&mut hub.model, up);
}

/// The session the scene's window shows, or a name no session has.
fn shown(hub: &Hub) -> ThreadId {
    let thread = yd_ui::shown::thread(hub, WindowId(0));
    thread.map_or_else(|| ThreadId::new(""), |thread| thread.id.clone())
}

/// The mockup's uncommitted work in the session shown.
pub fn uncommitted(hub: &mut Hub) {
    let id = shown(hub);
    stand_in::mockup(&mut hub.model, &id);
}

/// [`uncommitted`] with a narrow window's commit sheet up in `pane`.
pub fn committing(hub: &mut Hub, pane: PaneId) {
    uncommitted(hub);
    let id = shown(hub);
    if let Some(state) = hub.panes.get_mut::<State>(Some(pane)) {
        state.sheet = Some((id, None));
    }
}

/// The two files and the comment on line 20.
pub fn sample(hub: &mut Hub) {
    feed(hub, FEED, include_str!("../mockup.changes.json"));
    if let Some(state) = hub.panes.get_mut::<State>(Some(SCENE_PANE)) {
        state.comments =
            rows_from_json(include_str!("../mockup.comments.json")).unwrap_or_default();
    }
}

/// The pane under frame 14's tab bar: its own tab first, then the tabs it shares the bar with.
fn mockup(_win: &Win, hub: &Hub, cx: &mut Cx<Win>) -> El {
    let pane = PaneCx {
        hub,
        pane: SCENE_PANE,
        focused: true,
        edits: None,
    };
    let key = pane.key(PaneKind::Changes);
    let count = super::files(hub.model.tables.get(FEED)).len().to_string();
    let tabs = [
        ("Changes", count.as_str()),
        ("Files", ""),
        ("Report", ""),
        ("localhost:5173", ""),
        ("ci-ubuntu", ""),
    ];
    framed(
        &hub.model.tokens,
        &key,
        &tabs,
        &meta(&pane),
        (super::DEF.view)(&pane, cx),
    )
}
