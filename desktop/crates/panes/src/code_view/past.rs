//! A file's timeline in its text's place: what changed it, newest first, and what the picked
//! change did. Beside each other where the pane has room, else the list and then the change.

use rune::{Cursor, El, Icon, ScrollSpec, Tx, col, el, row, spacer, text};
use yd_core::address::uri::Address;
use yd_core::command::by_kind::{TIMELINE, WHICH_TURN};
use yd_core::command::table::{Command, Route, Target};
use yd_core::ids::{CommandId, Millis, PaneId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::drafts::DraftId;
use yd_core::reduce::past::{Against, HistoryKind, HistoryRow, PastAct, Timeline};
use yd_core::tokens::Tokens;
use yd_ui::a11y;
use yd_ui::chrome::tabs::X;
use yd_ui::grid_view::view::open_file;
use yd_ui::kit::button::{Button, WORDS, button, finger};
use yd_ui::kit::icons::glyph;
use yd_ui::kit::segmented::segmented;
use yd_ui::line_icon;
use yd_ui::menu::context::{pressed, pressed_in};
use yd_ui::pane::PaneCx;
use yd_ui::shown;
use yd_ui::theme::look::{CODE, LABEL, META, NONE, colour, white};
use yd_ui::theme::scale::{FILE_HEAD, HIT, LINE_PICKED, touch};
use yd_ui::win::{Hub, Win, dispatch};

use super::edit::{self, Editor, draft_of, id_of, with};
use crate::changes::pane::patch_rows;
use crate::chat_doc::view::ago;

pub(super) mod scenes;

pub static CLOCK: Icon = line_icon!(
    "clock",
    r#"<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>"#
);
static BACK: Icon = line_icon!("back", r#"<path d="m15 6-6 6 6 6"/>"#);

/// The list and the change fit side by side from this width.
const TWO_FROM: f32 = 620.0;
const LIST: f32 = 268.0;
/// How a person gets past the page the list stops at.
const MORE: &str = "Show more lists the next";
const SIDES: [&str; 2] = ["What it changed", "Against the file now"];

/// Who wrote the line the caret is on: what a right-click says of any other line.
pub const WHO: CommandId = CommandId("code.who-wrote");
pub const WHO_COMMAND: Command = Command {
    id: WHO,
    title: "Which Turn Wrote This Line",
    key: Some("ctrl+cmd+w"),
    menu: Some("Edit"),
    kinds: &[],
    route: Route::Model,
};

/// The timeline over the file `pane` shows, when one is open.
pub(super) fn open_in(hub: &Hub, pane: PaneId) -> Option<&Timeline> {
    hub.model.wire.pasts.get(&id_of(hub, pane)?)
}

pub(super) fn shows(pane: &PaneCx<'_>) -> bool {
    open_in(pane.hub, pane.pane).is_some()
}

fn act(win: &mut Win, pane: PaneId, act: PastAct) {
    let id = win.hub.try_borrow().ok().and_then(|hub| id_of(&hub, pane));
    if let Some(id) = id {
        dispatch(win, Msg::Past(id, act));
    }
}

/// Puts the text back in place of `pane`'s timeline: the person went to a line of it.
pub(crate) fn leave(win: &mut Win, pane: PaneId) {
    let open = win
        .hub
        .try_borrow()
        .is_ok_and(|hub| open_in(&hub, pane).is_some());
    if open {
        act(win, pane, PastAct::Close);
    }
}

/// The file at `path` as the thread shown in `window` edits it.
fn named(hub: &Hub, window: WindowId, path: &str) -> Option<DraftId> {
    let thread = shown::thread(hub, window)?;
    let path = match path.starts_with('/') {
        true => path.to_owned(),
        false => format!("{}/{path}", shown::panes_in(hub, thread)),
    };
    path.starts_with('/').then(|| DraftId {
        thread: thread.id.clone(),
        path,
    })
}

/// The code pane of `window` that shows the file of a line asked about.
fn pane_of(hub: &Hub, window: WindowId, path: &str) -> Option<PaneId> {
    let id = named(hub, window, path)?;
    let mut panes = edit::panes_in(hub, window).into_iter();
    panes.find(|pane| id_of(hub, *pane).as_ref() == Some(&id))
}

/// Whether `lines` stand in a file open here, so that their own writer is told and not the file's.
/// A row of a patch may name the number of a line that is gone.
pub(crate) fn tells(hub: &Hub, window: WindowId, lines: &Address) -> bool {
    let here = pressed(hub, window).is_none() || pressed_in(hub, window, PaneKind::Code);
    here && pane_of(hub, window, lines.id()).is_some()
}

/// Why no timeline opens for a file of `window`.
pub(crate) fn why(hub: &Hub, window: WindowId, file: &Address) -> Option<&'static str> {
    let named = named(hub, window, file.id());
    named.is_none().then_some("No chat here knows its folder")
}

/// A file's timeline from its menu, and who wrote a line from the line's.
pub fn carry(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target) -> bool {
    if command == WHO {
        let line = edit::caret_line(win);
        return line
            .map(|(pane, line)| act(win, pane, PastAct::Who(line)))
            .is_some();
    }
    if command != TIMELINE && command != WHICH_TURN {
        return false;
    }
    let Target::Thing(thing) = target else {
        return false;
    };
    let id = win.hub.try_borrow().ok();
    let id = id.and_then(|hub| named(&hub, win.window, thing.id()));
    let Some(id) = id else {
        return false;
    };
    if command == TIMELINE {
        let Ok(file) = Address::new(Kind::File, thing.id()) else {
            return false;
        };
        open_file(win, tx, file);
        dispatch(win, Msg::Past(id, PastAct::Open));
        return true;
    }
    let shown = win.hub.try_borrow();
    if !shown.is_ok_and(|hub| tells(&hub, win.window, thing)) {
        return false;
    }
    let part = thing.part_text().unwrap_or_default();
    let first = part
        .split('-')
        .next()
        .and_then(|line| line.strip_prefix('L'));
    let line: Option<usize> = first.and_then(|line| line.parse().ok());
    if let Some(line) = line {
        dispatch(win, Msg::Past(id, PastAct::Who(line.saturating_sub(1))));
    }
    line.is_some()
}

/// The press that opens the timeline from the file, and closes it again.
pub(super) fn opens(pane: &PaneCx<'_>, key: &str) -> Option<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    id_of(pane.hub, id)?;
    let on = shows(pane);
    let ink = if on { tokens.accent } else { tokens.dim };
    let shown = row()
        .key(format!("{key}.timeline"))
        .role("button")
        .label("Timeline")
        .help("Timeline")
        .h(18.0)
        .px(4.0)
        .center()
        .cursor(Cursor::Pointer)
        .preserve_focus_on_press(true)
        .child(glyph(&CLOCK, 12.0, ink))
        .on_press(move |win: &mut Win| {
            with(win, id, |editor| editor.look = false);
            act(win, id, if on { PastAct::Close } else { PastAct::Open });
        });
    Some(finger(shown, tokens))
}

/// Who wrote the line asked about, over the file until it is typed into or dismissed.
pub(super) fn wrote(pane: &PaneCx<'_>, key: &str) -> Option<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let wrote = pane.model().wire.pasts.wrote(&id_of(pane.hub, id)?)?;
    let line = text(format!("Line {}", wrote.line))
        .font(LABEL)
        .color(colour(tokens.faint));
    let said = text(wrote.said.clone().unwrap_or_else(|| "Looking…".to_owned()))
        .key(format!("{key}.wrote.said"))
        .font(LABEL)
        .color(colour(tokens.fg))
        .wrap()
        .min_w(0.0)
        .shrink();
    let see = wrote.row.is_some().then(|| {
        button(tokens, Button::Plain, "See the change", None)
            .key(format!("{key}.wrote.see"))
            .on_press(move |win: &mut Win| {
                with(win, id, |editor| editor.look = true);
                act(win, id, PastAct::Open);
            })
    });
    let shut = row()
        .key(format!("{key}.wrote.close"))
        .role("button")
        .label("Dismiss")
        .h(18.0)
        .px(4.0)
        .center()
        .cursor(Cursor::Pointer)
        .child(glyph(&X, 10.0, tokens.dim))
        .on_press(move |win: &mut Win| act(win, id, PastAct::Forget));
    let bar = super::bars::bar(tokens, format!("{key}.wrote"));
    Some(
        bar.child(line)
            .child(said)
            .child(spacer())
            .children(see)
            .child(finger(shut, tokens)),
    )
}

/// The first letter a capital: a press says in sentence case what a terminal's key row does not.
fn sentence(words: &str) -> String {
    let mut rest = words.chars();
    let first = rest.next().into_iter().flat_map(char::to_uppercase);
    first.chain(rest).collect()
}

/// The timeline in the text's place. `wide` is the pane's width, once it is laid out.
pub(super) fn body(pane: &PaneCx<'_>, key: &str, wide: Option<f32>) -> Option<El> {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let open = open_in(pane.hub, id)?;
    let key = format!("{key}.past");
    let frame = col().key(key.clone()).w_full().grow(1.0).min_h(0.0);
    if let Some(instead) = open.past.instead() {
        let said = text(instead.to_owned()).font(WORDS);
        let said = said.color(colour(tokens.dim)).wrap();
        let back = button(tokens, Button::Plain, "Back to the text", None)
            .key(format!("{key}.back"))
            .on_press(move |win: &mut Win| act(win, id, PastAct::Close));
        let said = col()
            .w_full()
            .px(tokens.gutter)
            .py(12.0)
            .gap(8.0)
            .child(said);
        let notes = notes(tokens, &open.past.notes(MORE));
        return Some(frame.child(said.children(notes).child(row().child(back))));
    }
    let two = wide.is_some_and(|wide| wide >= TWO_FROM);
    let look = pane.state::<Editor>().is_some_and(|editor| editor.look);
    let list = || list(tokens, &key, id, open, pane.model().now);
    let change = || change(pane, &key, open, two);
    Some(if two {
        let line = el().w(1.0).h_full().fill(colour(white(tokens.inner_lines)));
        let both = row().w_full().grow(1.0).min_h(0.0);
        frame.child(
            both.child(list().w(LIST))
                .child(line)
                .child(change().grow(1.0).flex_basis(0.0).min_w(0.0)),
        )
    } else if look {
        frame.child(change().w_full().grow(1.0).min_h(0.0))
    } else {
        frame.child(list().w_full().grow(1.0).min_h(0.0))
    })
}

fn notes(tokens: &Tokens, notes: &[String]) -> Vec<El> {
    let note = |words: &String| {
        text(words.as_str())
            .font(META)
            .color(colour(tokens.faint))
            .wrap()
    };
    notes.iter().map(note).collect()
}

fn counts(tokens: &Tokens, change: &HistoryRow) -> Vec<El> {
    let (Some(added), Some(removed)) = (change.added, change.removed) else {
        return Vec::new();
    };
    let count = |words: String, ink| text(words).font(META.family(CODE)).color(colour(ink));
    vec![
        count(format!("+{added}"), tokens.ok),
        count(format!("−{removed}"), tokens.bad),
    ]
}

/// The changes, the picked one marked. A page is at most 50 rows, so they are all built.
fn list(tokens: &Tokens, key: &str, pane: PaneId, open: &Timeline, now: Millis) -> El {
    let picked = open.past.picked();
    let rows = open.past.rows().iter().enumerate().map(|(at, change)| {
        let on = at == picked;
        let ink = match change.kind {
            HistoryKind::Save | HistoryKind::Undo => tokens.ok,
            HistoryKind::Commit => tokens.warn,
            HistoryKind::Step | HistoryKind::Turn | HistoryKind::Other(_) => tokens.accent,
        };
        let dot = el().size(6.0, 6.0).radius(3.0).fill(colour(ink));
        let title = text(change.title.as_str())
            .font(WORDS)
            .color(colour(tokens.fg))
            .truncate()
            .min_w(0.0)
            .shrink();
        let under = format!("{} · {}", ago(Millis(change.at), now), change.under());
        let under = text(under)
            .font(META)
            .color(colour(tokens.faint))
            .truncate()
            .min_w(0.0);
        let head = row().w_full().gap(6.0).center_y().child(dot).child(title);
        let head = head.child(spacer()).children(counts(tokens, change));
        a11y::item(col(), tokens, on)
            .key(format!("{key}.row.{}", change.id))
            .label(change.title.as_str())
            .w_full()
            .min_h(HIT.of(tokens))
            .px(tokens.gutter)
            .py(5.0)
            .gap(1.0)
            .fill(colour(if on { tokens.selected } else { NONE }))
            .border_sides(
                [0.0, 0.0, 0.0, if on { 2.0 } else { 0.0 }],
                colour(LINE_PICKED.of(tokens)),
            )
            .cursor(Cursor::Pointer)
            .child(head)
            .child(row().w_full().pl(12.0).child(under))
            .on_press(move |win: &mut Win| {
                with(win, pane, |editor| editor.look = true);
                act(win, pane, PastAct::Pick(at));
            })
    });
    let rows = rows.collect::<Vec<_>>();
    let more = open.past.goes_on().then(|| {
        button(tokens, Button::Plain, "Show more", None)
            .key(format!("{key}.more"))
            .on_press(move |win: &mut Win| act(win, pane, PastAct::More))
    });
    let foot = col().w_full().px(tokens.gutter).py(8.0).gap(6.0);
    let foot = foot
        .children(notes(tokens, &open.past.notes(MORE)))
        .children(more.map(|more| row().child(more)));
    a11y::list(col(), "What changed this file")
        .key(format!("{key}.rows"))
        .h_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows)
        .child(foot)
}

