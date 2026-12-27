//! Typing into the open file: the pane's own part of a draft, whose text the wire keeps. What
//! shows over the text (the bars, the find field) is in [`super::bars`].

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use rune::{El, Key, KeyEvent, ScrollPos, TextEdit, Tx};
use yd_core::command::run::{PREVIEW, opened_last, previewed, shown_path};
use yd_core::command::table::{Command, Route, Target};
use yd_core::feed::{FILES, FeedEvent, OPEN_FILES};
use yd_core::ids::{CommandId, Millis, PaneId, RowId, WindowId};
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::benches::Mark;
use yd_core::reduce::debug::{UNDER_CLASHES, UNDER_TIMELINE};
use yd_core::reduce::drafts::clashes::Screen;
use yd_core::reduce::drafts::{
    Draft, DraftAct, DraftId, DraftMsg, Splice, changed_lines, row_after,
};
use yd_core::row::{Row, Rows};
use yd_ui::code::doc::{Doc, Lang, LineNo};
use yd_ui::code::edit::{self, Hears, Over, editor};
use yd_ui::code::marks::GutterMark;
use yd_ui::grid_view::view::focused;
use yd_ui::kit::signs::Sign;
use yd_ui::pane::{PaneCx, SCENE_PANE};
use yd_ui::shown;
use yd_ui::theme::scale::{code_line, touch};
use yd_ui::win::{Field, Hub, Win, ask, dispatch, field};

use super::bars::key_of;
use super::find::{self, Find, Found};
use super::past;
use super::settle::{self, Settling};
use crate::debugger::{fields, source};
use crate::testing::signs::{self, Signs, Text};

pub(crate) mod scenes;
mod steps;
#[cfg(test)]
mod tests;

pub const SAVE: CommandId = CommandId("code.save");
pub const FIND: CommandId = CommandId("code.find");

const fn command(
    id: CommandId,
    title: &'static str,
    key: &'static str,
    menu: &'static str,
) -> Command {
    Command {
        id,
        title,
        key: Some(key),
        menu: Some(menu),
        kinds: &[],
        route: Route::Model,
    }
}

pub const SAVE_COMMAND: Command = command(SAVE, "Save", "cmd+s", "File");
pub const FIND_COMMAND: Command = command(FIND, "Find in File…", "cmd+f", "Edit");

/// Undo histories kept for files typed into and left.
const LEFT: usize = 8;
/// The least width of a file that keeps a column for breakpoints when it has none.
const ROOMY: f32 = 320.0;
/// Seconds the pane says that undo skips an edit.
const SKIPS: u8 = 8;

pub(super) const fn text_of(pane: PaneId) -> Field {
    field(pane, "code")
}

/// The file the editor holds, and the last change of its draft the editor made or took in.
#[derive(Debug, Clone, PartialEq)]
struct On {
    /// The window whose editor it is: a pane that moves to another leaves its editor behind.
    window: WindowId,
    path: String,
    draft: Option<DraftId>,
    stamp: u64,
}

/// A draft's lines that are not on disk, and the text they were worked out for.
type Changed = ((u64, Option<String>), Rc<Vec<Range<usize>>>);

/// What a pane types into, and what stands over it.
#[derive(Default)]
pub struct Editor {
    on: Option<On>,
    pub(super) find: Option<Find>,
    pub(super) found: RefCell<Found>,
    /// What this pane shows of the file's clashes.
    pub(super) settle: Settling,
    /// The picked change shows where a narrow pane's timeline has room for one of the two.
    pub(super) look: bool,
    /// A press asked to type into a file that cannot be: its reason shows.
    pub(super) asked: bool,
    /// F9 was pressed over a text that is covered: why it set nothing shows.
    pub(super) unmarked: bool,
    /// The file a test's sign was pressed in last: why that ran nothing shows over it.
    pub(crate) pressed: Option<String>,
    /// How far down its viewport is scrolled.
    top: Rc<Cell<f32>>,
    /// How many seconds more the pane says that undo skips some of the person's edits.
    pub(super) skips: u8,
    /// The time as the last poll that changed what the pane says had it.
    pub(super) now: Millis,
    changed: RefCell<Option<Changed>>,
    pub(super) signs: Signs,
}

