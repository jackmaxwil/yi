//! The session tree over the composer: every entry of the thread, branches a rewind left
//! included, as the terminal's `/tree` lists it. Esc twice in an empty box opens it.

use std::time::{Duration, Instant};

use rune::{Cursor, El, Key, KeyEvent, Tx, col, row, text};
use yd_core::ids::{EntryId, PaneId};
use yd_core::reduce::threads::Thread;
use yd_core::reduce::threads::tree::{Filter, Role, Row, shown, start};
use yd_core::tokens::Tokens;
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::win::{Hub, Win};

use super::chat_mut;

/// Rows drawn at once, around the picked one.
const ROWS: usize = 12;
/// Rows PgUp and PgDn move, as the terminal's tree moves.
const PAGE: usize = 8;
/// The terminal's window for the second Esc that opens the tree.
const TWICE: Duration = Duration::from_millis(500);
/// Points a branch sits in from its parent.
const STEP: f32 = 12.0;
const HELP: &str = "↑↓ move · ⌥↑↓ turns · Tab filter · type to search · Esc close";

/// The open tree: the row picked, the search typed, and which rows the filter keeps. A
/// picked row is held by its entry, so the tree keeps it as entries arrive.
#[derive(Debug, Clone, Default)]
pub struct Open {
    pub picked: Option<EntryId>,
    pub query: String,
    pub filter: Filter,
}

