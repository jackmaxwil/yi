//! What a person picking and committing would notice if it broke, on Rune's in-process runtime.

use std::cell::RefCell;
use std::error::Error;
use std::rc::Rc;

use rune::{Cx, El, Env, Ime, Key, Runtime, col};
use yd_core::feed::SourceCmd;
use yd_core::ids::{Millis, ThreadId, WindowId};
use yd_core::model::Model;
use yd_core::msg::{Effect, Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::commits::{CommitAct, Tick, stand_in};
use yd_core::wire::replay::play;
use yd_ui::grid_view::view::{alone, narrow};
use yd_ui::pane::{PaneDef, SCENE_PANE, Stage};
use yd_ui::win::{Hub, Win};

use super::super::scenes::{brings, session, uncommitted};
use super::super::{DEF, State};
use super::{follow, sheet};
use crate::test_support::{press, tap};

type Check = Result<(), Box<dyn Error>>;

static DEFS: &[&PaneDef] = &[&DEF];
const UPLOAD: &str = "src/routes/upload.rs";
const MESSAGE: &str = "Limit uploads to 30 a minute per user\n\nA blocked request gets 429, with Retry-After counted from the next refill.";
/// A second session, listed beside the scene's.
const OTHER: &str = r#"{"dir":"send","frame":{"jsonrpc":"2.0","id":7,"method":"session/list","params":{}}}
{"dir":"recv","frame":{"jsonrpc":"2.0","id":7,"result":{"sessions":[{"sessionId":"019fb48d-5f2a-7c31-9d10-6f1f5a0c2b99","cwd":"/work/other","title":"Other"}]}}}"#;

/// The pane alone, and the sheet over it where the window is a phone's.
fn root(win: &Win, cx: &mut Cx<Win>) -> El {
    let Ok(hub) = win.hub.try_borrow() else {
        return col();
    };
    let sheet = sheet(win, &hub, SCENE_PANE, (34.0, 700.0));
    let pane = alone(win, &hub, cx, PaneKind::Changes);
    col().w_full().h_full().child(pane).children(sheet)
}

struct Desk {
    rt: Runtime<Win>,
    asks: Rc<RefCell<Vec<Effect>>>,
    now: u64,
}

impl Desk {
    fn open(size: (f32, f32), set: impl FnOnce(&mut Hub)) -> Result<Desk, Box<dyn Error>> {
        let hub = Hub::new(DEFS, Vec::new());
        let asks = Rc::<RefCell<Vec<Effect>>>::default();
        {
            let mut hub = hub.try_borrow_mut()?;
            hub.stage = Stage::Pane(PaneKind::Changes);
            session(&mut hub);
            set(&mut hub);
            let sink = asks.clone();
            hub.set_sink(move |effect| sink.borrow_mut().push(effect));
        }
        let rt = Runtime::new(Win::new(hub, WindowId(0)), root, size, Env::new(true, 1.0));
        let mut desk = Desk {
            rt,
            asks,
            now: 10_000,
        };
        desk.pass();
        Ok(desk)
    }

    fn mac() -> Result<Desk, Box<dyn Error>> {
        Desk::open((900.0, 760.0), uncommitted)
    }

    fn phone() -> Result<Desk, Box<dyn Error>> {
        Desk::open((402.0, 760.0), |hub| {
            hub.model.tokens = yd_ui::theme::scale::phone(hub.model.tokens.clone(), 1.0);
            narrow::set(hub, WindowId(0), true);
            uncommitted(hub);
        })
    }

    /// Polls and draws until what the last thing changed is on show.
    fn pass(&mut self) {
        for _ in 0..30 {
            self.now += 16;
            let now = Millis(self.now);
            self.rt.update(move |win, tx| _ = follow(win, tx, now));
            self.rt.frame(0.016);
        }
    }

    fn tap(&mut self, key: &str) -> Check {
        tap(&mut self.rt, &format!("changes-0.{key}"), |_| ())?;
        self.pass();
        Ok(())
    }

    /// Presses what says just `words`.
    fn click(&mut self, words: &str) -> Check {
        let all = self.rt.elements();
        let mut live = all.iter().filter(|e| !e.exiting);
        let hit = live.find(|e| e.text.as_deref() == Some(words));
        let [x, y, w, h] = hit.ok_or(format!("no {words}"))?.rect;
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        self.rt.pointer_move(x, y);
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
        self.pass();
        Ok(())
    }

    fn has(&self, key: &str) -> bool {
        let key = format!("changes-0.{key}");
        let all = self.rt.elements();
        all.iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some(&key))
    }

    fn says(&self, key: &str) -> Option<String> {
        let key = format!("changes-0.{key}");
        let all = self.rt.elements();
        let mut live = all.iter().filter(|e| !e.exiting);
        live.find(|e| e.key.as_deref() == Some(&key))?.text.clone()
    }

    /// The words drawn, one string.
    fn words(&self) -> String {
        let all = self.rt.elements();
        let live = all.iter().filter(|e| !e.exiting);
        let words: Vec<String> = live.filter_map(|e| e.text.clone()).collect();
        words.join("\n")
    }

    /// The last ask of `method` the app sent, taken with everything else it sent.
    fn asked(&self, method: &str) -> Result<(String, Effect), Box<dyn Error>> {
        for effect in self.asks.take().into_iter().rev() {
            if let Some((of, params)) = stand_in::ask(&effect)
                && of == method
            {
                return Ok((params, effect));
            }
        }
        Err(format!("{method} was not asked").into())
    }

    fn answer(&mut self, asked: Effect, result: &str) -> Check {
        let mut next = Vec::new();
        self.model(|model| next = stand_in::answer(model, &[asked], "result", result))?;
        self.asks.borrow_mut().extend(next);
        Ok(())
    }

    /// The host's next looks at the folder, one after the other.
    fn looks(&mut self, answers: [&str; 2]) -> Check {
        for answer in answers {
            self.now += 4_000;
            self.pass();
            let (_, asked) = self.asked("_yi/changes")?;
            self.answer(asked, answer)?;
        }
        Ok(())
    }

    /// Does `change` as the host or another app would, and lets it show.
    fn model(&mut self, change: impl FnOnce(&mut Model)) -> Check {
        change(&mut self.rt.state.hub.try_borrow_mut()?.model);
        self.rt.invalidate();
        self.pass();
        Ok(())
    }

    fn thread(&self) -> Result<ThreadId, Box<dyn Error>> {
        let hub = self.rt.state.hub.try_borrow()?;
        let shown = yd_ui::shown::of_pane(&hub, SCENE_PANE);
        Ok(shown.ok_or("no thread is shown")?.id.clone())
    }
}