/// Files typed into and left, so coming back finds the undo history.
#[derive(Default)]
struct Left(Vec<(DraftId, TextEdit)>);

/// Changes `pane`'s editor in place.
pub(crate) fn with<R>(win: &Win, pane: PaneId, change: impl FnOnce(&mut Editor) -> R) -> Option<R> {
    let mut hub = win.hub.try_borrow_mut().ok()?;
    hub.panes.get_mut::<Editor>(Some(pane)).map(change)
}

/// The draft of the file `pane` shows: its whole path, through the thread the pane belongs to.
pub fn id_of(hub: &Hub, pane: PaneId) -> Option<DraftId> {
    let thread = shown::of_pane(hub, pane)?;
    let path = shown_path(&hub.model, pane)?;
    let path = match path.starts_with('/') {
        true => path.to_owned(),
        false => format!("{}/{path}", shown::panes_in(hub, thread)),
    };
    path.starts_with('/').then(|| DraftId {
        thread: thread.id.clone(),
        path,
    })
}

pub fn draft_of(hub: &Hub, pane: PaneId) -> Option<&Draft> {
    hub.model.wire.drafts.get(&id_of(hub, pane)?)
}

/// The files source's row for the file at `path`.
fn read<'a>(hub: &'a Hub, path: &str) -> Option<&'a Row> {
    let id = RowId::new(format!("file:{path}"));
    hub.model.tables.get(FILES)?.find(&id)
}

/// How the file `pane` shows is asked about: the preview tab's is only looked at.
fn look(hub: &Hub, pane: PaneId) -> DraftAct {
    let open = hub.model.tables.get(OPEN_FILES).and_then(opened_last);
    match hub.model.grid.thing(pane).is_none() && open.is_some_and(previewed) {
        true => DraftAct::Peek,
        false => DraftAct::Open,
    }
}

/// Asks how the shown file stands, once: another app may hold words of the person's for it. A
/// preview that is kept is asked about again.
pub(super) fn opened(hub: &Hub, pane: PaneId, key: &str) -> Option<El> {
    let (id, act) = (id_of(hub, pane)?, look(hub, pane));
    let named = format!("{key}.draft.{}.{}.{act:?}.ask", id.thread.as_str(), id.path);
    Some(ask(named, Msg::Draft(DraftMsg::Act(id, act))))
}

/// Tells the wire what a person did to the file `pane` shows.
pub(super) fn act(win: &mut Win, pane: PaneId, act: DraftAct, tx: &mut Tx) {
    let id = win.hub.try_borrow().ok().and_then(|hub| id_of(&hub, pane));
    if let Some(id) = id {
        dispatch(win, Msg::Draft(DraftMsg::Act(id, act)));
        // The poll reads the clock and sends it.
        tx.wake_after(Duration::ZERO);
    }
}

/// The byte `col` of 0-based `line` in `text`, at a character's start and no further than the
/// line's end.
fn byte_at(text: &str, line: LineNo, col: usize) -> usize {
    let starts =
        std::iter::once(0).chain(text.match_indices('\n').map(|(at, _)| at.saturating_add(1)));
    let start = starts
        .take(line.index().saturating_add(1))
        .last()
        .unwrap_or(0);
    let rest = text.get(start..).unwrap_or_default();
    let end = rest.find('\n').unwrap_or(rest.len()).min(col);
    let end = (0..=end).rev().find(|at| rest.is_char_boundary(*at));
    start.saturating_add(end.unwrap_or(0))
}

/// A file's text with the caret at its start.
fn fresh(text: &str) -> TextEdit {
    // The phone's keyboard else shows "send" where a line ends.
    let mut edit = TextEdit::new(text).with_return_inserts_newline(true);
    edit.set_caret(0);
    edit
}

