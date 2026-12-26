//! The trees over the composer, as the terminal lists them: the session's entries, branches a
//! rewind left included (`/tree`, or Esc twice in an empty box), and the plan ledger (`/plantree`).

mod plan;

use std::time::{Duration, Instant};

use rune::{Cursor, El, Key, KeyEvent, Tx, col, row, text};
use yd_core::address::uri::Address;
use yd_core::command::table::{Route, Run, Target};
use yd_core::ids::{EntryId, PaneId};
use yd_core::msg::Msg;
use yd_core::reduce::step::commands::{PLAN_READ, message_address};
use yd_core::reduce::threads::tree::{Filter, Role, Row, shown, start};
use yd_core::reduce::threads::{Ledger, Thread};
use yd_core::tokens::{Rgba, Tokens};
use yd_ui::shown::DRAFT;
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::theme::scale::{HIT, line_hit, touch};
use yd_ui::win::{Hub, Win, ask, field};

use super::chat_mut;
use crate::chat::composer::back;

/// Rows drawn at once, around the picked one.
const ROWS: usize = 12;
/// Rows PgUp and PgDn move, as the terminal's tree moves.
const PAGE: usize = 8;
/// The terminal's window for the second Esc that opens the tree.
const TWICE: Duration = Duration::from_millis(500);
/// Points a branch sits in from its parent.
const STEP: f32 = 12.0;

/// Which tree is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum What {
    #[default]
    Session,
    Plan,
}

/// The open tree: which, the row picked, the search typed, and which rows the filter keeps.
/// A picked row is held by its id, so the tree keeps it as rows arrive.
#[derive(Debug, Clone, Default)]
pub struct Open {
    pub what: What,
    pub picked: Option<String>,
    pub query: String,
    pub filter: Filter,
}

/// A row's ink, a theme value each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ink {
    Head,
    Fg,
    Dim,
    Faint,
    Accent,
    Ok,
    Bad,
    Warn,
}

impl Ink {
    fn of(self, tokens: &Tokens) -> Rgba {
        match self {
            Self::Head | Self::Accent => tokens.accent,
            Self::Fg => tokens.fg,
            Self::Dim => tokens.dim,
            Self::Faint => tokens.faint,
            Self::Ok => tokens.ok,
            Self::Bad => tokens.bad,
            Self::Warn => tokens.warn,
        }
    }
}

/// One drawn row of either tree: its depth and place among its parent's rows, the words a
/// search matches, and its runs of text.
#[derive(Debug, Clone)]
struct Line {
    id: String,
    depth: usize,
    last: bool,
    /// It starts a turn, where ⌥↑↓ stops.
    turn: bool,
    find: String,
    cells: Vec<(String, Ink)>,
}

impl Line {
    fn new(id: String, depth: usize, last: bool, find: String) -> Self {
        let cells = Vec::new();
        let turn = false;
        Self {
            id,
            depth,
            last,
            turn,
            find,
            cells,
        }
    }

    fn cell(mut self, words: String, ink: Ink) -> Self {
        self.cells.push((words, ink));
        self
    }

    /// An entry's row: a dot on the leaf's branch, who spoke, and the words.
    fn entry(row: &Row) -> Self {
        let ink = match row.role {
            Role::User => Ink::Accent,
            Role::Assistant => Ink::Ok,
            Role::Tool | Role::Custom | Role::Compaction => Ink::Faint,
        };
        let id = row.id.as_str().to_owned();
        let mut line = Self::new(id, row.depth, row.last, row.words.clone());
        line.turn = row.role == Role::User;
        if row.on_path {
            line = line.cell("● ".to_owned(), Ink::Accent);
        }
        let lead = row.role.lead().to_owned();
        line.cell(lead, ink).cell(row.words.clone(), Ink::Fg)
    }
}

/// Opens the session tree over the pane's composer and gives it the keyboard.
pub(crate) fn open(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str) {
    show(win, tx, pane, key, What::Session);
}

