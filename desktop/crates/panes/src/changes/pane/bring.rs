//! The branch a chat's work began from has moved on: bringing it in, and the files that clash,
//! each settled in the Code pane.

use std::hash::{DefaultHasher, Hash, Hasher};

use rune::{Cursor, El, Tx, col, row, spacer, text};
use yd_core::address::uri::Address;
use yd_core::feed::Table;
use yd_core::ids::{PaneId, RowId, ThreadId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::reduce::drafts::clashes::{BringAsk, BringFile, BringResult, STOP, clashing};
use yd_core::reduce::drafts::{DraftAct, DraftId, DraftMsg, SettleAct};
use yd_core::tokens::Tokens;
use yd_ui::grid_view::view::open_file;
use yd_ui::kit::button::{Button, button};
use yd_ui::pane::PaneCx;
use yd_ui::shown;
use yd_ui::theme::look::{CODE_LINE, META, colour, white};
use yd_ui::theme::scale::line_hit;
use yd_ui::win::{Win, ask, dispatch};

use super::change;

/// Files listed; those still open come first, so the rest show as these are settled.
const LISTED: usize = 6;

/// What a person did to the rows themselves.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Seen {
    /// Stop waits for a second press.
    stopping: bool,
    /// What an ask came to, read and put away.
    read: Option<String>,
}

fn tell(win: &mut Win, thread: &ThreadId, ask: BringAsk) {
    dispatch(win, Msg::Draft(DraftMsg::Bring(thread.clone(), ask)));
}

/// Opens a clashing file with its clashes up.
fn settle(win: &mut Win, tx: &mut Tx, id: &DraftId) {
    let settle = DraftAct::Settle(SettleAct::Open);
    dispatch(win, Msg::Draft(DraftMsg::Act(id.clone(), settle)));
    if let Ok(file) = Address::new(Kind::File, &id.path) {
        open_file(win, tx, file);
    }
}

/// Asks how the branch stands once its base has commits it lacks, and when either moves.
fn look(key: &str, thread: &ThreadId, table: Option<&Table>) -> Option<El> {
    let repo = table?.find(&RowId::new("repo"))?;
    repo.words("moved").filter(|moved| *moved != "0")?;
    let mut at = DefaultHasher::new();
    for cell in ["branch", "commit", "moved"] {
        repo.words(cell).hash(&mut at);
    }
    let name = format!("{key}.bring.{}.{}.ask", thread.as_str(), at.finish());
    let look = DraftMsg::Bring(thread.clone(), BringAsk::Look);
    Some(ask(name, Msg::Draft(look)))
}

fn words(stands: &BringResult) -> Option<String> {
    let from = &stands.from;
    if stands.old_git {
        return stands.refused.clone();
    }
    if !stands.active {
        let offered = stands.refused.is_none() && !from.is_empty();
        return offered.then(|| match stands.project {
            true => format!(
                "{from} has moved on. It goes into {}, in the project folder.",
                stands.into
            ),
            false => format!("{from} has moved on."),
        });
    }
    let open = stands.files.iter().filter(|file| file.left > 0).count();
    Some(match (stands.files.len(), open) {
        (0, _) => format!("{from} comes in without a clash."),
        (_, 0) => format!("Every clash with {from} is settled."),
        _ => format!("{}.", clashing(from, &stands.files)),
    })
}