/// Makes `edit` hold `text`, as one step of its undo history, the caret where it was in words.
pub(crate) fn put(edit: &mut TextEdit, text: &str) {
    if edit.text == text {
        return;
    }
    let one = Splice::between(&edit.text, text);
    let (anchor, focus) = (one.moved(edit.anchor), one.moved(edit.focus));
    edit.undo_group(|edit| {
        edit.set_selection(one.at, one.at.saturating_add(one.cut));
        edit.insert(&one.put);
    });
    edit.set_selection(anchor, focus);
}

/// Turns the pane's file into one that is typed into, its caret at `at`. A file that cannot be
/// typed into says why, unless `look`: a find reads it in place.
pub fn start(
    win: &mut Win,
    pane: PaneId,
    at: Option<(LineNo, usize)>,
    look: bool,
    tx: &mut Tx,
) -> bool {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return false;
    };
    let Some(path) = shown_path(&hub.model, pane).map(str::to_owned) else {
        return false;
    };
    let draft = draft_of(&hub, pane);
    let writable = draft.is_some_and(Draft::writable);
    let stamp = draft.map_or(0, |draft| draft.stamp);
    let own = draft.is_some_and(|draft| draft.own);
    let text = match draft.filter(|_| writable) {
        Some(draft) => Some(draft.text.clone()),
        None => read(&hub, &path).and_then(|row| Some(row.words("text")?.to_owned())),
    };
    let on = On {
        window: win.window,
        path,
        draft: id_of(&hub, pane).filter(|_| writable),
        stamp,
    };
    let Some(state) = hub.panes.get_mut::<Editor>(Some(pane)) else {
        return false;
    };
    state.asked = !writable;
    let Some(text) = text.filter(|_| writable || look) else {
        return false;
    };
    let was = state.on.replace(on.clone());
    let row = code_line(&hub.model.tokens).line_px();
    let top = hub
        .panes
        .get::<Editor>(Some(pane))
        .map_or(0.0, |editor| editor.top.get());
    drop(hub);
    let same = was
        .as_ref()
        .is_some_and(|was| (was.window, &was.path, &was.draft) == (on.window, &on.path, &on.draft));
    if !same {
        let edit = win.edits.remove(&text_of(pane));
        let left = win.local.get_mut::<Left>(Some(pane));
        let mut kept = None;
        if let Some(Left(left)) = left {
            if let Some((id, edit)) = was.and_then(|was| was.draft).zip(edit) {
                left.push((id, edit));
            }
            let at = left
                .iter()
                .position(|(id, _)| Some(id) == on.draft.as_ref());
            kept = at.map(|at| left.remove(at).1);
            if left.len() > LEFT {
                left.remove(0);
            }
        }
        let mut edit = kept.unwrap_or_else(|| fresh(&text));
        edit.focused = false;
        win.edits.insert(text_of(pane), edit);
        // With the caret in it a preview is no passing look: what Yi writes to it must be heard.
        if let Some(id) = on.draft {
            dispatch(win, Msg::Draft(DraftMsg::Act(id, DraftAct::Open)));
        }
    }
    if let Some(edit) = win.edits.get_mut(&text_of(pane)) {
        let mut lost = 0;
        if own {
            put(edit, &text);
        } else {
            // The letters being read stay where they are as lines come and go above them.
            let first = (top / row) as usize;
            let now = row_after(
                &Splice::all_between(&edit.text, &text),
                &edit.text,
                &text,
                first,
            );
            lost = steps::take_in(edit, &text);
            if same && now != first {
                let by = (now as f32 - first as f32) * row;
                tx.scroll_by_f64(format!("{}.code", key_of(pane)), None, Some(f64::from(by)));
            }
        }
        if let Some((line, col)) = at {
            let byte = byte_at(&edit.text, line, col);
            edit.set_caret(byte);
        }
        if lost > 0 {
            with(win, pane, |editor| editor.skips = SKIPS);
        }
    }
    true
}