/// Opens the plan tree; its panel asks the server for the ledger as it is first laid out.
pub(crate) fn open_plan(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str) {
    show(win, tx, pane, key, What::Plan);
}

fn show(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str, what: What) {
    chat_mut(win, pane, |chat| {
        chat.tree = Some(Open {
            what,
            ..Open::default()
        });
    });
    // Incident: a slash line's Return clears the draft, and a field changed in the same step
    // with its model still focused keeps the keyboard over any focus asked for.
    if let Some(draft) = win.edits.get_mut(&field(pane, DRAFT)) {
        draft.focused = false;
    }
    tx.focus_when_shown(format!("{key}.tree"), false);
}

fn close(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str) {
    chat_mut(win, pane, |chat| chat.tree = None);
    tx.focus(format!("{key}.composer.input"), false);
}

/// Esc in an empty composer with no turn running: a second within the terminal's window opens
/// the tree. Invariant: the first is taken too, since an Esc the box leaves blurs it.
pub(crate) fn twice(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str) -> bool {
    let now = Instant::now();
    let mut second = false;
    chat_mut(win, pane, |chat| {
        second = chat.esc.is_some_and(|at| now.duration_since(at) < TWICE);
        chat.esc = (!second).then_some(now);
    });
    if second {
        open(win, tx, pane, key);
    }
    true
}

/// The rows the open tree lists, and where the picked one is among them.
fn listed(thread: &Thread, open: &Open) -> (Vec<Line>, usize) {
    let (kept, first) = match open.what {
        What::Session => {
            let rows = thread.entries.rows();
            let kept = shown(&rows, open.filter, &open.query);
            let first = start(&kept).map(|id| id.as_str().to_owned());
            (kept.into_iter().map(Line::entry).collect(), first)
        }
        What::Plan => {
            let mut all = Vec::new();
            if let Some(Ledger::Read(read)) = &thread.ledger {
                plan::lines(&read.plan, &read.subplans, 0, &mut all);
            }
            let needle = open.query.to_lowercase();
            all.retain(|line| line.find.to_lowercase().contains(&needle));
            let first = all.first().map(|line| line.id.clone());
            (all, first)
        }
    };
    let picked = open.picked.clone().or(first);
    let at = kept
        .iter()
        .position(|line| Some(&line.id) == picked.as_ref());
    (kept, at.unwrap_or(0))
}

/// The keys the open tree takes, as the terminal's: moves, turns, pages, the filter, a search.
fn keys(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str, event: &KeyEvent) -> bool {
    if event.mods.cmd || event.mods.ctrl {
        return false;
    }
    let Some(mut open) = held(win, pane) else {
        return false;
    };
    let plan = open.what == What::Plan;
    if event.key == Key::Escape || (plan && event.key == Key::Enter) {
        close(win, tx, pane, key);
        return true;
    }
    let rows = |hub: &Hub, open: &Open| {
        let thread = super::shown(hub, pane);
        thread
            .map(|thread| listed(thread, open))
            .unwrap_or_default()
    };
    let Ok(hub) = win.hub.try_borrow() else {
        return false;
    };
    let (kept, at) = rows(&hub, &open);
    let id = |at: usize| kept.get(at).map(|line| line.id.clone());
    let last = kept.len().saturating_sub(1);
    let turn = |forward: bool| {
        let mut steps = (0..at).rev().collect::<Vec<_>>();
        if forward {
            steps = (at.saturating_add(1)..kept.len()).collect();
        }
        let found = steps
            .into_iter()
            .find(|n| kept.get(*n).is_some_and(|line| line.turn));
        found.and_then(id)
    };
    let alt = event.mods.alt;
    let picked = match &event.key {
        Key::Up if alt => turn(false),
        Key::Down if alt => turn(true),
        Key::Up => id(at.saturating_sub(1)),
        Key::Down => id(at.saturating_add(1).min(last)),
        Key::PageUp => id(at.saturating_sub(PAGE)),
        Key::PageDown => id(at.saturating_add(PAGE).min(last)),
        Key::Home => id(0),
        Key::End => id(last),
        Key::Enter => {
            let to = super::shown(&hub, pane).and_then(|now| entry(now, &kept.get(at)?.id));
            drop(hub);
            if let Some(to) = to {
                go(win, tx, pane, key, to);
            }
            return true;
        }
        Key::Tab | Key::Backspace | Key::Text(_) => {
            match &event.key {
                Key::Tab if !plan => open.filter = open.filter.next(),
                Key::Backspace => {
                    open.query.pop();
                }
                Key::Text(typed) if !alt => open.query.push_str(typed),
                _ => return false,
            }
            // Incident: in the terminal a search that hid the picked row drew the first as
            // picked while Return acted on the hidden one; the first shown is picked here.
            let (now, _) = rows(&hub, &open);
            let still = now
                .iter()
                .any(|line| Some(&line.id) == open.picked.as_ref());
            (!still)
                .then(|| now.first().map(|line| line.id.clone()))
                .flatten()
                .or(open.picked.clone())
        }
        _ => return false,
    };
    drop(hub);
    open.picked = picked.or(open.picked);
    chat_mut(win, pane, |chat| chat.tree = Some(open));
    true
}