/// What the picked change did, and the presses that put its text back into the file's editor.
fn change(pane: &PaneCx<'_>, key: &str, open: &Timeline, two: bool) -> El {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let past = &open.past;
    let Some(picked) = past.row() else {
        return col();
    };
    let back = (!two).then(|| {
        let shown = row()
            .key(format!("{key}.list"))
            .role("button")
            .label("Every change")
            .h(18.0)
            .pr(4.0)
            .center()
            .cursor(Cursor::Pointer)
            .child(glyph(&BACK, 12.0, tokens.dim))
            .on_press(move |win: &mut Win| _ = with(win, id, |editor| editor.look = false));
        finger(shown, tokens)
    });
    let title = text(picked.title.as_str())
        .key(format!("{key}.title"))
        .font(WORDS)
        .color(colour(tokens.fg))
        .wrap()
        .min_w(0.0)
        .shrink();
    let under = format!(
        "{} · {}",
        ago(Millis(picked.at), pane.model().now),
        picked.under()
    );
    let under = text(under).font(META).color(colour(tokens.faint)).wrap();
    let head = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .children(back)
        .child(title);
    let head = head.child(spacer()).children(counts(tokens, picked));
    let at = usize::from(past.against() == Against::Now);
    let which = segmented(
        tokens,
        &format!("{key}.which"),
        &SIDES,
        at,
        move |win: &mut Win, at| {
            let with = [Against::Before, Against::Now][usize::from(at > 0)];
            act(win, id, PastAct::Compare(with));
        },
    );
    let writable = draft_of(pane.hub, id).is_some();
    let press = |name: &str, kind, words: &str, ask: PastAct| {
        button(tokens, kind, words, None)
            .key(format!("{key}.{name}"))
            .on_press(move |win: &mut Win, tx: &mut Tx| {
                // The text as it is goes first, so undo takes the version back out.
                edit::start(win, id, None, true, tx);
                act(win, id, ask.clone());
                tx.wake_after(std::time::Duration::ZERO);
            })
    };
    let words = sentence(picked.back());
    let restore = writable.then(|| press("restore", Button::Primary, &words, PastAct::Restore));
    let before = (writable && past.has_before()).then(|| {
        let words = "Restore the one before";
        press("before", Button::Plain, words, PastAct::Before)
    });
    let presses = row().gap(8.0).center_y().flex_wrap();
    let presses = presses.children(before).children(restore);
    let (said, patch) = match past.patch() {
        None => (vec!["Reading…".to_owned()], None),
        Some(Err(why)) => (vec![why.to_owned()], None),
        Some(Ok(told)) => {
            let mut said = told.notes.clone();
            let same = told.patch.as_deref().is_some_and(str::is_empty);
            said.extend(same.then(|| "The two are the same".to_owned()));
            (
                said,
                told.patch.as_deref().filter(|patch| !patch.is_empty()),
            )
        }
    };
    let said: Vec<String> = picked.note.iter().cloned().chain(said).collect();
    let refused = open.said.as_ref().map(|why| {
        text(why.as_str())
            .key(format!("{key}.refused"))
            .font(LABEL)
            .color(colour(tokens.warn))
            .wrap()
    });
    // Under a thumb on a phone, beside the choice it answers elsewhere.
    let thumb = touch(tokens) && !two;
    let line = colour(white(tokens.inner_lines));
    let head = col()
        .w_full()
        .px(tokens.gutter)
        .py(6.0)
        .gap(4.0)
        .fill(colour(FILE_HEAD.of(tokens)))
        .border_sides([0.0, 0.0, 1.0, 0.0], line)
        .child(head)
        .child(under)
        .children(notes(tokens, &said))
        .children(refused);
    let choice = row().w_full().gap(8.0).center_y().flex_wrap().child(which);
    let (head, foot) = if thumb {
        let foot = row().w_full().px(tokens.gutter).py(8.0).justify_end();
        let foot = foot.border_sides([1.0, 0.0, 0.0, 0.0], line).child(presses);
        (head.child(choice), Some(foot))
    } else {
        (head.child(choice.child(spacer()).child(presses)), None)
    };
    col()
        .h_full()
        .child(head)
        .child(match patch {
            Some(patch) => patch_rows(tokens, &format!("{key}.patch"), id, patch),
            None => el().grow(1.0),
        })
        .children(foot)
}