/// Back to reading. A file with unsaved words stays an editor, without the keyboard.
pub(super) fn stop(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    tx.blur();
    let dirty = win.hub.try_borrow().ok();
    let dirty = dirty.is_some_and(|hub| draft_of(&hub, pane).is_some_and(Draft::dirty));
    if dirty {
        return;
    }
    let was = with(win, pane, |editor| editor.on.take()).flatten();
    let edit = win.edits.remove(&text_of(pane));
    if let Some((id, edit)) = was.and_then(|was| was.draft).zip(edit)
        && let Some(Left(left)) = win.local.get_mut::<Left>(Some(pane))
    {
        left.push((id, edit));
    }
}

/// The editor's text changed. Invariant: the editor may hold a file the pane no longer shows
/// until the next poll, and its text is never told as another file's.
pub(super) fn typed(win: &mut Win, pane: PaneId, tx: &mut Tx) {
    let own = win.hub.try_borrow().ok().and_then(|hub| {
        let on = hub.panes.get::<Editor>(Some(pane))?.on.as_ref()?;
        Some(on.window == win.window && on.draft.is_some() && on.draft == id_of(&hub, pane))
    });
    let text = win.edits.get(&text_of(pane)).map(|edit| edit.text.clone());
    if let Some(text) = text.filter(|_| own == Some(true)) {
        act(win, pane, DraftAct::Type(text), tx);
        keep_tab(win, pane);
        // Any other pane on the file is behind now, and the next poll brings it up.
        let hub = win.hub.try_borrow().ok();
        let stamp = hub.and_then(|hub| Some(draft_of(&hub, pane)?.stamp));
        with(win, pane, |editor| {
            if let (Some(on), Some(stamp)) = (&mut editor.on, stamp) {
                on.stamp = stamp;
            }
        });
    }
}

/// A file typed into is no passing look: the next file looked at must not take its tab.
fn keep_tab(win: &mut Win, pane: PaneId) {
    let looked = win.hub.try_borrow().ok().and_then(|hub| {
        let path = shown_path(&hub.model, pane)?;
        let table = hub.model.tables.get(OPEN_FILES)?;
        let mut rows = (0..table.len()).filter_map(|at| table.get(at));
        let looked = rows.find(|row| previewed(row) && row.words("path") == Some(path));
        looked.cloned()
    });
    if let Some(row) = looked {
        let kept = FeedEvent::Upsert(row.text(PREVIEW, ""));
        dispatch(win, Msg::Feed(OPEN_FILES, kept));
    }
}

pub(super) fn undo(win: &mut Win, pane: PaneId, again: bool, tx: &mut Tx) {
    if let Some(edit) = win.edits.get_mut(&text_of(pane)) {
        if again {
            edit.redo()
        } else {
            edit.undo()
        }
        typed(win, pane, tx);
    }
}

/// Puts `words` where the caret is, as a key of the row over a phone's keyboard does.
pub(super) fn insert(win: &mut Win, pane: PaneId, words: &str, tx: &mut Tx) {
    if let Some(edit) = win.edits.get_mut(&text_of(pane)) {
        // A word still being composed is typed first: an insert over it would drop it.
        edit.finish_composition();
        let unit = edit::unit(&edit.text);
        edit.insert(if words == "\t" { &unit } else { words });
        typed(win, pane, tx);
    }
}

/// The keys the editor gives up before it takes the rest: Esc leaves the find bar, then the file.
fn keys(win: &mut Win, pane: PaneId, event: &KeyEvent, tx: &mut Tx) -> bool {
    // A key goes over the words the draft has now, never over ones another window or app changed.
    if behind(win, pane) {
        start(win, pane, None, true, tx);
    }
    if event.key != Key::Escape {
        return false;
    }
    if !find::close(win, pane, tx) && !settle::wrote(win, pane, tx) {
        stop(win, pane, tx);
    }
    true
}

/// The code panes of this window, the one the person is in first.
pub fn panes(win: &Win) -> Vec<PaneId> {
    let hub = win.hub.try_borrow().ok();
    hub.map_or_else(Vec::new, |hub| panes_in(&hub, win.window))
}