/// The address of the entry the row `id` names.
fn entry(thread: &Thread, id: &str) -> Option<Address> {
    message_address(&thread.id, &EntryId::new(id)).ok()
}

/// Closes the tree and takes the conversation back to the entry `to`; the files stay.
fn go(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str, to: Address) {
    close(win, tx, pane, key);
    back::go(win, pane, to, false);
}

fn held(win: &Win, pane: PaneId) -> Option<Open> {
    let hub = win.hub.try_borrow().ok()?;
    let chat = hub.panes.get::<super::Chat>(Some(pane))?;
    chat.tree.clone()
}

/// The first and past-last row drawn: `ROWS` of them around `at`.
fn window(at: usize, total: usize) -> (usize, usize) {
    let from = at.saturating_sub(ROWS / 2).min(total.saturating_sub(ROWS));
    (from, from.saturating_add(ROWS).min(total))
}

/// The tree's title, its keys, and what it says when it lists no row.
fn words(thread: &Thread, open: &Open, touch: bool) -> (String, &'static str, String) {
    match open.what {
        What::Session => {
            let none = match thread.entries.is_empty() {
                true => "No entries yet",
                false => "No entries match",
            };
            let help = match touch {
                true => "Tap an entry to go back to it",
                false => {
                    "Return goes back · ↑↓ move · ⌥↑↓ turns · Tab filter · type to search · Esc close"
                }
            };
            ("Session tree".to_owned(), help, none.to_owned())
        }
        What::Plan => {
            let help = match touch {
                true => "",
                false => "↑↓ move · type to filter · Esc close",
            };
            let (title, none) = match &thread.ledger {
                Some(Ledger::Read(read)) => {
                    (plan::summary(&read.plan), "No todos match".to_owned())
                }
                Some(Ledger::Refused(why)) => ("Plan tree".to_owned(), why.clone()),
                Some(Ledger::Asked) | None => {
                    ("Plan tree".to_owned(), "Reading the plan…".to_owned())
                }
            };
            (title, help, none)
        }
    }
}