/// Under the bar: what can be brought in, what clashes, and what the last ask came to.
pub fn rows(pane: &PaneCx<'_>, key: &str, table: Option<&Table>, seen: &Seen) -> Option<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let thread = pane.thread()?;
    let folder = shown::works_in(pane.hub, thread);
    let list = col().key(format!("{key}.bring")).w_full();
    let list = list.children(look(key, &thread.id, table));
    let Some(bring) = pane.model().wire.brings.get(&thread.id) else {
        return Some(list);
    };
    let line = || {
        row()
            .w_full()
            .px(8.0)
            .py(3.0)
            .gap(8.0)
            .center_y()
            .flex_wrap()
    };
    let said = |words: &str, ink| {
        // A command to copy keeps the quotes it is run with.
        let words = match words.contains('`') {
            true => words.to_owned(),
            false => words.replace('\'', "’"),
        };
        let words = text(words).font(META).color(colour(ink));
        words.wrap_anywhere().min_w(0.0).shrink().selectable(true)
    };
    let does = |part: &str, words: &str, kind, go: fn(&mut Win, PaneId, &ThreadId)| {
        let thread = thread.id.clone();
        let does = button(tokens, kind, words, None).key(format!("{key}.bring-{part}"));
        does.on_press(move |win: &mut Win, tx: &mut Tx| {
            go(win, id, &thread);
            tx.wake_after(std::time::Duration::ZERO);
        })
    };
    let last = bring
        .said
        .as_ref()
        .filter(|said| seen.read.as_ref() != Some(said));
    let last = last.map(|last| {
        let read = last.clone();
        let ok = button(tokens, Button::Ghost, "OK", None)
            .key(format!("{key}.bring-ok"))
            .on_press(move |win: &mut Win| {
                change(win, id, |s| s.bring.read = Some(read.clone()));
            });
        line()
            .child(said(last, tokens.fg))
            .child(spacer())
            .child(ok)
    });
    let list = list.children(last);
    let stands = bring.stands.as_ref();
    let Some((stands, words)) = stands.and_then(|stands| Some((stands, words(stands)?))) else {
        return Some(list);
    };
    let head = line().child(said(&words, tokens.fg)).child(spacer());
    if bring.busy() {
        let stop = bring.finishing().then(|| {
            does("halt", "Stop", Button::Ghost, |win, _, thread| {
                tell(win, thread, BringAsk::Stop);
            })
        });
        let head = head.child(said("Working…", tokens.faint)).children(stop);
        return Some(list.child(head));
    }
    if stands.old_git {
        let again = does("again", "Look again", Button::Ghost, |win, _, thread| {
            tell(win, thread, BringAsk::Look);
        });
        return Some(list.child(head.child(again)));
    }
    if !stands.active {
        let name = format!("Bring {} in", stands.from);
        let start = does("start", &name, Button::Plain, |win, pane, thread| {
            change(win, pane, |s| s.bring = Seen::default());
            tell(win, thread, BringAsk::Start);
        });
        return Some(list.child(head.child(start)));
    }
    if seen.stopping {
        let sure = said(STOP, tokens.fg);
        let yes = does("stop-yes", "Stop", Button::Plain, |win, pane, thread| {
            change(win, pane, |s| s.bring = Seen::default());
            tell(win, thread, BringAsk::Abandon);
        });
        let no = does("stop-no", "Go on", Button::Ghost, |win, pane, _| {
            change(win, pane, |s| s.bring.stopping = false);
        });
        return Some(list.child(line().child(sure).child(spacer()).child(yes).child(no)));
    }
    let open = stands.files.iter().any(|file| file.left > 0);
    let finish = (!open).then(|| {
        let name = format!("Bring {} in", stands.from);
        does("finish", &name, Button::Primary, |win, pane, thread| {
            change(win, pane, |s| s.bring = Seen::default());
            tell(win, thread, BringAsk::Finish);
        })
    });
    let stop = does("stop", "Stop", Button::Ghost, |win, pane, _| {
        change(win, pane, |s| s.bring.stopping = true);
    });
    let mut files: Vec<&BringFile> = stands.files.iter().collect();
    files.sort_by_key(|file| file.left == 0);
    let listed = files.iter().take(LISTED).map(|file| {
        let id = DraftId {
            thread: thread.id.clone(),
            path: format!("{folder}/{}", file.path),
        };
        file_row(tokens, key, file, id)
    });
    let list = list
        .child(head.children(finish).child(stop))
        .children(listed.collect::<Vec<_>>());
    let all = files.len();
    let more = (all > LISTED).then(|| {
        let more = format!("[…] {LISTED} of {all} files. The others show as these are settled.");
        line().child(said(&more, tokens.faint))
    });
    let under = [0.0, 0.0, 1.0, 0.0];
    let list = list.children(more).pb(3.0);
    Some(list.border_sides(under, colour(white(tokens.lines))))
}

fn file_row(tokens: &Tokens, key: &str, file: &BringFile, id: DraftId) -> El {
    let (left, ink) = match file.left {
        0 => ("settled".to_owned(), tokens.ok),
        left => (format!("{left} to settle"), tokens.dim),
    };
    let name = text(file.path.as_str())
        .font(CODE_LINE)
        .color(colour(tokens.fg));
    row()
        .key(format!("{key}.bring-file.{}", file.path))
        .role("button")
        .label(format!("Settle {}", file.path))
        .w_full()
        .h(line_hit(tokens).max(18.0))
        .px(8.0)
        .gap(8.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .child(name.truncate().min_w(0.0).shrink())
        .child(text(left).font(META).color(colour(ink)))
        .on_press(move |win: &mut Win, tx: &mut Tx| {
            settle(win, tx, &id);
            tx.wake_after(std::time::Duration::ZERO);
        })
}