pub(crate) fn panes_in(hub: &Hub, window: WindowId) -> Vec<PaneId> {
    let grid = &hub.model.grid;
    let Some(shown) = grid.window(window) else {
        // A pane drawn alone, as a scene's is.
        return vec![SCENE_PANE];
    };
    let docked = shown.layout.docked().map(|(pane, _)| pane);
    let mut panes: Vec<_> = docked
        .filter(|pane| grid.kind(*pane) == Some(PaneKind::Code))
        .collect();
    let front = focused(hub, window);
    panes.sort_by_key(|pane| Some(*pane) != front);
    panes
}

/// Save and Find, for the file shown where the person is.
pub fn carry(win: &mut Win, tx: &mut Tx, command: CommandId, target: &Target) -> bool {
    if command != SAVE && command != FIND {
        return false;
    }
    let pane = match target {
        Target::Pane(pane) => Some(*pane),
        _ => panes(win).first().copied(),
    };
    match pane {
        Some(pane) if command == SAVE => act(win, pane, DraftAct::Save, tx),
        Some(pane) => find::open(win, pane, tx),
        None => return false,
    }
    true
}

/// The 0-based line the caret is on, in the code pane the person types into.
pub(super) fn caret_line(win: &Win) -> Option<(PaneId, usize)> {
    let pane = panes(win).first().copied()?;
    let edit = win.edits.get(&text_of(pane))?;
    let before = edit.text.get(..edit.focus)?;
    Some((pane, before.matches('\n').count()))
}

const NO_CARET: &str = "Put the caret in a line first";

/// Why Save, Find or the asking who wrote the caret's line has nothing to act on in `window`.
pub(crate) fn why(hub: &Hub, window: WindowId, command: CommandId) -> Option<&'static str> {
    let pane = panes_in(hub, window).first().copied();
    let file = pane.filter(|pane| shown_path(&hub.model, *pane).is_some());
    let Some(pane) = file else {
        return Some("No file is open");
    };
    if command == super::past::WHO {
        let typed = held(hub, pane).is_some_and(|on| on.window == window);
        return (!typed).then_some(NO_CARET);
    }
    if command != SAVE {
        return None;
    }
    let draft = draft_of(hub, pane);
    let clashes = draft.and_then(|draft| draft.settling()?.screen.as_ref());
    match clashes.map(Screen::left) {
        Some(0) => None,
        Some(_) => Some("Settle every clash first"),
        None => (!draft.is_some_and(Draft::dirty)).then_some("Nothing here is unsaved"),
    }
}

/// Whether the pane's draft has words its editor does not show.
fn behind(win: &Win, pane: PaneId) -> bool {
    let Ok(hub) = win.hub.try_borrow() else {
        return false;
    };
    let Some(draft) = draft_of(&hub, pane).filter(|draft| draft.ready()) else {
        return false;
    };
    match held(&hub, pane) {
        Some(on) => {
            let same = on.window == win.window && on.stamp == draft.stamp;
            !same || on.draft.is_none() && draft.writable()
        }
        None => draft.dirty(),
    }
}

/// What the pane's editor holds, when it is the file the pane shows. Invariant: one path under
/// two folders is two files, so a thread or a checkout that changed is told from the one typed in.
fn held(hub: &Hub, pane: PaneId) -> Option<&On> {
    let on = hub.panes.get::<Editor>(Some(pane))?.on.as_ref()?;
    let same = on.draft.is_none() || on.draft == id_of(hub, pane);
    (same && shown_path(&hub.model, pane) == Some(&on.path)).then_some(on)
}

