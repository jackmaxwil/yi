//! Code viewer pane: tabs for the open files, the breadcrumb and one file on the code surface.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use rune::{Cx, El, Key, KeyEvent, Tx, col, row, text};
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::command::run::{PREVIEW, opened_last, previewed, shown_path};
use yd_core::command::table::{Command, OPEN_FILE, Route, Run, Target};
use yd_core::command::tools::lsp::{REFERENCES, RESTART};
use yd_core::feed::{FILES, FeedEvent, FeedStatus, OPEN_FILES, SourceCmd, Table};
use yd_core::ids::{Millis, PaneId, RowId, TabId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::benches::Mark;
use yd_core::row::{Row, Rows, Value};
use yd_core::tokens::Tokens;
use yd_ui::chrome::tabs::{Tab, Tabs};
use yd_ui::code::colour::{Loaded, Wake, load};
use yd_ui::code::doc::{Doc, Lang, LineNo};
use yd_ui::code::marks::{Marks, Tint};
use yd_ui::code::pointer::CodeEvent;
use yd_ui::code::rows::{InView, Lines, line_of, thing};
use yd_ui::code::view::{CodeView, Gutter};
use yd_ui::grid_view::view::{focused, narrow};
use yd_ui::kit::signs::Sign;
use yd_ui::overlay::pick::Finder;
use yd_ui::pane::{PaneCx, PaneDef, SCENE_PANE, TabAsk};
use yd_ui::theme::look::{META, colour};
use yd_ui::theme::scale::touch;
use yd_ui::win::{Hub, Win, ask, dispatch};

use super::{bars, edit, head, help, past, place, refs, settle};
use crate::debugger::{fields, pane as debugger, source};
use crate::lsp::marks;
use crate::testing::signs;
use yd_ui::states::status::Status;

use super::states::WORDS;

pub(super) mod scenes;
#[cfg(test)]
mod tests;

pub const DEF: PaneDef = PaneDef {
    kind: PaneKind::Code,
    view,
    scenes: scenes::SCENES,
    commands: &[
        crate::starts::PICK_FILE_COMMAND,
        edit::SAVE_COMMAND,
        edit::FIND_COMMAND,
        past::WHO_COMMAND,
        edit::CARET_COMMAND,
        help::COMMANDS[0],
        help::COMMANDS[1],
        help::COMMANDS[2],
        help::COMMANDS[3],
        help::COMMANDS[4],
        help::COMMANDS[5],
        help::COMMANDS[6],
        help::COMMANDS[7],
        help::COMMANDS[8],
        Command {
            id: RESTART,
            title: "Restart Language Servers",
            key: None,
            menu: None,
            kinds: &[],
            route: Route::Wire,
        },
        Command {
            id: OPEN_FILE,
            title: "Open in Code Viewer",
            key: None,
            menu: None,
            kinds: &[Kind::File, Kind::Lines],
            route: Route::Model,
        },
        Command {
            id: REFERENCES,
            title: "Find References",
            key: None,
            menu: None,
            kinds: &[Kind::Lines],
            route: Route::Wire,
        },
    ],
    settings: &[],
    tabs: Some(file_tabs),
    on_tab: Some(on_tab),
    finder: Some(Finder::Keyed(thing_at)),
};

/// A panel between two lines of the open file.
#[derive(Debug, Clone, Copy)]
pub struct Slot {
    pub after: LineNo,
    /// Names the slot's row: `<pane key>.slot.<name>`.
    pub name: &'static str,
    pub build: fn(&Hub, PaneId) -> El,
}

/// What other parts of the app put on this pane's open file, and what its reader selected.
#[derive(Default)]
pub struct Viewer {
    /// Marks for the file at this path: a language server's, a debugger's, names to follow.
    pub marks: Option<(String, Rc<Marks>)>,
    pub slot: Option<Slot>,
    selected: Option<(RowId, Lines)>,
}

/// The file a tab row stands for.
fn path(tab: &Row) -> &str {
    tab.words("path").unwrap_or_default()
}

/// A path's last part, which names its tab.
fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

fn tabs(table: &Table) -> impl Iterator<Item = &Row> {
    (0..table.len()).filter_map(|at| table.get(at))
}

/// The tab that shows: the one opened last.
fn current(table: &Table) -> Option<&Row> {
    opened_last(table)
}

/// Opens `file` from a handler: runs `code.open`, which makes its tab the one that shows
/// and asks the files source for its text.
pub fn show(win: &mut Win, file: &Address) {
    let run = Run::new(OPEN_FILE).on(Target::Thing(file.clone()));
    dispatch(win, Msg::Command(Route::Model, run));
}

/// The number `code.open` gave an open file's row: its tab's id for as long as it is open.
fn tab_id(tab: &Row) -> Option<TabId> {
    tab.words("tab")?.parse().ok().map(TabId)
}

/// The pane's tabs for its bar: one an open file, the one opened last in front with its
/// facts as the meta.
fn file_tabs(pane: &PaneCx<'_>) -> Tabs {
    let Some(table) = pane.model().tables.get(OPEN_FILES) else {
        return Tabs::default();
    };
    let shown = Shown::of(pane.hub, pane.pane);
    // A pane about one file has that file as its one tab, whatever else is open.
    if let Some(shown) = shown.as_ref().filter(|shown| shown.about) {
        let tab = Tab {
            title: name(shown.path).to_owned(),
            dot: edit::unsaved(pane.hub, pane.pane, shown.path),
            meta: shown.meta(pane.hub),
            ..Tab::of(PaneKind::Code)
        };
        return Tabs {
            active: Some(tab.id),
            tabs: vec![tab],
            adds: false,
            tool: None,
        };
    }
    let front = shown.as_ref().map(|shown| &shown.id);
    let files = tabs(table).filter_map(|file| {
        let name = name(path(file));
        let meta = shown.as_ref().filter(|_| front == Some(&file.id));
        Some(Tab {
            id: tab_id(file)?,
            title: name.to_owned(),
            meta: meta.map(|shown| shown.meta(pane.hub)).unwrap_or_default(),
            preview: previewed(file),
            dot: edit::unsaved(pane.hub, pane.pane, path(file)),
            ..Tab::of(PaneKind::Code)
        })
    });
    Tabs {
        tabs: files.collect(),
        active: shown.as_ref().and_then(|shown| tab_id(shown.tab?)),
        adds: false,
        tool: None,
    }
}

/// What the bar asks: a file in front, or its tab closed. Its text stays with the files
/// source until that drops it. The tab in front, pressed, is kept: a look no longer.
fn on_tab(win: &mut Win, _: PaneId, ask: TabAsk) {
    let (tab, close) = match ask {
        TabAsk::Show(tab) => (tab, false),
        TabAsk::Close(tab) => (tab, true),
        TabAsk::New => return,
    };
    let file = win.hub.try_borrow().ok().and_then(|hub| {
        let table = hub.model.tables.get(OPEN_FILES)?;
        let file = tabs(table).find(|file| tab_id(file) == Some(tab))?;
        let front = current(table).is_some_and(|front| front.id == file.id);
        let address = Address::new(Kind::File, path(file)).ok()?;
        Some((file.id.clone(), address, front))
    });
    match file {
        Some((id, ..)) if close => dispatch(win, Msg::Feed(OPEN_FILES, FeedEvent::Remove(id))),
        Some((_, file, true)) => show(win, &file),
        Some((_, file, false)) => {
            let look = Run {
                text: Some(PREVIEW.to_owned()),
                ..Run::new(OPEN_FILE).on(Target::Thing(file))
            };
            dispatch(win, Msg::Command(Route::Model, look));
        }
        None => {}
    }
}

/// The file a pane shows, and its text once the files source has read it.
struct Shown<'a> {
    id: RowId,
    path: &'a str,
    /// Its row among the open files; a file the pane is about may have none.
    tab: Option<&'a Row>,
    /// Whether the pane is about this file, and so shows no other.
    about: bool,
    loaded: Option<Loaded>,
}