/// The tree panel: a head, the search, a window of rows with the picked one filled, and a
/// line naming what the window leaves out.
pub(crate) fn view(tokens: &Tokens, key: &str, pane: PaneId, thread: &Thread, open: &Open) -> El {
    let (kept, at) = listed(thread, open);
    let (from, to) = window(at, kept.len());
    let touch = touch(tokens);
    let (title, help, none) = words(thread, open, touch);
    let head = row()
        .w_full()
        .gap(8.0)
        .child(
            text(title.clone())
                .key(format!("{key}.tree.title"))
                .font(BODY)
                .color(colour(tokens.fg))
                .truncate()
                .min_w(0.0),
        )
        .child(
            text(help)
                .font(META)
                .color(colour(tokens.faint))
                .truncate()
                .min_w(0.0)
                .grow(1.0),
        )
        .children(touch.then(|| {
            let owned = key.to_owned();
            press(tokens, format!("{key}.tree.close"), "Close")
                .on_press(move |win: &mut Win, tx: &mut Tx| close(win, tx, pane, &owned))
        }));
    let search = (!open.query.is_empty()).then(|| {
        let said = format!("Search: {}", open.query);
        text(said)
            .key(format!("{key}.tree.search"))
            .font(META)
            .color(colour(tokens.accent))
    });
    let rows = kept
        .iter()
        .enumerate()
        .skip(from)
        .take(to.saturating_sub(from));
    let rows = rows.map(|(n, line)| {
        let to = (open.what == What::Session).then(|| entry(thread, &line.id));
        drawn(tokens, key, pane, (line, n == at), to.flatten())
    });
    let none = kept.is_empty().then(|| {
        text(none)
            .key(format!("{key}.tree.none"))
            .font(META)
            .color(colour(tokens.faint))
    });
    // A window of a longer list says what it left out and how to reach it.
    let cut = (kept.len() > ROWS).then(|| {
        let said = format!(
            "[…] rows {}–{to} of {} · {} reach the rest",
            from + 1,
            kept.len(),
            if touch {
                "Up and Down"
            } else {
                "↑↓ PgUp PgDn"
            }
        );
        let said = text(said)
            .key(format!("{key}.tree.cut"))
            .font(META)
            .color(colour(tokens.faint));
        let step = |part: &str, words: &'static str, at: usize| {
            let id = kept.get(at).map(|line| line.id.clone());
            press(tokens, format!("{key}.tree.{part}"), words)
                .on_press(move |win: &mut Win| pick(win, pane, id.clone()))
        };
        let last = kept.len().saturating_sub(1);
        let steps = touch.then(|| {
            let up = step("up", "Up", at.saturating_sub(ROWS));
            [up, step("down", "Down", at.saturating_add(ROWS).min(last))]
        });
        let said = said.wrap().grow(1.0).min_w(0.0);
        let steps = steps.into_iter().flatten();
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(said)
            .children(steps)
    });
    let filter = (open.what == What::Session).then(|| open.filter.label());
    let filter = filter.flatten().map(|label| {
        text(label)
            .key(format!("{key}.tree.filter"))
            .font(META)
            .color(colour(tokens.dim))
    });
    let asks = (open.what == What::Plan)
        .then(|| thread.address().ok())
        .flatten();
    let asks = asks.map(|thread| {
        let run = Run::new(PLAN_READ).on(Target::Thing(thread));
        ask(format!("{key}.tree.ask"), Msg::Command(Route::Wire, run))
    });
    let owned = key.to_owned();
    col()
        .key(format!("{key}.tree"))
        .w_full()
        .py(4.0)
        .px(8.0)
        .gap(2.0)
        .radius(6.0)
        .fill(colour(tokens.raised))
        .focusable(true)
        .no_focus_ring()
        .label(title)
        .on_key(move |win: &mut Win, event: &KeyEvent, tx: &mut Tx| {
            keys(win, tx, pane, &owned, event)
        })
        .child(head)
        .children(search)
        .children(rows)
        .children(none)
        .children(cut)
        .children(filter)
        .children(asks)
}

fn pick(win: &mut Win, pane: PaneId, id: Option<String>) {
    chat_mut(win, pane, |chat| {
        if let Some(open) = &mut chat.tree {
            open.picked = id;
        }
    });
}