/// Takes the server's words into the editors, sends what is due and keeps "2 s ago" true. Called
/// from the window's `poll` after its drain; the view runs again when it returns true.
pub fn follow(win: &mut Win, tx: &mut Tx, now: Millis) -> bool {
    let mut changed = false;
    let mut shows = false;
    for (nth, pane) in panes(win).into_iter().enumerate() {
        // What is worked out once for a text is kept in the pane's state, so there is one.
        with(win, pane, |_| ());
        let open = win.hub.try_borrow().map(|hub| covering(&hub, pane));
        if open.is_ok_and(|over| over.is_none()) {
            let said = with(win, pane, |editor| std::mem::take(&mut editor.unmarked));
            changed |= said == Some(true);
        }
        let Ok(hub) = win.hub.try_borrow() else {
            return changed;
        };
        // One a window, so panes on more files than are kept never push each other out in turn.
        let id = id_of(&hub, pane).filter(|_| nth == 0);
        if let Some(id) = id.filter(|id| hub.model.wire.drafts.get(id).is_none()) {
            let act = look(&hub, pane);
            drop(hub);
            dispatch(win, Msg::Draft(DraftMsg::Act(id, act)));
            continue;
        }
        let Some(draft) = draft_of(&hub, pane).filter(|draft| draft.ready()) else {
            continue;
        };
        let editor = hub.panes.get::<Editor>(Some(pane));
        shows |= draft.dirty() || editor.is_some_and(|editor| editor.skips > 0);
        let settled = draft.settling().is_none();
        let settled = settled && editor.is_some_and(|e| e.settle != Settling::default());
        drop(hub);
        if settled {
            with(win, pane, |editor| editor.settle = Settling::default());
            changed = true;
        }
        if behind(win, pane) {
            changed |= start(win, pane, None, true, tx);
        }
    }
    let due = win.hub.try_borrow().ok();
    let due = due.and_then(|hub| hub.model.wire.drafts_due(now));
    match due {
        Some(Millis(0)) => {
            dispatch(win, Msg::Draft(DraftMsg::Now(now)));
            changed = true;
        }
        Some(wait) => tx.wake_after(Duration::from_millis(wait.0)),
        None => {}
    }
    if shows {
        for pane in panes(win) {
            let moved = with(win, pane, |editor| {
                let moved = editor.now.0 / 1000 != now.0 / 1000;
                editor.now = now;
                editor.skips = editor.skips.saturating_sub(u8::from(moved));
                moved
            });
            changed |= moved == Some(true);
        }
        tx.wake_after(Duration::from_secs(1));
    }
    changed
}

/// The lines of `draft` that are not on disk, worked out once for each text.
fn changed(editor: &Editor, draft: &Draft) -> Rc<Vec<Range<usize>>> {
    if !draft.dirty() {
        return Rc::default();
    }
    let Ok(mut kept) = editor.changed.try_borrow_mut() else {
        return Rc::default();
    };
    match &*kept {
        Some(((stamp, base), lines))
            if *stamp == draft.stamp && base.as_deref() == draft.base() =>
        {
            lines.clone()
        }
        _ => {
            let lines = Rc::new(changed_lines(draft.was(), &draft.text));
            let at = (draft.stamp, draft.base().map(str::to_owned));
            *kept = Some((at, lines.clone()));
            lines
        }
    }
}

/// Whether the pane types into the file it shows, and has the keyboard for it.
pub(super) fn typing(pane: &PaneCx<'_>) -> bool {
    let edit = pane.edits.and_then(|edits| edits.get(&text_of(pane.pane)));
    editing(pane) && edit.is_some_and(|edit| edit.focused)
}

/// Whether the editor holds the file the pane shows.
pub(super) fn editing(pane: &PaneCx<'_>) -> bool {
    held(pane.hub, pane.pane).is_some()
}