/// Opens the tree over the pane's composer and gives it the keyboard.
pub(crate) fn open(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str) {
    chat_mut(win, pane, |chat| chat.tree = Some(Open::default()));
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
fn listed(thread: &Thread, open: &Open) -> (Vec<Row>, usize) {
    let rows = thread.entries.rows();
    let kept: Vec<Row> = shown(&rows, open.filter, &open.query)
        .into_iter()
        .cloned()
        .collect();
    let picked = open
        .picked
        .clone()
        .or_else(|| start(&kept.iter().collect::<Vec<_>>()));
    let at = kept.iter().position(|row| Some(&row.id) == picked.as_ref());
    (kept, at.unwrap_or(0))
}

/// The keys the open tree takes, as the terminal's: moves, turns, pages, the filter, a search.
fn keys(win: &mut Win, tx: &mut Tx, pane: PaneId, key: &str, event: &KeyEvent) -> bool {
    if event.mods.cmd || event.mods.ctrl {
        return false;
    }
    if event.key == Key::Escape {
        close(win, tx, pane, key);
        return true;
    }
    let Some(mut open) = held(win, pane) else {
        return false;
    };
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
    let id = |at: usize| kept.get(at).map(|row| row.id.clone());
    let last = kept.len().saturating_sub(1);
    let turn = |forward: bool| {
        let mut steps = (0..at).rev().collect::<Vec<_>>();
        if forward {
            steps = (at.saturating_add(1)..kept.len()).collect();
        }
        let user = steps
            .into_iter()
            .find(|n| kept.get(*n).is_some_and(|r| r.role == Role::User));
        user.and_then(id)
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
        // Invariant: Return picks nothing yet; rewinding to the picked entry is #2726's.
        Key::Enter => return true,
        Key::Tab | Key::Backspace | Key::Text(_) => {
            match &event.key {
                Key::Tab => open.filter = open.filter.next(),
                Key::Backspace => {
                    open.query.pop();
                }
                Key::Text(typed) if !alt => open.query.push_str(typed),
                _ => return false,
            }
            // Incident: in the terminal a search that hid the picked row drew the first as
            // picked while Return acted on the hidden one; the first shown is picked here.
            let (now, _) = rows(&hub, &open);
            let still = now.iter().any(|row| Some(&row.id) == open.picked.as_ref());
            (!still)
                .then(|| now.first().map(|row| row.id.clone()))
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

/// The tree panel: a head, the search, a window of rows with the picked one filled, and a
/// line naming what the window leaves out.
pub(crate) fn view(tokens: &Tokens, key: &str, pane: PaneId, thread: &Thread, open: &Open) -> El {
    let (kept, at) = listed(thread, open);
    let (from, to) = window(at, kept.len());
    let head = row()
        .w_full()
        .gap(8.0)
        .child(text("Session tree").font(BODY).color(colour(tokens.fg)))
        .child(
            text(HELP)
                .font(META)
                .color(colour(tokens.faint))
                .truncate()
                .min_w(0.0),
        );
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
    let rows = rows.map(|(n, row)| line(tokens, key, pane, row, n == at));
    let none = kept.is_empty().then(|| {
        let said = if thread.entries.is_empty() {
            "No entries yet"
        } else {
            "No entries match"
        };
        text(said).font(META).color(colour(tokens.faint))
    });
    // A window of a longer list says what it left out and how to reach it.
    let cut = (kept.len() > ROWS).then(|| {
        let said = format!(
            "[…] rows {}–{to} of {} · ↑↓ PgUp PgDn reach the rest",
            from + 1,
            kept.len()
        );
        text(said)
            .key(format!("{key}.tree.cut"))
            .font(META)
            .color(colour(tokens.faint))
    });
    let filter = open.filter.label().map(|label| {
        text(label)
            .key(format!("{key}.tree.filter"))
            .font(META)
            .color(colour(tokens.dim))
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
        .label("Session tree")
        .on_key(move |win: &mut Win, event: &KeyEvent, tx: &mut Tx| {
            keys(win, tx, pane, &owned, event)
        })
        .child(head)
        .children(search)
        .children(rows)
        .children(none)
        .children(cut)
        .children(filter)
}

/// One entry's row: in by its depth, a connector under a fork, a dot on the leaf's branch,
/// who spoke, and the words. A press picks it.
fn line(tokens: &Tokens, key: &str, pane: PaneId, entry: &Row, picked: bool) -> El {
    let ink = match entry.role {
        Role::User => tokens.accent,
        Role::Assistant => tokens.ok,
        Role::Tool | Role::Custom | Role::Compaction => tokens.faint,
    };
    let joint = (entry.depth > 0).then(|| {
        let joint = if entry.last { "└─ " } else { "├─ " };
        text(joint).font(META).color(colour(tokens.faint))
    });
    let dot = entry
        .on_path
        .then(|| text("● ").font(META).color(colour(tokens.accent)));
    let lead = entry.role.lead();
    let words = format!("{lead}{}", entry.words);
    let id = entry.id.clone();
    let depth = u16::try_from(entry.depth.saturating_sub(1)).unwrap_or(u16::MAX);
    let row = row();
    let row = if picked {
        row.fill(colour(tokens.selected))
    } else {
        row
    };
    row.key(format!("{key}.tree.row.{}", entry.id.as_str()))
        .w_full()
        .h(18.0)
        .pl(f32::from(depth) * STEP)
        .center_y()
        .radius(4.0)
        .cursor(Cursor::Pointer)
        .label(words.clone())
        .on_press(move |win: &mut Win| {
            chat_mut(win, pane, |chat| {
                if let Some(open) = &mut chat.tree {
                    open.picked = Some(id.clone());
                }
            });
        })
        .children(joint)
        .children(dot)
        .child(text(lead).font(META).color(colour(ink)))
        .child(
            text(entry.words.clone())
                .font(META)
                .color(colour(tokens.fg))
                .truncate()
                .min_w(0.0)
                .grow(1.0),
        )
}

/// A real server's thread after a rewind and a new prompt: two branches off one answer.
const REWOUND: &str = include_str!("../../../../../fixtures/wire/session-tree.jsonl");

pub(crate) fn rewound(hub: &mut Hub) {
    let _ = yd_core::wire::replay::play(&mut hub.model, REWOUND);
}

/// [`REWOUND`] with the tree open over the composer, on the leaf's newest entry.
pub(crate) fn scene(hub: &mut Hub) {
    rewound(hub);
    if let Some(chat) = hub
        .panes
        .get_mut::<super::Chat>(Some(yd_ui::pane::SCENE_PANE))
    {
        chat.tree = Some(Open::default());
    }
}