/// A word a finger can press.
fn press(tokens: &Tokens, key: String, words: &'static str) -> El {
    row()
        .key(key)
        .role("button")
        .label(words)
        .min_h(line_hit(tokens))
        .min_w(HIT.of(tokens))
        .center()
        .cursor(Cursor::Pointer)
        .child(text(words).font(META).color(colour(tokens.accent)))
}

/// One row: in by its depth, a connector under its parent, then its runs. A pointer's press picks
/// it and one on the picked row goes back `to` it; a finger's goes back at once.
fn drawn(
    tokens: &Tokens,
    key: &str,
    pane: PaneId,
    (line, picked): (&Line, bool),
    to: Option<Address>,
) -> El {
    let joint = (line.depth > 0).then(|| {
        let joint = if line.last { "└─ " } else { "├─ " };
        text(joint).font(META).color(colour(tokens.faint))
    });
    let said: String = line.cells.iter().map(|(words, _)| words.as_str()).collect();
    let cells = line.cells.iter().enumerate().map(|(n, (words, ink))| {
        let cell = text(words.clone()).font(META).color(colour(ink.of(tokens)));
        match n.saturating_add(1) == line.cells.len() {
            true => cell.truncate().min_w(0.0).grow(1.0),
            false => cell,
        }
    });
    let id = line.id.clone();
    let to = to.filter(|_| picked || touch(tokens));
    let owned = key.to_owned();
    let depth = u16::try_from(line.depth.saturating_sub(1)).unwrap_or(u16::MAX);
    let row = row();
    let row = if picked {
        row.fill(colour(tokens.selected))
    } else {
        row
    };
    row.key(format!("{key}.tree.row.{}", line.id))
        .w_full()
        .h(line_hit(tokens).max(18.0))
        .pl(f32::from(depth) * STEP)
        .center_y()
        .radius(4.0)
        .cursor(Cursor::Pointer)
        .label(said)
        .on_press(move |win: &mut Win, tx: &mut Tx| match &to {
            Some(to) => go(win, tx, pane, &owned, to.clone()),
            None => pick(win, pane, Some(id.clone())),
        })
        .children(joint)
        .children(cells)
}

/// A real server's thread after a rewind and a new prompt: two branches off one answer.
pub(super) const REWOUND: &str = include_str!("../../../../../fixtures/wire/session-tree.jsonl");
/// A real server's thread whose plan of five was made by `yi ask`, read with `_yi/plan`.
const PLANNED: &str = include_str!("../../../../../fixtures/wire/plan-tree.jsonl");

pub(crate) fn rewound(hub: &mut Hub) {
    let _ = yd_core::wire::replay::play(&mut hub.model, REWOUND);
    // The reader cleared the prompt the rewind put back in the box.
    for thread in hub.model.wire.threads.values_mut() {
        thread.prefill = None;
    }
}

pub(super) fn opened(hub: &mut Hub, what: What) {
    if let Some(chat) = hub
        .panes
        .get_mut::<super::Chat>(Some(yd_ui::pane::SCENE_PANE))
    {
        chat.tree = Some(Open {
            what,
            ..Open::default()
        });
    }
}

/// [`REWOUND`] with the tree open over the composer, on the leaf's newest entry.
pub(crate) fn scene(hub: &mut Hub) {
    rewound(hub);
    opened(hub, What::Session);
}

/// The planned thread alone: the recording up to its second thread, which has no plan.
pub(crate) fn planned(hub: &mut Hub) {
    let mine = PLANNED
        .lines()
        .take_while(|line| !line.contains("\"id\":5,"));
    let _ = yd_core::wire::replay::play(&mut hub.model, &mine.collect::<Vec<_>>().join("\n"));
}

/// [`PLANNED`] with the plan tree open, as the ledger read.
pub(crate) fn plan_scene(hub: &mut Hub) {
    planned(hub);
    opened(hub, What::Plan);
}