/// The file as an editor, when the person types into it, looks something up in it, or has words
/// in it that are not saved. `disk` is the file the language server read.
pub(super) fn surface(
    pane: &PaneCx<'_>,
    key: &str,
    disk: Option<&Doc>,
    wide: Option<f32>,
) -> Option<El> {
    let id = pane.pane;
    let path = shown_path(pane.model(), id)?;
    let draft = draft_of(pane.hub, id);
    let blank = Editor::default();
    let editor_state = pane.state::<Editor>().unwrap_or(&blank);
    let held = pane.edits.and_then(|edits| edits.get(&text_of(id)));
    let held = held.filter(|_| editing(pane));
    // Words not saved show at once; the next poll makes them the ones typed into.
    let waits = draft.filter(|draft| held.is_none() && draft.dirty());
    let waits = waits.map(|draft| fresh(&draft.text));
    let edit = held.or(waits.as_ref())?;
    let found = find::found(pane, editor_state, edit);
    let debugger = fields::beside(pane.hub, id).and_then(|(_, held)| held);
    let stop = debugger.and_then(|held| source::stopped(&held.view, path));
    let over = Over {
        changed: draft
            .map(|draft| changed(editor_state, draft).to_vec())
            .unwrap_or_default(),
        at: editor_state.find.as_ref().map_or(0, |find| find.at),
        found: found.to_vec(),
        waves: disk
            .map(|disk| waves(pane, path, disk, edit))
            .unwrap_or_default(),
        tests: draft
            .map(|draft| tests(pane, editor_state, draft))
            .unwrap_or_default(),
        breakpoints: marked(pane.hub, id, path, wide),
        stop: stop.map(|line| lined(&edit.text, line)),
        read_only: held.is_none() || !draft.is_some_and(Draft::writable),
    };
    let hears = Hears {
        pane: id,
        typed,
        keys,
        test: signs::press,
        gutter,
    };
    let top = Rc::clone(&editor_state.top);
    let lang = Lang::for_path(path);
    let drawn = editor(pane.tokens(), key, text_of(id), edit, lang, over, hears);
    Some(drawn.on_scroll_offset(move |at: ScrollPos| top.set(at.offset[1])))
}

/// The tests in the words as they are typed, by their 0-based lines.
fn tests(pane: &PaneCx<'_>, editor: &Editor, draft: &Draft) -> Vec<(usize, String, Sign)> {
    let at = Text::Draft(draft.stamp, draft.dirty());
    let marks = signs::marks(pane.hub, pane.pane, &editor.signs, at, &draft.text);
    let sign = |mark: &Mark| {
        let line = mark.found.line.saturating_sub(1);
        (
            line,
            mark.found.name.clone(),
            Sign::of(&mark.state, mark.old),
        )
    };
    marks.iter().map(sign).collect()
}

/// The bytes of `line` in `text`.
fn lined(text: &str, line: LineNo) -> Range<usize> {
    byte_at(text, line, 0)..byte_at(text, line, usize::MAX)
}

/// The breakpoints of the file at `path`, by 0-based line; none when no room is kept for them. A
/// small screen or a pane under [`ROOMY`] keeps it only for a file that has one.
pub(super) fn marked(
    hub: &Hub,
    pane: PaneId,
    path: &str,
    wide: Option<f32>,
) -> Option<Vec<(usize, GutterMark)>> {
    let (_, held) = fields::beside(hub, pane)?;
    let marks: Vec<_> = held
        .into_iter()
        .flat_map(|held| source::marked(&held.view, path))
        .map(|(line, mark)| (line.index(), mark))
        .collect();
    let roomy = !touch(&hub.model.tokens) && wide.is_none_or(|wide| wide >= ROOMY);
    let room = roomy || !marks.is_empty();
    (room && held.is_none_or(|held| !held.older)).then_some(marks)
}

/// A press beside a line's number: the breakpoint there goes, or one is set.
pub(super) fn gutter(win: &mut Win, pane: PaneId, line: LineNo) {
    let hub = win.hub.try_borrow().ok();
    let path = hub.and_then(|hub| {
        fields::beside(&hub, pane)?;
        shown_path(&hub.model, pane).map(str::to_owned)
    });
    if let Some(path) = path {
        source::toggle(win, pane, &path, line);
    }
}

/// Why no breakpoint is set in what `pane` shows: its file's timeline or its clashes cover it.
pub(super) fn covering(hub: &Hub, pane: PaneId) -> Option<&'static str> {
    if past::open_in(hub, pane).is_some() {
        return Some(UNDER_TIMELINE);
    }
    settle::over(hub, pane).then_some(UNDER_CLASHES)
}

