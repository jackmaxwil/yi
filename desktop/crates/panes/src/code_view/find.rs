//! Find and replace in the open file.

use std::ops::Range;
use std::rc::Rc;

use rune::{Curve, Easing, TextEdit, Tx};
use yd_core::command::table::Run;
use yd_core::ids::PaneId;
use yd_core::pane::PaneKind;
use yd_ui::code::edit::reveal;
use yd_ui::grid_view::picker;
use yd_ui::menu::command_box;
use yd_ui::pane::PaneCx;
use yd_ui::theme::scale::touch;
use yd_ui::win::{Field, Win, field};

use super::bars::key_of;
use super::edit::{Editor, draft_of, id_of, put, start, stop, text_of, typed, with};
use super::help::Shows;

/// Matches counted and drawn; the bar says so when there are more.
pub(super) const MOST: usize = 2_000;

pub(super) const fn query_of(pane: PaneId) -> Field {
    field(pane, "find")
}

pub(super) const fn swap_of(pane: PaneId) -> Field {
    field(pane, "replace")
}

/// The open find bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Find {
    pub case: bool,
    pub word: bool,
    /// Which match shows.
    pub at: usize,
    /// The row that replaces is open.
    pub swap: bool,
}

/// What the matches were found in and for: the text's revision, the query and its switches.
type Asked = (u64, String, bool, bool);

/// The last search: the view asks each time it runs, and one text is searched once.
#[derive(Debug, Default)]
pub struct Found {
    asked: Asked,
    bytes: Rc<Vec<Range<usize>>>,
}

impl Found {
    /// How many there are, for the bar.
    pub fn count(&self) -> usize {
        self.bytes.len()
    }
}

fn word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// Where `query` starts at the head of `rest`, letters of either case alike: its length there.
fn folded(rest: &str, query: &str) -> Option<usize> {
    let mut wanted = query.chars().flat_map(char::to_lowercase).peekable();
    for (at, c) in rest.char_indices() {
        if wanted.peek().is_none() {
            return Some(at);
        }
        for lower in c.to_lowercase() {
            if wanted.next() != Some(lower) {
                return None;
            }
        }
    }
    wanted.peek().is_none().then_some(rest.len())
}

/// The bytes of `text` where `query` is, none over another, at most one past [`MOST`].
pub(super) fn search(text: &str, query: &str, case: bool, whole: bool) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = Vec::new();
    if query.is_empty() {
        return found;
    }
    let (low, wanted);
    let (text_in, query_in) = match case || !query.is_ascii() {
        true => (text, query),
        // Invariant: ASCII case folding moves no byte, so a place in one text is one in the other.
        false => {
            (low, wanted) = (text.to_ascii_lowercase(), query.to_ascii_lowercase());
            (low.as_str(), wanted.as_str())
        }
    };
    let mut take = |bytes: Range<usize>| {
        let before = text
            .get(..bytes.start)
            .and_then(|head| head.chars().next_back());
        let after = text.get(bytes.end..).and_then(|tail| tail.chars().next());
        if !(whole && (word(before) || word(after))) {
            found.push(bytes);
        }
        found.len() <= MOST
    };
    if case || query.is_ascii() {
        for (at, hit) in text_in.match_indices(query_in) {
            if !take(at..at.saturating_add(hit.len())) {
                break;
            }
        }
    } else {
        let mut past = 0;
        for (at, _) in text.char_indices() {
            let hit = text.get(at..).filter(|_| at >= past);
            let Some(len) = hit.and_then(|rest| folded(rest, query)) else {
                continue;
            };
            past = at.saturating_add(len);
            if !take(at..past) {
                break;
            }
        }
    }
    found
}