/// Dies with a line nobody ticked sent for a commit, or the box a person pressed left as it was.
#[test]
fn only_what_is_ticked_is_sent() -> Check {
    let mut desk = Desk::mac()?;
    let words = desk.words();
    assert!(words.contains("Editing"), "{words}");
    desk.tap("foot.commit")?;
    let (sent, _) = desk.asked("_yi/commit")?;
    assert!(sent.contains("Limit uploads to 30 a minute per user"));
    let pieces = r#""pieces":[{"path":"src/middleware/rate_limit.rs","id":"f1"},{"path":"src/routes/upload.rs","id":"f2","hunks":["h1"]}]"#;
    assert!(sent.contains(pieces), "{sent}");

    let mut desk = Desk::mac()?;
    desk.tap(&format!("tick.{UPLOAD}:0"))?;
    desk.tap(&format!("tick.{UPLOAD}:1"))?;
    desk.tap("tick.src/middleware/rate_limit.rs")?;
    desk.tap("foot.commit")?;
    let (sent, _) = desk.asked("_yi/commit")?;
    let pieces = r#""pieces":[{"path":"src/routes/upload.rs","id":"f2","hunks":["h2"]}]"#;
    assert!(sent.contains(pieces), "{sent}");
    Ok(())
}

/// Dies with a second press asked for a piece, or another piece than the one pressed put back.
#[test]
fn one_press_reverts_the_piece_it_is_on() -> Check {
    let mut desk = Desk::mac()?;
    desk.tap(&format!("acts.{UPLOAD}:1.back"))?;
    let (sent, _) = desk.asked("_yi/revert_hunk")?;
    assert!(
        sent.contains(UPLOAD) && sent.contains(r#""id":"h2""#),
        "{sent}"
    );
    Ok(())
}

/// Dies with a line's menu aimed at the folder's list while the pane shows what is uncommitted:
/// the piece it found could be another.
#[test]
fn a_lines_menu_reverts_its_uncommitted_piece() -> Check {
    use yd_core::address::uri::Address;
    use yd_core::kind::Kind;
    let mut desk = Desk::mac()?;
    let found = |desk: &Desk, path: &str, n: u32| -> Result<_, Box<dyn Error>> {
        let line = Address::new(Kind::Lines, path)?.part(format!("L{n}"));
        let hub = desk.rt.state.hub.try_borrow()?;
        Ok(super::super::hunk_at(&hub, WindowId(0), &line))
    };
    let fresh = found(&desk, "src/middleware/rate_limit.rs", 3)?.err();
    assert_eq!(fresh, Some("A new file has no earlier version"));
    let same = found(&desk, UPLOAD, 31)?.err();
    assert_eq!(same, Some("Nothing here changed"));
    // The second is in a file Yi is still writing, whose lines are folded away.
    for (path, n, id) in [(UPLOAD, 32, "h2"), ("tests/upload.rs", 42, "h3")] {
        desk.click("Branch")?;
        // Pressed in the branch's list, the line is that list's, which is empty here.
        let key = format!("changes-0.row.{path}:0:1.L{n}");
        desk.rt.update(|win, _| {
            _ = yd_ui::menu::context::secondary(win, [0.0, 0.0], &key, None);
        });
        assert!(found(&desk, path, n)?.is_err());
        desk.rt
            .update(|win, _| _ = yd_ui::menu::context::close(win));
        let back = found(&desk, path, n)??;
        desk.rt.update(|win, tx| super::super::offer(win, tx, back));
        desk.pass();
        let (sent, _) = desk.asked("_yi/revert_hunk")?;
        assert!(sent.contains(&format!(r#""id":"{id}""#)), "{sent}");
    }
    Ok(())
}

/// Dies with the rest of a long piece out of reach, or the count over it wrong.
#[test]
fn a_long_piece_opens_whole() -> Check {
    let mut desk = Desk::mac()?;
    assert!(desk.words().contains("14 more lines"));
    assert!(!desk.words().contains("checked_sub"));
    let rest = desk.rt.elements().into_iter().find_map(|e| {
        let key = e.key?;
        key.contains(".rest.").then_some(key)
    });
    let rest = rest.ok_or("no rest row")?;
    desk.tap(rest.trim_start_matches("changes-0."))?;
    assert!(!desk.words().contains("14 more lines"));
    assert!(desk.words().contains("checked_sub"), "{}", desk.words());
    Ok(())
}

/// Dies with typed words lost, sent under another session's name, or ⌘↵ in the message a newline.
#[test]
fn the_message_is_typed_and_committed_from_the_keys() -> Check {
    let mut desk = Desk::mac()?;
    desk.tap("foot.message")?;
    press(&mut desk.rt, Key::Text("a".into()), true);
    desk.rt.ime(Ime::Commit("Größe 日本".into()));
    desk.pass();
    press(&mut desk.rt, Key::Enter, true);
    let (sent, _) = desk.asked("_yi/commit")?;
    assert!(sent.contains("Größe 日本"), "{sent}");

    let mut desk = Desk::mac()?;
    let first = desk.thread()?;
    let other = ThreadId::new("019fb48d-5f2a-7c31-9d10-6f1f5a0c2b99");
    {
        let mut hub = desk.rt.state.hub.try_borrow_mut()?;
        play(&mut hub.model, OTHER)?;
        stand_in::mockup(&mut hub.model, &other);
        let write = CommitAct::Write("The other's own".to_owned());
        step(&mut hub.model, Msg::Commit(other.clone(), write));
        yd_ui::shown::pick(&mut hub, WindowId(0), other.clone());
    }
    desk.rt.invalidate();
    desk.pass();
    assert_eq!(desk.thread()?, other);
    let words = desk.words();
    assert!(words.contains("The other's own"), "{words}");
    assert!(!words.contains("Limit uploads to 30"), "{words}");
    desk.tap("foot.commit")?;
    let (sent, _) = desk.asked("_yi/commit")?;
    assert!(sent.contains("The other's own"), "{sent}");
    let hub = desk.rt.state.hub.try_borrow()?;
    let kept = hub.model.wire.commits.get(&first).ok_or("lost")?;
    assert_eq!(kept.message, MESSAGE);
    Ok(())
}

/// Dies with a refused commit's words hidden, a running hook that cannot be stopped, or a second
/// commit offered over it.
#[test]
fn a_hook_is_read_and_stopped() -> Check {
    let mut desk = Desk::mac()?;
    let id = desk.thread()?;
    desk.model(|model| _ = stand_in::hook(model, &id))?;
    assert!(desk.words().contains("Diff in src/routes/upload.rs:32"));
    assert!(!desk.has("foot.commit"), "a second commit is offered");
    desk.tap("foot.stop")?;
    desk.asked("_yi/commit_stop")?;

    let mut desk = Desk::mac()?;
    desk.model(|model| stand_in::refused(model, &id))?;
    let words = desk.words();
    assert!(words.contains("Nothing was committed."), "{words}");
    assert!(words.contains("Diff in src/routes/upload.rs:32"), "{words}");
    assert!(desk.has("foot.commit"), "it cannot be tried again");
    Ok(())
}

/// Dies with a push that waits for a second press.
#[test]
fn one_press_commits_and_pushes() -> Check {
    let mut desk = Desk::mac()?;
    desk.tap("foot.commit-push")?;
    let (_, asked) = desk.asked("_yi/commit")?;
    desk.answer(asked, r#"{"sha": "b534cf93aa"}"#)?;
    desk.asked("_yi/push")?;
    Ok(())
}

/// Dies with a host that has no such verb leaving the pane broken, silent, or asking for ever.
#[test]
fn an_older_host_is_said_in_plain_words() -> Check {
    let mut desk = Desk::open((900.0, 760.0), |hub| {
        uncommitted(hub);
        // The same link and session, as if nothing had been asked yet.
        hub.model.wire.commits = Default::default();
    })?;
    let (_, asked) = desk.asked("_yi/changes")?;
    let unknown = r#"{"code":-32601,"message":"Method not found"}"#;
    desk.model(|model| _ = stand_in::answer(model, &[asked], "error", unknown))?;
    assert!(
        desk.words().contains("Update Yi on this computer"),
        "{}",
        desk.words()
    );
    assert!(!desk.has("scope"), "scopes with nothing behind them");
    desk.now += 60_000;
    desk.pass();
    assert!(
        desk.asked("_yi/changes").is_err(),
        "it is asked again and again"
    );
    Ok(())
}

/// Dies with a phone's commit sheet that will not open after a commit, stays up over a finished
/// one, or goes away with a refusal unread.
#[test]
fn a_phone_commits_from_the_sheet() -> Check {
    let mut desk = Desk::phone()?;
    assert!(!desk.has("foot.sheet"), "the sheet came up by itself");
    desk.tap("foot.open")?;
    let branch = desk.says("foot.branch");
    assert_eq!(branch.as_deref(), Some("rate-limit-uploads"));
    desk.tap("foot.commit")?;
    let (_, asked) = desk.asked("_yi/commit")?;
    desk.answer(
        asked,
        r#"{"refused":"The pre-commit hook refused it.","output":"no"}"#,
    )?;
    assert!(desk.has("foot.sheet"), "the refusal went with the sheet");
    desk.tap("foot.commit")?;
    let (_, asked) = desk.asked("_yi/commit")?;
    desk.answer(asked, r#"{"sha": "b534cf93aa"}"#)?;
    assert!(!desk.has("foot.sheet"), "it stays over a finished commit");
    assert!(desk.words().contains("Committed b534cf93."));
    desk.tap("foot.open")?;
    assert!(
        desk.has("foot.sheet"),
        "it cannot be opened for the next one"
    );
    desk.tap("foot.shut")?;
    assert!(!desk.has("foot.sheet"));
    Ok(())
}

/// Dies with a message too long for the phone pushing Commit off its window.
#[test]
fn a_long_message_keeps_commit_in_the_window() -> Check {
    let mut desk = Desk::phone()?;
    let id = desk.thread()?;
    let long = CommitAct::Write("One more line of a long message.\n".repeat(200));
    desk.model(|model| _ = step(model, Msg::Commit(id, long)))?;
    desk.tap("foot.open")?;
    let all = desk.rt.elements();
    let at = |key: &str| all.iter().find(|e| e.key.as_deref() == Some(key));
    let sheet = at("changes-0.foot.sheet").ok_or("no sheet")?.rect;
    assert!(sheet[1] >= 26.0, "it starts at {}", sheet[1]);
    desk.tap("foot.commit")?;
    desk.asked("_yi/commit")?;
    Ok(())
}

/// Dies with later work moving a person's view, or a session's first work left unshown.
#[test]
fn a_picked_view_stays() -> Check {
    let mut desk = Desk::mac()?;
    let id = desk.thread()?;
    let scope = |desk: &Desk| -> Result<_, Box<dyn Error>> {
        let hub = desk.rt.state.hub.try_borrow()?;
        let state = hub.panes.get::<State>(Some(SCENE_PANE)).ok_or("none")?;
        Ok(state.scope.clone())
    };
    assert_eq!(scope(&desk)?, Some((id.clone(), super::Scope::Uncommitted)));
    desk.click("This turn")?;
    assert!(desk.words().contains("No changes"), "{}", desk.words());
    desk.now += 4_000;
    desk.pass();
    let (_, asked) = desk.asked("_yi/changes")?;
    desk.answer(asked, r#"{"id": "2", "files": [{"path": "new.rs", "state": "new", "id": "n", "added": 1, "removed": 0, "patch": ""}]}"#)?;
    assert_eq!(scope(&desk)?, Some((id, super::Scope::Turn)));
    Ok(())
}

/// Dies with the branch's files and commits as they were read before main moved, on a phone, whose
/// feed reads only as it is asked to.
#[test]
fn the_branch_is_read_afresh_as_it_is_picked() -> Check {
    let mut desk = Desk::phone()?;
    let reads = |desk: &Desk| {
        let refresh = Effect::Source(super::super::FEED, SourceCmd::Refresh);
        desk.asks
            .take()
            .iter()
            .filter(|one| **one == refresh)
            .count()
    };
    desk.pass();
    assert_eq!(reads(&desk), 0, "nobody picked it");
    for (scope, read) in [("This turn", 0), ("Branch", 1), ("Uncommitted", 0)] {
        desk.click(scope)?;
        assert_eq!(reads(&desk), read, "{scope}");
    }
    Ok(())
}

/// Dies with Commit pressed to no end when nothing is ticked.
#[test]
fn nothing_ticked_leaves_commit_off() -> Check {
    for phone in [false, true] {
        let mut desk = if phone { Desk::phone()? } else { Desk::mac()? };
        let id = desk.thread()?;
        let ticked = |desk: &Desk| -> Result<_, Box<dyn Error>> {
            let hub = desk.rt.state.hub.try_borrow()?;
            let commit = hub.model.wire.commits.get(&id).ok_or("no work")?;
            let on = commit
                .files()
                .iter()
                .filter(|file| commit.picks.file(file) != Tick::Off);
            Ok(on.map(|file| file.path.clone()).collect::<Vec<_>>())
        };
        let all = ticked(&desk)?;
        for path in all.clone() {
            let whole = CommitAct::Tick(path, None);
            desk.model(|model| drop(step(model, Msg::Commit(id.clone(), whole))))?;
        }
        // One ticked in part is ticked whole first.
        for path in ticked(&desk)? {
            let whole = CommitAct::Tick(path, None);
            desk.model(|model| drop(step(model, Msg::Commit(id.clone(), whole))))?;
        }
        desk.tap(if phone { "foot.open" } else { "foot.commit" })?;
        assert!(desk.asked("_yi/commit").is_err() && !desk.has("foot.sheet"));
        if !phone {
            desk.tap("foot.message")?;
            press(&mut desk.rt, Key::Enter, true);
            desk.pass();
            assert!(desk.words().contains("Nothing ticked"), "{}", desk.words());
            let path = all.first().cloned().ok_or("no file")?;
            let tick = CommitAct::Tick(path, None);
            desk.model(|model| drop(step(model, Msg::Commit(id.clone(), tick))))?;
            desk.pass();
            assert!(!desk.words().contains("Nothing ticked"), "{}", desk.words());
        }
    }
    Ok(())
}

/// Dies with main's way in shown in one of the scopes alone, twice in it, or in place of what a
/// commit is made with, at a window's width or a phone's.
#[test]
fn main_is_brought_in_from_every_scope() -> Check {
    for phone in [false, true] {
        let mut desk = if phone { Desk::phone()? } else { Desk::mac()? };
        let id = desk.thread()?;
        brings(&mut *desk.rt.state.hub.try_borrow_mut()?, 3);
        for scope in super::super::SCOPES {
            {
                let mut hub = desk.rt.state.hub.try_borrow_mut()?;
                let state = hub.panes.get_mut::<State>(Some(SCENE_PANE)).ok_or("none")?;
                state.scope = Some((id.clone(), scope));
            }
            desk.rt.invalidate();
            desk.pass();
            let words = desk.words();
            assert_eq!(words.matches("2 left").count(), 1, "{scope:?}: {words}");
            assert_eq!(words.matches("src/part_1.rs").count(), 1, "{words}");
            assert_eq!(desk.has("foot"), scope == super::Scope::Uncommitted);
        }
    }
    Ok(())
}

/// Dies with the session's own work offered for a commit while the pane says it shows the
/// project's folder.
#[test]
fn the_project_folder_offers_no_commit() -> Check {
    let mut desk = Desk::mac()?;
    assert!(desk.has("foot.commit"));
    desk.rt.update(|win, _| yd_ui::shown::flip_project(win));
    desk.pass();
    assert!(!desk.has("foot.commit"));
    desk.rt.update(|win, _| yd_ui::shown::flip_project(win));
    desk.pass();
    assert!(desk.has("foot.commit"));
    Ok(())
}

/// The folder of a chat in "süb", on branch "wörk" with two commits to push: a program that lost
/// its bit, a picture, a deleted file and a new one.
const AWAY: &str = r#"{"id": "away", "branch": "wörk", "note": "This chat is in süb; what shows here is the whole repository's.",
 "push": {"remote": "team/日本", "branch": "wörk", "ahead": 2},
 "files": [
  {"path": "run 日本.sh", "state": "modified", "id": "m", "added": 0, "removed": 0, "note": "It can no longer be run as a program."},
  {"path": "a.png", "state": "modified", "id": "b", "added": 0, "removed": 0, "note": "A binary file."},
  {"path": "gone.rs", "state": "deleted", "id": "g", "added": 0, "removed": 1, "patch": "", "note": "Deleted."},
  {"path": "new.rs", "state": "new", "id": "n", "added": 1, "removed": 0, "patch": "", "note": "New."}]}"#;

/// Dies when a person cannot read that the list covers more than the chat's folder, on either app,
/// or on a phone which branch a commit lands on and where else a push of it goes.
#[test]
fn both_apps_say_where_the_work_goes() -> Check {
    for (mut desk, opens) in [(Desk::mac()?, false), (Desk::phone()?, true)] {
        let id = desk.thread()?;
        desk.looks([r#"{"id":"0","files":[]}"#, AWAY])?;
        let told = "This chat is in süb; what shows here is the whole repository's.";
        assert!(desk.words().contains(told), "{}", desk.words());
        assert!(
            desk.words()
                .contains("It can no longer be run as a program.")
        );
        desk.model(|model| {
            _ = step(model, Msg::Commit(id, CommitAct::Write("Größe".to_owned())));
        })?;
        if opens {
            desk.tap("foot.open")?;
            let branch = desk.says("foot.branch");
            assert_eq!(branch.as_deref(), Some("wörk → team/日本/wörk"));
        }
        desk.tap("foot.commit")?;
        let (sent, _) = desk.asked("_yi/commit")?;
        assert!(sent.contains(r#""branch":"wörk""#), "{sent}");
    }
    Ok(())
}

/// Dies when a file with no pieces to show, as a picture or a deleted one, cannot be put back, or
/// is put back on one press.
#[test]
fn a_file_without_pieces_is_put_back_whole() -> Check {
    let mut desk = Desk::mac()?;
    desk.looks([r#"{"id":"0","files":[]}"#, AWAY])?;
    // The mode, the picture and the deleted file have one; the new file has no version to go to.
    for (path, has) in [("run 日本.sh", true), ("a.png", true), ("new.rs", false)] {
        assert_eq!(desk.has(&format!("row.{path}.back")), has, "{path}");
    }
    desk.tap("row.gone.rs.back")?;
    assert!(desk.asked("_yi/revert_hunk").is_err(), "sent on one press");
    assert!(desk.words().contains("Revert?"));
    desk.click("Branch")?;
    desk.click("Uncommitted")?;
    assert!(
        !desk.words().contains("Revert?"),
        "the question outlived its view"
    );
    desk.tap("row.gone.rs.back")?;
    desk.click("Revert")?;
    let (sent, _) = desk.asked("_yi/revert_hunk")?;
    assert!(
        sent.contains(r#""path":"gone.rs""#) && sent.contains(r#""id":"g""#),
        "{sent}"
    );
    Ok(())
}

/// Dies when a draft that takes long cannot be stopped.
#[test]
fn a_draft_is_stopped_from_its_own_button() -> Check {
    let mut desk = Desk::mac()?;
    desk.tap("foot.draft")?;
    desk.asked("_yi/commit_message")?;
    assert!(desk.has("foot.drafting") && desk.words().contains("Stop"));
    desk.tap("foot.draft")?;
    desk.asked("_yi/commit_stop")?;
    Ok(())
}

/// Dies when Yi's draft is offered over words the person wrote, on a Mac or a phone.
#[test]
fn no_draft_is_offered_over_a_persons_words() -> Check {
    for mut desk in [Desk::mac()?, Desk::phone()?] {
        let id = desk.thread()?;
        if desk.has("foot.open") {
            desk.tap("foot.open")?;
        }
        assert!(desk.words().contains("Draft"), "{}", desk.words());
        for (words, offered) in [("Größe", false), ("", true)] {
            let write = CommitAct::Write(words.to_owned());
            let id = id.clone();
            desk.model(|model| _ = step(model, Msg::Commit(id, write)))?;
            assert_eq!(desk.has("foot.draft"), offered, "{words}");
        }
    }
    Ok(())
}