impl<'a> Shown<'a> {
    fn of(hub: &'a Hub, pane: PaneId) -> Option<Shown<'a>> {
        let file = shown_path(&hub.model, pane)?;
        let open = hub.model.tables.get(OPEN_FILES);
        let tab = open.and_then(|open| tabs(open).find(|tab| path(tab) == file));
        let id = tab.map_or_else(|| RowId::new(format!("file:{file}")), |tab| tab.id.clone());
        let about = hub.model.grid.thing(pane).is_some();
        let files = hub.model.tables.get(FILES);
        let read = files.and_then(|files| Some((files.version(), files.find(&id)?)));
        let loaded = read.and_then(|(stamp, read)| {
            // A long file is coloured on a worker, which wakes the first window when done.
            let wake = hub.wins.first().map(|(_, app)| {
                let app = app.clone();
                Box::new(move || app.update(|_, _| {})) as Wake
            });
            let lang = Lang::for_path(file);
            Some(load(id.as_str(), stamp, read.words("text")?, lang, wake))
        });
        Some(Shown {
            id,
            path: file,
            tab,
            about,
            loaded,
        })
    }

    fn is_new(&self) -> bool {
        let new = |tab: &Row| tab.get("new") == Some(&Value::Flag(true));
        self.tab.is_some_and(new)
    }

    /// The header's facts: `Rust · 23 lines · new · 1 error`.
    fn meta(&self, hub: &Hub) -> String {
        let mut facts = vec![Lang::for_path(self.path).title().to_owned()];
        facts.extend(self.loaded.as_ref().map(|loaded| {
            // The empty line past the last line end is drawn and not counted.
            let past = usize::from(loaded.doc.text().ends_with('\n'));
            format!("{} lines", loaded.doc.lines().saturating_sub(past))
        }));
        facts.extend(self.is_new().then(|| "new".to_owned()));
        facts.extend(marks::counted(&hub.model, self.path));
        facts.join(" · ")
    }

    /// The marks others put on this file under the green bars of a file new in this thread,
    /// and on those what the language server says of it.
    fn marks(&self, hub: &Hub, pane: PaneId, viewer: Option<&Viewer>) -> Rc<Marks> {
        let theirs = viewer
            .and_then(|viewer| viewer.marks.as_ref())
            .filter(|(file, _)| file == self.path)
            .map(|(_, marks)| (**marks).clone());
        let base = theirs.unwrap_or_default();
        let base = match self.is_new() {
            true => base.tint_all(Tint::Added),
            false => base,
        };
        let base = match fields::beside(hub, pane).and_then(|(_, held)| held) {
            Some(held) => source::onto(base, &held.view, self.path),
            None => base,
        };
        Rc::new(match &self.loaded {
            Some(loaded) => marks::onto(base, &hub.model, self.path, &loaded.doc),
            None => base,
        })
    }
}

/// What a keyed element of this pane's surface stands for: a row of the references panel,
/// the lines the reader selected when the key is one of them, else the key's own line.
pub fn thing_at(hub: &Hub, pane: PaneId, key: &str) -> Option<Thing> {
    if let Some(reference) = refs::thing_at(hub, pane, key) {
        return Some(reference);
    }
    // A line of a timeline's change has the number it had then.
    if past::open_in(hub, pane).is_some() {
        return None;
    }
    let shown = Shown::of(hub, pane)?;
    let line = line_of(key)?;
    let viewer = hub.panes.get::<Viewer>(Some(pane));
    let selected = viewer
        .and_then(|viewer| viewer.selected.as_ref())
        .filter(|(file, lines)| *file == shown.id && lines.contains(line))
        .map(|(_, lines)| *lines);
    let lines = selected.unwrap_or(Lines::new(line, line));
    thing(shown.path, &shown.loaded?.doc, lines)
}

/// The first line the reader selected in the file `pane` shows.
pub(super) fn selected(hub: &Hub, pane: PaneId) -> Option<LineNo> {
    let (file, lines) = hub.panes.get::<Viewer>(Some(pane))?.selected.as_ref()?;
    (Shown::of(hub, pane)?.id == *file).then(|| lines.first())
}

/// A letter typed while a file is read and no field has the keyboard, as one attached to an iPad
/// sends it: typing begins there. A window's key hook asks it last.
pub fn types(win: &mut Win, event: &KeyEvent, tx: &mut Tx) -> bool {
    let words = match &event.key {
        Key::Text(words) if !event.mods.cmd && !event.mods.ctrl => words,
        _ => return false,
    };
    let read = win.hub.try_borrow().ok().and_then(|hub| {
        let window = win.window;
        let pane = match hub.model.grid.window(window) {
            None => SCENE_PANE,
            Some(_) => focused(&hub, window)?,
        };
        let one = narrow::of(&hub, window);
        let hid = one.is_some_and(|one| one.screen != narrow::Screen::Pane)
            || hub
                .model
                .grid
                .kind(pane)
                .is_some_and(|kind| kind != PaneKind::Code)
            || yd_ui::shown::fresh(&hub, window)
            || edit::covering(&hub, pane).is_some();
        let here = tx.focused().is_none() || tx.focus_within(&bars::key_of(pane));
        let path = shown_path(&hub.model, pane)?.to_owned();
        let waits = touch(&hub.model.tokens) && edit::held(&hub, pane).is_none();
        (here && !hid).then_some((pane, waits.then_some(path)))
    });
    let Some((pane, waits)) = read else {
        return false;
    };
    let mut owed = edit::with(win, pane, |editor| std::mem::take(&mut editor.owed));
    let owed = owed.get_or_insert_default();
    // A space alone is a look at the thing pointed at, never the first letter of an edit.
    if words == " " && owed.words.is_empty() {
        return false;
    }
    owed.words.push_str(words);
    match waits {
        Some(path) => {
            owed.path = path;
            let owed = std::mem::take(owed);
            edit::with(win, pane, |editor| editor.owed = owed);
            tx.wake_after(Duration::ZERO);
        }
        None => begin(win, pane, None, &owed.words, tx),
    }
    true
}

/// Incident: a key that overtook the tap it came with was typed at the file's first letter. So
/// letters wait this long for a tap to say where they go.
const TAP: Millis = Millis(250);

/// Letters typed over a file that is read on a touch screen, until it is known where they go.
#[derive(Debug, Default)]
pub(super) struct Owed {
    path: String,
    words: String,
    till: Option<Millis>,
}

/// Types the letters no tap came for, where the caret was or in the lines in view.
pub(super) fn owed(win: &mut Win, pane: PaneId, tx: &mut Tx, now: Millis) -> bool {
    let words = edit::with(win, pane, |editor| {
        let owed = &mut editor.owed;
        if owed.words.is_empty() {
            return None;
        }
        let till = *owed.till.get_or_insert(Millis(now.0.saturating_add(TAP.0)));
        if now < till {
            tx.wake_after(Duration::from_millis(till.0.saturating_sub(now.0)));
            return None;
        }
        Some(std::mem::take(owed))
    });
    let Some(owed) = words.flatten() else {
        return false;
    };
    let hub = win.hub.try_borrow().ok();
    let same = hub.is_some_and(|hub| shown_path(&hub.model, pane) == Some(&owed.path));
    if same {
        begin(win, pane, None, &owed.words, tx);
    }
    same
}

/// Typing begins with `words` at `at`, else where the caret was, else in the lines in view.
fn begin(win: &mut Win, pane: PaneId, at: Option<(LineNo, usize)>, words: &str, tx: &mut Tx) {
    let first = || {
        if edit::left(win, pane) {
            return None;
        }
        let hub = win.hub.try_borrow().ok()?;
        let path = shown_path(&hub.model, pane)?;
        let seen = hub.panes.get::<InView>(Some(pane));
        let seen = seen.and_then(|seen| seen.0.as_ref());
        // The first line in view is often cut, and a caret on it would scroll the text to show it.
        let first =
            seen.filter(|(of, ..)| of == path)
                .map(|(.., lines)| match lines.first().index() {
                    0 => lines.first(),
                    cut => LineNo::from_index(cut.saturating_add(1)).min(lines.last()),
                });
        Some((selected(&hub, pane).or(first)?, 0))
    };
    let at = at.or_else(first);
    if edit::begin(win, pane, at, tx) && !words.is_empty() {
        edit::insert(win, pane, words, tx);
    }
}

/// The file a surface was built for, kept by the handler that hears it.
struct Open {
    pane: PaneId,
    id: RowId,
    key: String,
    path: String,
    doc: Arc<Doc>,
    /// The tests that begin in it, whose signs a press runs.
    tests: Vec<(LineNo, String)>,
}

/// What the surface told this pane: the references panel hears it first, then the language
/// server's marks. The view draws nothing from the selection, so hearing of it runs no view.
fn heard(win: &mut Win, open: &Open, event: CodeEvent, tx: &mut Tx) {
    if refs::heard(win, tx, open.pane, event) {
        return;
    }
    if let CodeEvent::TestPress(line) = event {
        let test = open.tests.iter().find(|(at, _)| *at == line);
        if let Some((_, name)) = test {
            signs::press(win, open.pane, name);
        }
        return;
    }
    let file = marks::File {
        surface: &open.key,
        path: &open.path,
        doc: &open.doc,
    };
    if marks::heard(win, &file, event, tx) {
        return;
    }
    match event {
        CodeEvent::Selection(lines) => {
            if let Ok(mut hub) = win.hub.try_borrow_mut()
                && let Some(viewer) = hub.panes.get_mut::<Viewer>(Some(open.pane))
            {
                viewer.selected = lines.map(|lines| (open.id.clone(), lines));
            }
            tx.live_only();
        }
        CodeEvent::GutterPress(line) => edit::gutter(win, open.pane, line),
        CodeEvent::HoverStart(_)
        | CodeEvent::HoverEnd(_)
        | CodeEvent::Press(_)
        | CodeEvent::CommandPress(_)
        | CodeEvent::TestPress(_)
        | CodeEvent::SecondaryPress { .. } => {}
    }
}

/// The open file on the code surface, with what the pane's state and the language server
/// put on it: the references panel under its line, the quick-fix bar under its own.
fn surface(pane: &PaneCx<'_>, key: &str, shown: &Shown<'_>, wide: Option<f32>) -> Option<El> {
    let loaded = shown.loaded.as_ref()?;
    let viewer = pane.state::<Viewer>();
    let id = pane.pane;
    let blank = edit::Editor::default();
    let editor = pane.state::<edit::Editor>().unwrap_or(&blank);
    let read = signs::Text::Disk(loaded.doc.rev());
    let tests = signs::marks(pane.hub, id, &editor.signs, read, loaded.doc.text());
    let line = |test: &Mark| LineNo::from_index(test.found.line.saturating_sub(1));
    let mut marked = shown.marks(pane.hub, id, viewer);
    if !tests.is_empty() {
        let sign =
            |marks: Marks, test: &Mark| marks.test(line(test), Sign::of(&test.state, test.old));
        marked = Rc::new(tests.iter().fold((*marked).clone(), sign));
    }
    let open = Open {
        pane: id,
        id: shown.id.clone(),
        key: key.to_owned(),
        path: shown.path.to_owned(),
        doc: loaded.doc.clone(),
        tests: tests
            .iter()
            .map(|test| (line(test), test.found.name.clone()))
            .collect(),
    };
    let fix = marks::bar_line(pane.hub, &open.path);
    let (shown_path, shown_doc) = (open.path.clone(), open.doc.clone());
    let (bar_key, file) = (open.key.clone(), open.path.clone());
    let needs = marked.gutters();
    let view = CodeView::new(
        key,
        pane.tokens(),
        loaded.doc.clone(),
        loaded.colours.clone(),
    )
    .marks(marked)
    .gutter(Gutter {
        problems: needs.problems || help::view::served(pane.hub, id),
        marks: needs.marks || edit::marked(pane.hub, id, shown.path, wide).is_some(),
        tests: !tests.is_empty(),
        ..needs
    })
    .on_event(move |win, event, tx| heard(win, &open, event, tx))
    .on_place(move |win, line, col, tx| {
        let owed = edit::with(win, id, |editor| std::mem::take(&mut editor.owed.words));
        begin(win, id, Some((line, col)), &owed.unwrap_or_default(), tx);
    })
    .on_visible(move |win, lines| {
        if let Ok(mut hub) = win.hub.try_borrow_mut()
            && let Some(seen) = hub.panes.get_mut::<InView>(Some(id))
        {
            seen.0 = Some((shown_path.clone(), shown_doc.clone(), lines));
        }
    });
    // Incident: a slot is as wide as the file's longest line, so in a narrow pane the peek
    // panel's Attach all lay past the pane's edge. A slot is held to the width in view.
    let fit = move |panel: El| match wide {
        Some(wide) => row().w(wide).child(panel),
        None => panel,
    };
    let view = match viewer.and_then(|viewer| viewer.slot) {
        Some(slot) => view.slot(slot.after, slot.name, move |hub| fit((slot.build)(hub, id))),
        None => view,
    };
    let view = match fix {
        Some(line) => view.slot(line, "fix", move |hub| {
            fit(marks::bar(hub, &bar_key, &file, line))
        }),
        None => view,
    };
    Some(place::followed(view.build(), editor, shown.path))
}

/// The most of one file the files source reads (its `MAX_TEXT`); the row says when it cut.
const READ_CAP_MIB: u32 = 2;

/// The files source's cut, said where the text stops being whole: what was kept and how to
/// read the rest.
fn cut_row(tokens: &Tokens, key: &str, file: &Row) -> El {
    let lines = file.words("lines").unwrap_or("0");
    let said = format!(
        "[…] first {lines} lines shown: the files source reads {READ_CAP_MIB} MiB of a file at most; open it in an editor for the rest"
    );
    row()
        .key(format!("{key}.cut"))
        .w_full()
        .h(20.0)
        .px(tokens.gutter)
        .center_y()
        .child(text(said).font(META).color(colour(tokens.faint)).truncate())
}

fn view(pane: &PaneCx<'_>, cx: &mut Cx<Win>) -> El {
    let tokens = pane.tokens();
    let key = pane.key(PaneKind::Code);
    let shown = Shown::of(pane.hub, pane.pane);
    let file = shown.as_ref().map(|shown| shown.path);
    let head = file.map(|file| head::view(pane, cx, &key, file));
    let wide = cx.layout_size(&format!("{key}.code")).map(|[wide, _]| wide);
    let whole = cx.layout_size(&key).map(|[wide, _]| wide);
    let files = pane.model().tables.get(FILES);
    let read = shown.as_ref().and_then(|shown| files?.find(&shown.id));
    // Invariant: a file's text is asked for when its tab opens. A file a pane is about and
    // no tab holds was asked for by nothing, so the pane asks.
    let unread = shown
        .as_ref()
        .filter(|shown| read.is_none() && shown.tab.is_none());
    let asked = unread.map(|shown| {
        let file = PathBuf::from(shown.path);
        ask(
            format!("{key}.unread.{}.ask", shown.path),
            Msg::Source(FILES, SourceCmd::Read(file)),
        )
    });
    let cut = read
        .filter(|row| row.get("truncated") == Some(&Value::Flag(true)))
        .map(|row| cut_row(tokens, &key, row));
    let body = past::body(pane, &key, whole)
        .or_else(|| settle::view(pane, &key, whole))
        .or_else(|| edit::surface(pane, &key, wide))
        .or_else(|| surface(pane, &key, shown.as_ref()?, wide))
        .unwrap_or_else(|| {
            // No file open is empty; an open file whose text has not come is the files source's.
            let failed = read.and_then(|row| row.words("error"));
            let status = match (shown.as_ref(), failed) {
                (None, _) => Status::Empty,
                (Some(_), Some(why)) => Status::Error(why.to_owned()),
                (Some(_), None) => match pane.model().tables.get(FILES).map(Table::status) {
                    None | Some(FeedStatus::Live | FeedStatus::Empty) => Status::Loading,
                    Some(status) => Status::of_feed(status),
                },
            };
            yd_ui::states::status::view(pane, &key, &status, &WORDS)
        });
    // After the body: it is what looks the matches up.
    let found = bars::find_bar(pane, &key);
    col()
        .key(key.clone())
        .w_full()
        .h_full()
        .fill(colour(tokens.pane_tint.alpha(tokens.glass_pane)))
        .children(head.into_iter().flatten())
        .children(debugger::refusal(pane, &key))
        .children(bars::unmarked(pane, &key))
        .children(settle::writing(pane, &key).or_else(|| bars::over(pane, &key)))
        .children(past::wrote(pane, &key))
        .children(found)
        .children(help::view::bars(pane, cx, &key))
        .children(cut)
        .child(body)
        .children(bars::keys(pane, &key))
        .children(edit::opened(pane.hub, pane.pane, &key))
        .children(signs::asked(pane, &key))
        .children(debugger::look(pane.hub, pane.pane, &key))
        .children(asked)
        .children(marks::card(pane.hub, cx, &key))
        .children(help::view::hanging(pane, cx, &key))
}