/// The matches of the find bar in the editor's text; none while it is closed.
pub(super) fn found(pane: &PaneCx<'_>, editor: &Editor, edit: &TextEdit) -> Rc<Vec<Range<usize>>> {
    let query = pane.edits.and_then(|edits| edits.get(&query_of(pane.pane)));
    let (Some(find), Some(query)) = (editor.find, query) else {
        return Rc::default();
    };
    let asked = (
        edit.content_revision(),
        query.text.clone(),
        find.case,
        find.word,
    );
    let Ok(mut kept) = editor.found.try_borrow_mut() else {
        return Rc::default();
    };
    if kept.asked != asked || Rc::strong_count(&kept.bytes) == 0 {
        kept.bytes = Rc::new(search(&edit.text, &query.text, find.case, find.word));
        kept.asked = asked;
    }
    kept.bytes.clone()
}

/// The matches as they are now, for a handler.
fn now(win: &Win, pane: PaneId) -> Vec<Range<usize>> {
    let find = with(win, pane, |editor| editor.find).flatten();
    let text = win.edits.get(&text_of(pane));
    let query = win.edits.get(&query_of(pane));
    match (find, text, query) {
        (Some(find), Some(text), Some(query)) => {
            search(&text.text, &query.text, find.case, find.word)
        }
        _ => Vec::new(),
    }
}

/// The text goes to its new place in one frame as the bar comes or goes. Incident: it slid there
/// for a third of a second, and a tap meant for one line went to the one under the finger then.
const AT_ONCE: Curve = Curve::tween(0.0, Easing::Linear);

/// Opens the bar on the file `pane` shows, looking for what is selected in it.
pub(super) fn open(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    if !start(win, pane, None, true, tx) {
        return;
    }
    let picked = win
        .edits
        .get(&text_of(pane))
        .map(|edit| edit.selected().to_owned());
    let picked = picked.filter(|words| !words.is_empty() && !words.contains('\n'));
    let query = win.edits.entry(query_of(pane)).or_default();
    if let Some(picked) = picked {
        *query = TextEdit::new(picked);
    }
    query.set_selection(0, query.text.len());
    with(win, pane, |editor| {
        editor.find.get_or_insert_default();
        editor.asked = false;
    });
    tx.focus_when_shown(format!("{}.find.query", key_of(pane)), false);
    tx.motion_curve(AT_ONCE);
    near(win, pane, tx);
}

/// Closes the bar, the caret on the match it showed; false when none was open.
pub(super) fn close(win: &mut Win, pane: PaneId, tx: &mut Tx) -> bool {
    if with(win, pane, |editor| editor.find.take())
        .flatten()
        .is_none()
    {
        return false;
    }
    tx.motion_curve(AT_ONCE);
    // A field no longer drawn never hears that the keyboard left it.
    for field in [query_of(pane), swap_of(pane)] {
        if let Some(edit) = win.edits.get_mut(&field) {
            edit.focused = false;
        }
    }
    // A phone goes back to reading: its keyboard comes up for a tap on the text alone.
    let typed = win.hub.try_borrow().ok().is_some_and(|hub| {
        let writable = draft_of(&hub, pane).is_some_and(|draft| draft.writable());
        writable && !touch(&hub.model.tokens)
    });
    if typed {
        yd_ui::code::edit::focus(tx, &key_of(pane));
    } else {
        stop(win, pane, tx);
    }
    true
}

/// Looks for the same words by the same switches in every file: Search, whose back is this file.
pub(super) fn everywhere(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    let find = with(win, pane, |editor| editor.find).flatten();
    let words = win.edits.get(&query_of(pane)).map(|edit| edit.text.clone());
    let (Some(find), Some(search)) = (find, picker::show(PaneKind::Search)) else {
        return;
    };
    command_box::run(win, tx, Run::new(search));
    crate::search::pane::seek(win, &words.unwrap_or_default(), find.case, find.word);
}

/// Keeps the match shown in view when the text's room changes: a keyboard comes up over it.
pub(super) fn follow(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    let less = with(win, pane, |editor| {
        let tall = editor.tall.get();
        let was = std::mem::replace(&mut editor.shown_in, tall);
        editor.find.is_some() && tall < was
    });
    if less == Some(true) {
        reveal(tx, &key_of(pane));
    }
}