/// The file and the line the person is on in this window: the caret's, else the first selected.
/// None for the project's copy, and while the text is covered, which the pane then says.
pub fn caret(win: &Win) -> Option<(String, u64)> {
    let pane = *panes(win).first()?;
    let hub = win.hub.try_borrow().ok()?;
    fields::beside(&hub, pane)?;
    if covering(&hub, pane).is_some() {
        drop(hub);
        with(win, pane, |editor| editor.unmarked = true);
        return None;
    }
    let path = shown_path(&hub.model, pane)?.to_owned();
    let typed = win.edits.get(&text_of(pane));
    let typed = typed.filter(|_| held(&hub, pane).is_some()).map(|edit| {
        let before = edit.text.as_bytes().get(..edit.focus).unwrap_or_default();
        LineNo::from_index(before.iter().filter(|byte| **byte == b'\n').count())
    });
    let line = typed.or_else(|| super::pane::selected(&hub, pane))?;
    Some((path, u64::from(line.get())))
}

/// Why [`caret`] finds no line in `window`. Where the text is covered a press says it in the pane.
pub(crate) fn no_caret(hub: &Hub, window: WindowId) -> Option<&'static str> {
    let pane = panes_in(hub, window).first().copied();
    let Some(pane) = pane.filter(|pane| shown_path(&hub.model, *pane).is_some()) else {
        return Some("No file is open");
    };
    if fields::beside(hub, pane).is_none() {
        return Some(crate::debugger::pane::ANOTHER_COPY);
    }
    let on = held(hub, pane).is_some() || super::pane::selected(hub, pane).is_some();
    (!on && covering(hub, pane).is_none()).then_some(NO_CARET)
}

/// The language server's problems, which are about the file on disk, where their bytes are in
/// the text now; one inside what was typed is dropped until the file is saved.
fn waves(
    pane: &PaneCx<'_>,
    path: &str,
    disk: &Doc,
    edit: &TextEdit,
) -> Vec<(Range<usize>, yd_core::row::Tone)> {
    let found = crate::lsp::marks::waves(pane.model(), path, disk);
    if found.is_empty() {
        return found;
    }
    let Splice { at, cut, put } = Splice::between(disk.text(), &edit.text);
    let end = at.saturating_add(cut);
    let moved = |byte: usize| byte.saturating_sub(cut).saturating_add(put.len());
    let kept = found.into_iter().filter_map(|(bytes, tone)| match bytes {
        bytes if bytes.end <= at => Some((bytes, tone)),
        bytes if bytes.start >= end => Some((moved(bytes.start)..moved(bytes.end), tone)),
        _ => None,
    });
    kept.collect()
}

/// A press on the code: typing begins there. A finger that reads does not raise the keyboard, so
/// a touch screen begins with Edit instead.
pub(super) fn place(win: &mut Win, pane: PaneId, line: LineNo, col: usize, tx: &mut Tx) {
    let hub = win.hub.try_borrow().ok();
    let reads = hub.is_none_or(|hub| touch(&hub.model.tokens));
    if !reads {
        begin(win, pane, Some((line, col)), tx);
    }
}

pub(super) fn begin(win: &mut Win, pane: PaneId, at: Option<(LineNo, usize)>, tx: &mut Tx) {
    if start(win, pane, at, false, tx) {
        edit::focus(tx, &key_of(pane));
    }
}

/// Whether the open file at `path` has words that are not saved, in the folder shown or in the
/// thread's other one: its tab's dot.
pub(super) fn unsaved(hub: &Hub, pane: PaneId, path: &str) -> bool {
    let known = hub.model.tables.get(OPEN_FILES).is_some();
    let Some(thread) = shown::of_pane(hub, pane).filter(|_| known) else {
        return false;
    };
    let dirty = |path: String| {
        let thread = thread.id.clone();
        let draft = hub.model.wire.drafts.get(&DraftId { thread, path });
        draft.is_some_and(Draft::dirty)
    };
    match path.starts_with('/') {
        true => dirty(path.to_owned()),
        false => [shown::works_in(hub, thread), thread.cwd.as_str()]
            .into_iter()
            .any(|folder| dirty(format!("{folder}/{path}"))),
    }
}