/// Drops what was typed over the file shown before: a new name is for one place in it, and words
/// to find are never the next chat's. True when a field that was open went.
pub(super) fn leave(win: &mut Win, pane: PaneId) -> bool {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return false;
    };
    let now = id_of(&hub, pane);
    let Some((editor, now)) = hub.panes.get_mut::<Editor>(Some(pane)).zip(now) else {
        return false;
    };
    let was = editor.of.replace(now.clone()).filter(|was| *was != now);
    let Some(was) = was else {
        return false;
    };
    let chat = was.thread != now.thread;
    let found = chat && editor.find.take().is_some();
    let shows = hub.panes.get_mut::<Shows>(Some(pane));
    let named = shows.is_some_and(|shows| shows.fill.take().is_some());
    drop(hub);
    if chat {
        win.edits.remove(&query_of(pane));
        win.edits.remove(&swap_of(pane));
    }
    found || named
}

/// Shows match `at`: selected in the text and in the middle of the view.
fn show(win: &mut Win, pane: PaneId, at: usize, bytes: Option<Range<usize>>, tx: &mut Tx) {
    with(win, pane, |editor| {
        if let Some(find) = &mut editor.find {
            find.at = at;
        }
    });
    let Some(bytes) = bytes else { return };
    if let Some(edit) = win.edits.get_mut(&text_of(pane)) {
        edit.set_selection(bytes.start, bytes.end);
    }
    reveal(tx, &key_of(pane));
}

/// Shows the first match at or after the selection: what a changed query shows.
pub(super) fn near(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    let all = now(win, pane);
    let from = win
        .edits
        .get(&text_of(pane))
        .map_or(0, |edit| edit.range().0);
    let at = all
        .iter()
        .position(|bytes| bytes.start >= from)
        .unwrap_or(0);
    show(win, pane, at, all.get(at).cloned(), tx);
}

/// The next match or the one before, round the ends.
pub(super) fn turn(win: &mut Win, pane: PaneId, back: bool, tx: &mut Tx) {
    let all = now(win, pane);
    let at = with(win, pane, |editor| editor.find.map_or(0, |find| find.at)).unwrap_or(0);
    let last = all.len().saturating_sub(1);
    // The text may have fewer matches by now than when this one was shown.
    let at = at.min(last);
    let at = match back {
        true => at.checked_sub(1).unwrap_or(last),
        false if at >= last => 0,
        false => at.saturating_add(1),
    };
    show(win, pane, at, all.get(at).cloned(), tx);
}

/// Replaces the match shown, or every one of them as one step of the undo history.
pub(super) fn swap(win: &mut Win, pane: PaneId, every: bool, tx: &mut Tx) {
    let words = win.edits.get(&swap_of(pane)).map(|edit| edit.text.clone());
    let words = words.unwrap_or_default();
    let query = win.edits.get(&query_of(pane)).map(|edit| edit.text.clone());
    let find = with(win, pane, |editor| editor.find).flatten();
    let (Some(find), Some(query)) = (find, query) else {
        return;
    };
    let Some(edit) = win.edits.get_mut(&text_of(pane)) else {
        return;
    };
    if every {
        // Not `MOST`: a cap on what is drawn is none on what is replaced.
        let mut out = String::with_capacity(edit.text.len());
        let mut past = 0;
        let mut rest = search(&edit.text, &query, find.case, find.word);
        while let Some(end) = rest.last().map(|last| last.end) {
            for bytes in &rest {
                out.push_str(edit.text.get(past..bytes.start).unwrap_or_default());
                out.push_str(&words);
                past = bytes.end;
            }
            let tail = edit.text.get(end..).unwrap_or_default();
            rest = search(tail, &query, find.case, find.word);
            for bytes in &mut rest {
                *bytes = bytes.start.saturating_add(end)..bytes.end.saturating_add(end);
            }
        }
        out.push_str(edit.text.get(past..).unwrap_or_default());
        put(edit, &out);
    } else {
        let all = search(&edit.text, &query, find.case, find.word);
        let Some(bytes) = all.get(find.at).or(all.last()) else {
            return;
        };
        edit.undo_group(|edit| {
            edit.set_selection(bytes.start, bytes.end);
            edit.insert(&words);
        });
    }
    typed(win, pane, tx);
    near(win, pane, tx);
}
