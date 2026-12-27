//! A window too narrow for the grid: a top row, the one pane it is filled with, and a bottom
//! bar of Chat, three panels, and All, which lists every panel by its name.

use rune::{
    Cursor, Cx, Drag, El, Icon, Phase, ScrollSpec, SwipeEdge, TextEdit, TextStyle, Tx, col, el,
    row, text, text_input,
};

use yd_core::command::table::Run;
use yd_core::grid::step::GridMsg;
use yd_core::ids::{PaneId, ThreadId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::NEW;
use yd_core::reduce::threads::Thread;
use yd_core::row::Dot;
use yd_core::tokens::{Rgba, Tokens};
use yd_ui::chrome::tabs::{X, icon_of};
use yd_ui::grid_view::picker;
use yd_ui::grid_view::view::narrow::{self, From, One, Screen};
use yd_ui::grid_view::view::{Act, act, bare, focused, show_pane, tabs_of};
use yd_ui::kit::icons::{DOWN, SEARCH, glyph};
use yd_ui::kit::status::thread_dot;
use yd_ui::line_icon;
use yd_ui::menu::command_box;
use yd_ui::pane::PaneCx;
use yd_ui::shown;
use yd_ui::states::status::{Status, Words, body};
use yd_ui::theme::look::{BODY, LABEL, META, TITLE, colour};
use yd_ui::theme::scale::{LINE_BAR, MEDIUM, PRESS, RADIUS_CARD, SEMIBOLD, SOFT, soft_edges, zoom};
use yd_ui::win::{Hub, Win, dispatch};

use crate::copy::empty::{SERVER, said};
use crate::{changes, has, thread_list};

static BACK: Icon = line_icon!("back", r#"<path d="M15 5l-7 7 7 7"/>"#);
static ALL: Icon = line_icon!(
    "all",
    r#"<path d="M5 5h5v5H5zM14 5h5v5h-5zM5 14h5v5H5zM14 14h5v5h-5z"/>"#
);

/// The key every part of the narrow view sits under.
pub const KEY: &str = "narrow";
/// The panels between Chat and All, in places that never move.
const SLOTS: [PaneKind; 3] = [PaneKind::Changes, PaneKind::Terminal, PaneKind::Web];
/// The bar's buttons: Chat, the slots, All.
const BUTTONS: f32 = (SLOTS.len() + 2) as f32;
/// A bar button's word: 10 points on the glass under a phone's zoom, as a tab bar's are.
const WORD: TextStyle = TextStyle::new(7.5, MEDIUM).lh(10.0);
/// Sessions the top row's switcher lists, the ones worked in last.
const RECENT: usize = 5;
/// How far in from an edge of the window a swipe between panels may start, and how far it
/// must travel to count, in the view's points.
pub const EDGE: f32 = 16.0;
pub const SWIPE: f32 = 40.0;

/// What one frame of the narrow view reads.
struct Look<'a> {
    hub: &'a Hub,
    tokens: &'a Tokens,
    window: WindowId,
    kept: One,
    thread: Option<&'a Thread>,
    /// The pane the window is filled with, and its kind.
    pane: Option<(PaneId, PaneKind)>,
    /// A page of the app's own is drawn in place of the pane.
    page: bool,
}

/// Whether `pane` is a child agent's conversation. A pane about a file is a panel like any other.
fn of_child(hub: &Hub, pane: PaneId) -> bool {
    let about = hub.model.grid.thing(pane);
    about.is_some_and(|thing| thing.kind() == Kind::Agent)
}

impl Look<'_> {
    /// Whether the pane drawn is a child agent's conversation.
    fn child(&self) -> bool {
        self.pane.is_some_and(|(pane, _)| of_child(self.hub, pane))
    }

    /// The kind of the pane drawn, on the pane screen.
    fn drawn(&self) -> Option<PaneKind> {
        let kind = self.pane.map(|(_, kind)| kind);
        kind.filter(|_| self.kept.screen == Screen::Pane)
    }

    /// Whether the top row names the session: everywhere but a child's conversation and a
    /// panel about the Mac or the app, which shows the same in every session.
    fn sessioned(&self) -> bool {
        let wide = self.drawn().is_some_and(PaneKind::wide);
        !wide && !(self.child() && self.drawn().is_some())
    }

    /// The panel the bar lights: the kind drawn, unless All or a child's conversation is up;
    /// on the session list or a page of the app's own, Chat.
    fn lit(&self) -> Option<PaneKind> {
        match self.kept.screen {
            Screen::Threads => Some(PaneKind::Chat),
            _ if self.page => Some(PaneKind::Chat),
            Screen::Pane if !self.child() => self.pane.map(|(_, kind)| kind),
            Screen::Pane | Screen::All => None,
        }
    }

    /// Whether a line parts the pane from the rows over and under it: a panel's, whose content
    /// runs to them. Chats and lists fade out there ([`soft_edges`]).
    fn edged(&self) -> bool {
        let soft = |kind| matches!(kind, PaneKind::Chat | PaneKind::Settings);
        !self.page && self.drawn().is_some_and(|kind| !soft(kind))
    }

    /// Whether `kind` has something new in this session that has not been drawn since, or the
    /// model pointed at a pane of it: the grid's own word, for all but what fills the window.
    fn news(&self, kind: PaneKind) -> bool {
        let grid = &self.hub.model.grid;
        let here = |pane: PaneId| grid.home_of(pane) == Some(self.window);
        let unseen =
            |pane: &yd_core::grid::windows::Pane| pane.kind == kind && pane.unseen && here(pane.id);
        let shown = grid.shows.get(&self.window).cloned();
        let news = grid.news.get(&(self.window, shown));
        let new = news.is_some_and(|kinds| kinds.contains(&kind)) || grid.panes.iter().any(unseen);
        new && has::filled(self.hub, self.window, kind)
    }

    fn dot(&self) -> Dot {
        let wire = &self.hub.model.wire;
        self.thread
            .map_or(Dot::Idle, |thread| thread_list::dot(wire, thread))
    }
}

/// Shows the panel of `kind`, which fills the window. With no
/// pane of the kind alone, a pane about one thing is it: a file's code, not a new empty viewer.
fn go(win: &mut Win, tx: &mut Tx, kind: PaneKind) {
    if kind == PaneKind::Chat {
        returned(win);
    } else {
        leaving(win);
    }
    // New chat is drawn over the narrow view: a panel pressed there leaves it to be seen.
    if kind != PaneKind::Chat {
        shown::leave(win);
    }
    let about = win.hub.try_borrow().ok().and_then(|hub| {
        let grid = &hub.model.grid;
        let listed = grid.listed(win.window);
        let mut panes = listed.iter().filter(|entry| entry.kind == kind);
        let plain = panes.clone().any(|entry| grid.thing(entry.pane).is_none());
        let about = panes.find(|entry| !of_child(&hub, entry.pane));
        about.map(|entry| entry.pane).filter(|_| !plain)
    });
    match about {
        Some(pane) => {
            dispatch(win, Msg::Grid(GridMsg::Front(pane)));
            act(win, tx, Act::Focus(pane));
        }
        None => {
            show_pane(win, tx, kind);
        }
    }
    screen(win, Screen::Pane);
    if kind == PaneKind::Terminal {
        let listed = win
            .hub
            .try_borrow()
            .map(|hub| hub.model.grid.listed(win.window));
        let terminals = listed
            .into_iter()
            .flatten()
            .filter(|e| e.kind == PaneKind::Terminal);
        for pane in terminals.map(|entry| entry.pane).collect::<Vec<_>>() {
            crate::terminal::pane::revive(win, pane);
        }
    }
}

/// The session whose chat `window` draws, none under All, the list or another panel.
fn read(hub: &Hub, window: WindowId) -> Option<ThreadId> {
    narrow::of(hub, window).filter(|one| one.screen == Screen::Pane)?;
    let front = hub.model.grid.kind(hub.model.grid.fills(window)?);
    let shown = shown::thread(hub, window).map(|thread| thread.id.clone());
    shown.filter(|_| front == Some(PaneKind::Chat))
}

/// Keeps which session's chat goes off the screen, if one does.
fn leaving(win: &mut Win) {
    let left = (win.hub.try_borrow().ok()).and_then(|hub| read(&hub, win.window));
    if left.is_some() {
        narrow::change(win, |one| one.left = left);
    }
}

/// The chat comes back: drawn from nothing it would open on its newest line, so it is put where
/// its reader left it, unless another session's took its place meanwhile.
fn returned(win: &mut Win) {
    let mut left = None;
    narrow::change(win, |one| left = one.left.take());
    let Some((hub, left)) = win.hub.try_borrow().ok().zip(left) else {
        return;
    };
    let same = shown::thread(&hub, win.window).is_some_and(|thread| thread.id == left);
    if same && read(&hub, win.window).is_none() {
        crate::chat::pane::rewind(&hub);
    }
}

fn screen(win: &mut Win, to: Screen) {
    if to == Screen::All {
        leaving(win);
    }
    narrow::change(win, |one| {
        // The list is drawn again from nothing: its first layout puts it where it was.
        if to == Screen::Threads && one.screen != Screen::Threads {
            one.list_at.1.set(true);
        }
        (one.screen, one.switching) = (to, false);
    });
}

/// Fills the window with the panel of `kind`, whose back is what it was opened `from`.
pub(crate) fn open(win: &mut Win, tx: &mut Tx, kind: PaneKind, from: From) {
    go(win, tx, kind);
    narrow::change(win, |one| one.from = from);
}

/// Brings `kind` to the front as a press on its bar button does, for a button inside a panel.
pub fn show(win: &mut Win, tx: &mut Tx, kind: PaneKind) {
    tab(win, tx, kind);
}

/// A bar tab: a top level, with no back.
fn tab(win: &mut Win, tx: &mut Tx, kind: PaneKind) {
    open(win, tx, kind, From::Bar);
}

/// Where a screen's back goes: its fixed parent, as an iPhone's does, never where the reader
/// was before. Tabs are not moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Up {
    /// A chat's: the session list.
    List,
    /// A panel opened from All.
    All,
    /// A child agent's conversation: its parent's chat. An answer's trace: the chat it is in.
    Chat,
    /// An open Settings group: its list.
    Group,
}

/// The parent of what `window` shows; none for a top level: the list, All and the bar's tabs.
fn parent(hub: &Hub, window: WindowId) -> Option<Up> {
    if crate::settings::pane::open_group(hub, window).is_some() {
        return Some(Up::Group);
    }
    let one = narrow::of(hub, window)?;
    let grid = &hub.model.grid;
    let pane = grid.fills(window).filter(|_| one.screen == Screen::Pane)?;
    match grid.kind(pane)? {
        PaneKind::Chat if of_child(hub, pane) => Some(Up::Chat),
        PaneKind::Chat => Some(Up::List),
        _ => match one.from {
            From::Bar => None,
            From::All => Some(Up::All),
            From::Chat => Some(Up::Chat),
        },
    }
}

/// Goes to the parent of what the window shows, if it has one.
fn back(win: &mut Win, tx: &mut Tx) {
    let up = win
        .hub
        .try_borrow()
        .ok()
        .and_then(|hub| parent(&hub, win.window));
    match up {
        Some(Up::Group) => {
            crate::settings::pane::close_group(win);
        }
        Some(Up::List) => screen(win, Screen::Threads),
        Some(Up::All) => screen(win, Screen::All),
        Some(Up::Chat) => go(win, tx, PaneKind::Chat),
        None => {}
    }
}

/// The dot a button or a tile carries: 5 points, in `ink`.
fn mark(key: String, ink: Rgba) -> El {
    el().key(key).size(4.0, 4.0).radius(2.0).fill(colour(ink))
}

/// One button of the bar, keyed by `slug`, the bar tall. `dot` is the ink of its dot.
fn bar_button(
    look: &Look<'_>,
    named: (&str, &str),
    icon: &'static Icon,
    lit: bool,
    dot: Option<Rgba>,
) -> El {
    let tokens = look.tokens;
    let ink = if lit { tokens.fg } else { tokens.faint };
    let (slug, name) = named;
    let key = format!("{KEY}.bar.{slug}");
    let state = if lit { ", shown" } else { "" };
    let news = if dot.is_some() { ", something new" } else { "" };
    let drawing = el()
        .child(glyph(icon, 15.0, ink))
        .children(dot.map(|ink| mark(format!("{key}.dot"), ink).absolute(13.0, -1.0)));
    col()
        .key(key)
        .role("tab")
        .label(format!("{name}{state}{news}"))
        .w_frac(1.0 / BUTTONS)
        .min_w(0.0)
        .h_full()
        .center()
        .gap(2.0)
        .cursor(Cursor::Pointer)
        .press(colour(PRESS.of(tokens)))
        .child(drawing)
        .child(text(name).font(WORD).color(colour(ink)).truncate())
}

/// The bar: Chat, Changes, Terminal, Browser and All, a fifth of it each, as an iOS tab bar is.
fn bar(look: &Look<'_>, under: f32) -> El {
    let tokens = look.tokens;
    let lit = look.lit();
    let waits = matches!(look.dot(), Dot::Need | Dot::Ask) && lit != Some(PaneKind::Chat);
    let chat = bar_button(
        look,
        (PaneKind::Chat.slug(), PaneKind::Chat.title()),
        icon_of(PaneKind::Chat),
        lit == Some(PaneKind::Chat),
        waits.then_some(tokens.need),
    )
    .on_press(|win: &mut Win, tx: &mut Tx| tab(win, tx, PaneKind::Chat));
    let middle = SLOTS.map(|kind| {
        let dot = look.news(kind).then_some(tokens.accent);
        bar_button(
            look,
            (kind.slug(), kind.title()),
            icon_of(kind),
            lit == Some(kind),
            dot,
        )
        .on_press(move |win: &mut Win, tx: &mut Tx| tab(win, tx, kind))
    });
    // All carries a dot for news the bar has no button for.
    let outside = |kind: &&PaneKind| !SLOTS.contains(*kind) && **kind != PaneKind::Chat;
    let news = PaneKind::ALL
        .iter()
        .filter(outside)
        .any(|kind| look.news(*kind));
    let on_all = look.kept.screen == Screen::All;
    let dot = (news && !on_all).then_some(tokens.accent);
    let all = bar_button(look, ("all", "All"), &ALL, on_all, dot).on_press(|win: &mut Win| {
        shown::leave(win);
        screen(win, Screen::All);
    });
    let bar = col()
        .key(format!("{KEY}.bar"))
        .role("tablist")
        .label("Panels")
        .w_full()
        .pb(under)
        .child(
            row()
                .w_full()
                .h(tokens.bar)
                .child(chat)
                .children(middle)
                .child(all),
        );
    match look.edged() {
        true => bar.border_sides([1.0, 0.0, 0.0, 0.0], colour(LINE_BAR.of(tokens))),
        false => bar,
    }
}

/// The bar, or while the keyboard is up only the room the keyboard takes: an iOS tab bar goes
/// under typing rather than ride on the keyboard.
fn foot(look: &Look<'_>, under: f32, typing: bool) -> El {
    if typing {
        return el().w_full().h(under);
    }
    bar(look, under)
}

/// What the top row calls the screen: the session, the child agent whose chat is drawn, or a
/// panel about the Mac or the app.
fn title(look: &Look<'_>) -> String {
    if let Some(kind) = look.drawn().filter(|kind| kind.wide()) {
        return kind.title().to_owned();
    }
    let own = look.thread.map(|thread| look.hub.model.wire.name(thread));
    let child = look
        .pane
        .filter(|_| look.child() && look.kept.screen == Screen::Pane);
    let named = child.and_then(|(pane, kind)| {
        let context = PaneCx {
            hub: look.hub,
            pane,
            focused: false,
            edits: None,
        };
        tabs_of(&context, kind)
            .active()
            .map(|tab| tab.title.clone())
    });
    named.or(own).unwrap_or_else(|| "Yi".to_owned())
}

/// The session's state in a word, for the right of the top row. Idle says nothing.
fn state(dot: Dot) -> &'static str {
    match dot {
        Dot::Need | Dot::Ask => "Waits on you",
        Dot::Work | Dot::Run => "Working",
        Dot::Fail => "Failed",
        Dot::Done => "Done",
        Dot::Pause | Dot::Stop => "Stopped",
        Dot::Idle => "",
    }
}

/// The top row: back to the screen's parent where it has one ([`parent`]), what is shown, and
/// the session's state.
fn top(look: &Look<'_>) -> El {
    let tokens = look.tokens;
    let up = parent(look.hub, look.window);
    let does = match up {
        Some(Up::List) => "All sessions",
        Some(Up::All) => "Back to All",
        Some(Up::Chat) => "Back to the chat",
        Some(Up::Group) | None => "All settings",
    };
    let back = up.map(|_| {
        row()
            .key(format!("{KEY}.back"))
            .role("button")
            .label(does)
            .size(tokens.row, tokens.row)
            .center()
            .cursor(Cursor::Pointer)
            .press(colour(PRESS.of(tokens)))
            .child(glyph(&BACK, 14.0, tokens.dim))
            .on_press(self::back)
    });
    let dot = look.dot();
    let said = state(dot);
    let ink = if matches!(dot, Dot::Need | Dot::Ask) {
        tokens.need
    } else {
        tokens.dim
    };
    let standing = row()
        .key(format!("{KEY}.state"))
        .gap(5.0)
        .center_y()
        .child(thread_dot(tokens, dot, 6.0, false))
        .children((!said.is_empty()).then(|| text(said).font(META).color(colour(ink))));
    // A top level has no back: its name starts where the list's heading does.
    let lead = if back.is_none() {
        tokens.gutter + 4.0
    } else {
        0.0
    };
    let top = row()
        .key(format!("{KEY}.top"))
        .w_full()
        .h(tokens.row)
        .pl(lead)
        .pr(tokens.gutter + 4.0)
        .gap(2.0)
        .center_y()
        .children(back)
        .child(named_row(look))
        .child(standing);
    match look.edged() {
        true => top.border_sides([0.0, 0.0, 1.0, 0.0], colour(LINE_BAR.of(tokens))),
        false => top,
    }
}

/// The top row's name; where it names the session, the way to switch to another.
fn named_row(look: &Look<'_>) -> El {
    let tokens = look.tokens;
    let title = title(look);
    let words = text(title.clone())
        .key(format!("{KEY}.title"))
        .font(TITLE)
        .color(colour(tokens.fg))
        .truncate()
        .shrink()
        .min_w(0.0);
    let held = row().grow(1.0).min_w(0.0).h(tokens.row).gap(4.0).center_y();
    let held = held.child(words);
    if !look.sessioned() {
        return held;
    }
    let open = look.kept.switching;
    held.key(format!("{KEY}.session"))
        .role("button")
        .label(format!("{title}, switch session"))
        .cursor(Cursor::Pointer)
        .child(glyph(&DOWN, 12.0, tokens.dim))
        .on_press(move |win: &mut Win| narrow::change(win, |one| one.switching = !open))
}

/// The sessions worked in last, under the top row: a press shows one in place, and the panel
/// drawn follows it, as a session's panels follow the session a window shows on a Mac.
fn switcher(look: &Look<'_>) -> Option<El> {
    if !look.kept.switching || !look.sessioned() {
        return None;
    }
    let tokens = look.tokens;
    let wire = &look.hub.model.wire;
    let mut roots = shown::roots(wire);
    roots.sort_by_key(|thread| std::cmp::Reverse(thread.last_activity));
    let follow = look.drawn().filter(|_| !look.child());
    let rows = roots.iter().take(RECENT).map(|thread| {
        let id = thread.id.clone();
        let here = look.thread.is_some_and(|shown| shown.id == id);
        let ink = if here { tokens.fg } else { tokens.dim };
        row()
            .key(format!("{KEY}.sessions.{}", id.as_str()))
            .role("button")
            .label(wire.name(thread))
            .w_full()
            .h(tokens.row)
            .px(tokens.gutter + 4.0)
            .gap(8.0)
            .center_y()
            .cursor(Cursor::Pointer)
            .press(colour(PRESS.of(tokens)))
            .child(thread_dot(
                tokens,
                thread_list::dot(wire, thread),
                6.0,
                false,
            ))
            .child(
                text(wire.name(thread))
                    .font(BODY)
                    .color(colour(ink))
                    .truncate(),
            )
            .on_press(move |win: &mut Win, tx: &mut Tx| {
                shown::show(win, id.clone());
                // The grid hears of the session now, not at the next poll, so the panel
                // opened next is the new session's and not the old one's, still docked.
                has::tell(win, tx);
                match follow {
                    Some(kind) => go(win, tx, kind),
                    None => screen(win, Screen::Pane),
                }
            })
    });
    let every = row()
        .key(format!("{KEY}.sessions.all"))
        .role("button")
        .label("All sessions")
        .w_full()
        .h(tokens.row)
        .px(tokens.gutter + 4.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .press(colour(PRESS.of(tokens)))
        .child(
            text(format!("All {} sessions", roots.len()))
                .font(META)
                .color(colour(tokens.dim)),
        )
        .on_press(|win: &mut Win| screen(win, Screen::Threads));
    let list = col()
        .key(format!("{KEY}.sessions"))
        .w_full()
        .children(rows)
        .child(every);
    Some(list.border_sides([0.0, 0.0, 1.0, 0.0], colour(LINE_BAR.of(tokens))))
}

/// The line of a tile whose panel only the Mac app fills, while it does not.
pub const MAC_APP: &str = "Open Yi on your Mac";

/// Such a panel opened all the same: its own body would wait for ever for what nothing sends.
const ELSEWHERE: Words = Words {
    empty: said(MAC_APP, "The Mac app fills this panel.", None),
    ..SERVER
};

/// A panel: its name, one live line, and a dot while it is news.
fn tile(look: &Look<'_>, kind: PaneKind) -> El {
    let tokens = look.tokens;
    // Only a far client, which names what its host serves, has a Mac app to open.
    let far = look.hub.model.wire.served.is_some();
    let lacked = has::lacks(look.hub, kind).filter(|_| far);
    let line = match (lacked, has::failed(look.hub, look.window, kind)) {
        (Some(_), _) => Some(MAC_APP.to_owned()),
        (None, true) => Some("not available".to_owned()),
        (None, false) => has::line(look.hub, look.window, kind),
    };
    let news = look.news(kind);
    let key = format!("{KEY}.all.{}", kind.slug());
    let said = line.as_deref().unwrap_or_default();
    let new = if news { ", something new" } else { "" };
    let head = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(glyph(icon_of(kind), 13.0, tokens.dim))
        .child(
            text(kind.title())
                .font(TextStyle {
                    weight: SEMIBOLD,
                    ..BODY
                })
                .color(colour(tokens.fg))
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(news.then(|| mark(format!("{key}.dot"), tokens.accent)));
    col()
        .key(key)
        .role("button")
        .label(format!("{}, {said}{new}", kind.title()))
        .w_full()
        .min_h(tokens.row * 1.5)
        .px(9.0)
        .py(8.0)
        .gap(3.0)
        .justify_center()
        .radius(RADIUS_CARD.of(tokens))
        .fill(colour(SOFT.of(tokens)))
        .cursor(Cursor::Pointer)
        .press(colour(PRESS.of(tokens)))
        .child(head)
        .children(line.map(|line| {
            text(line)
                .font(LABEL)
                .color(colour(tokens.dim))
                .truncate()
                .min_w(0.0)
        }))
        .on_press(move |win: &mut Win, tx: &mut Tx| open(win, tx, kind, From::All))
}

/// Items two to a line, the last line padded so every item is half the width.
fn pairs(items: Vec<El>, gap: f32) -> Vec<El> {
    let mut lines = Vec::new();
    let mut items = items.into_iter();
    while let Some(first) = items.next() {
        let cell = |item: Option<El>| el().grow(1.0).w(0.0).min_w(0.0).children(item);
        let second = items.next();
        lines.push(
            row()
                .w_full()
                .gap(gap)
                .child(cell(Some(first)))
                .child(cell(second)),
        );
    }
    lines
}

/// All: every kind of panel by its own name, one grid of tiles under `note`, which scrolls with
/// them. A panel only the Mac app fills says so in its own line.
fn all(look: &Look<'_>, note: Option<El>) -> El {
    let tokens = look.tokens;
    // Panels with something in them first, then the empty ones, then the Mac app's.
    let far = look.hub.model.wire.served.is_some();
    let mut kinds = PaneKind::ALL.to_vec();
    // A kind no command shows, Remote desktop, is no tile either.
    kinds.retain(|kind| picker::show(*kind).is_some());
    kinds.sort_by_key(|kind| match has::shows(look.hub, look.window, *kind) {
        true => 0,
        false if has::lacks(look.hub, *kind).is_none() || !far => 1,
        false => 2,
    });
    let tiles = kinds.into_iter().map(|kind| tile(look, kind)).collect();
    let list = col()
        .w_full()
        .px(tokens.gutter + 4.0)
        .py(10.0)
        .gap(8.0)
        .child(new_chat(tokens))
        .children(pairs(tiles, 8.0));
    let page = col()
        .key(format!("{KEY}.all"))
        .role("list")
        .label("All panels")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(note)
        .child(list);
    soft_edges(tokens, page)
}

/// Opens New chat, as the list's New row does: the window's app says where.
fn compose(win: &mut Win, tx: &mut Tx) {
    command_box::run(win, tx, Run::new(NEW));
}

/// New chat as All's first tile: the page, with what waits on you under its box.
fn new_chat(tokens: &Tokens) -> El {
    row()
        .key(format!("{KEY}.all.new"))
        .role("button")
        .label("New chat")
        .w_full()
        .h(tokens.row)
        .px(9.0)
        .gap(7.0)
        .center_y()
        .radius(RADIUS_CARD.of(tokens))
        .fill(colour(SOFT.of(tokens)))
        .cursor(Cursor::Pointer)
        .press(colour(PRESS.of(tokens)))
        .child(glyph(&thread_list::PLUS, 14.0, tokens.fg))
        .child(text("New chat").font(BODY).color(colour(tokens.fg)))
        .on_press(compose)
}

/// Opens the list's search field with the keyboard up, or closes it and empties it.
fn find(win: &mut Win, tx: &mut Tx) {
    let mut open = false;
    narrow::change(win, |one| {
        one.finding = !one.finding;
        open = one.finding;
    });
    win.edits.remove(&(None, thread_list::FIND));
    if open {
        tx.focus_when_shown(thread_list::FIND, false);
    } else {
        tx.blur();
    }
}

/// The field the list is searched in, under its heading.
fn field(win: &Win, tokens: &Tokens) -> El {
    let blank = TextEdit::new("");
    let edit = win.edits.get(&(None, thread_list::FIND));
    let words = text_input(edit.unwrap_or(&blank), BODY)
        .key(thread_list::FIND)
        .single_line()
        .label("Search sessions")
        .placeholder("Search sessions", colour(tokens.faint))
        .grow(1.0)
        .min_w(0.0)
        .py(((tokens.row - BODY.line_height) / 2.0).max(0.0))
        .color(colour(tokens.fg))
        .caret(colour(tokens.accent), yd_ui::a11y::selection(tokens))
        .on_edit(|win: &mut Win| win.edits.entry((None, thread_list::FIND)).or_default());
    let held = row()
        .w_full()
        .h(tokens.row)
        .px(10.0)
        .gap(7.0)
        .center_y()
        .radius(tokens.row / 2.0)
        .fill(colour(SOFT.of(tokens)))
        .child(glyph(&SEARCH, 13.0, tokens.faint))
        .child(words);
    row().w_full().px(8.0).pb(4.0).child(held)
}

/// The thread list, the narrow window's home: a heading with its search, every session, and
/// the box the next chat is typed in. While the list is searched the box makes room.
fn threads(win: &Win, look: &Look<'_>, cx: &mut Cx<Win>, host: Option<El>) -> El {
    let tokens = look.tokens;
    let finding = look.kept.finding;
    let (shape, does) = match finding {
        true => (&X, "Close the search"),
        false => (&SEARCH, "Search sessions"),
    };
    let search = row()
        .key(format!("{KEY}.find"))
        .role("button")
        .label(does)
        .size(tokens.row, tokens.row)
        .center()
        .cursor(Cursor::Pointer)
        .press(colour(PRESS.of(tokens)))
        .child(glyph(shape, 15.0, tokens.dim))
        .on_press(find);
    let heading = row()
        .key(format!("{KEY}.threads"))
        .w_full()
        .h(tokens.row)
        .pl(tokens.gutter + 4.0)
        .center_y()
        .justify_between()
        .child(text("Sessions").font(TITLE).color(colour(tokens.fg)))
        .child(row().center_y().child(search).children(host));
    let list = thread_list::view(win, look.hub, tokens.row, |_| None);
    let list = col().w_full().grow(1.0).min_h(0.0).px(4.0).child(list);
    let page = col().w_full().grow(1.0).min_h(0.0).child(heading);
    match finding {
        true => page.child(field(win, tokens)).child(list),
        false => page
            .child(list)
            .child(crate::new_chat::view::dock(win, look.hub, cx)),
    }
}

/// The bar's panels in order, for a swipe: Chat, the three between, All.
fn order() -> Vec<Option<PaneKind>> {
    let slots = SLOTS.into_iter().map(Some);
    let chat = std::iter::once(Some(PaneKind::Chat));
    chat.chain(slots).chain(std::iter::once(None)).collect()
}

/// A swipe in from an edge goes to the bar's next panel on that side; All is the last, and
/// before Chat is the thread list. From a child agent's conversation, back is its parent's.
fn swipe(
    win: &mut Win,
    drag: &mut Drag,
    tx: &mut Tx,
    order: &[Option<PaneKind>],
    at: Option<usize>,
    back: bool,
) {
    let far = if back {
        drag.dx >= SWIPE
    } else {
        drag.dx <= -SWIPE
    };
    if drag.phase != Phase::Up || drag.cancelled() || !far {
        return;
    }
    // A swipe in from the left does what the back arrow does, and nothing where there is none.
    if back {
        return self::back(win, tx);
    }
    match at
        .and_then(|at| at.checked_add(1))
        .and_then(|next| order.get(next))
    {
        Some(Some(kind)) => tab(win, tx, *kind),
        Some(None) => screen(win, Screen::All),
        None => {}
    }
}

/// The narrow window: every point is the view's, zoomed so its body text is the size a
/// phone's tokens ask for. `win` must be narrow ([`narrow::set`]) for a press to change it.
pub fn view(win: &Win, hub: &Hub, cx: &mut Cx<Win>) -> El {
    noted(win, hub, cx, None, None)
}

/// [`view`] with `note`, a line of the host app's own, under the top row or over the list, and
/// `host`, the host app's item at the right end of the top row or the list's heading.
pub fn noted(win: &Win, hub: &Hub, cx: &mut Cx<Win>, note: Option<El>, host: Option<El>) -> El {
    shell(win, hub, cx, note, host, None)
}

/// [`noted`] with `page`, a screen of the host app's own with its own top row, drawn over the
/// bar in place of the pane: the bar is under every screen of a narrow window.
pub fn shell(
    win: &Win,
    hub: &Hub,
    cx: &mut Cx<Win>,
    note: Option<El>,
    host: Option<El>,
    page: Option<El>,
) -> El {
    let tokens = &hub.model.tokens;
    let k = zoom(tokens);
    cx.zoom(k);
    let kept = narrow::of(hub, win.window).cloned().unwrap_or_default();
    // The host's insets are the window's points; a scene poses its own for a picture.
    let (safe, keyboard) = kept.insets.unwrap_or((cx.safe_area(), cx.keyboard_inset()));
    let [over, _, under, _] = safe.map(|inset| inset / k);
    let typing = keyboard > 0.0;
    let under = under.max(keyboard / k);
    let room = cx.window_height() - over - under;
    let grid = &hub.model.grid;
    let pane = grid.fills(win.window).or_else(|| focused(hub, win.window));
    let pane = pane.and_then(|pane| Some((pane, grid.kind(pane)?)));
    let look = Look {
        hub,
        tokens,
        window: win.window,
        thread: shown::thread(hub, win.window),
        kept,
        pane,
        page: page.is_some(),
    };
    // The window less its system bars and keyboard: what a pop-up menu is kept inside.
    let safe =
        el().key(yd_ui::menu::popup::SAFE)
            .pin(Some(0.0), Some(over), Some(0.0), Some(under));
    let root = col().key(KEY).w_full().h_full().pt(over).child(safe);
    if let Some(page) = page {
        let page = col().w_full().grow(1.0).min_h(0.0).child(page);
        return root.child(page).child(foot(&look, under, typing));
    }
    if look.kept.screen == Screen::Threads {
        let list = threads(win, &look, cx, host);
        return root
            .children(note)
            .child(list)
            .child(foot(&look, under, typing));
    }
    // A page is told its size before one opens, so Web draws itself, with a page or without.
    let waits = |kind| {
        kind != PaneKind::Web
            && has::lacks(hub, kind).is_some()
            && !has::shows(hub, win.window, kind)
    };
    // Incident: the note pinned over All clipped the first tiles as the list scrolled under it.
    let (filled, note) = match (look.kept.screen, pane) {
        (Screen::Pane, Some((pane, kind))) if waits(kind) => {
            let pane = PaneCx {
                hub,
                pane,
                focused: true,
                edits: None,
            };
            (body(&pane, kind, &Status::Empty, &ELSEWHERE), note)
        }
        (Screen::Pane, Some((pane, kind))) => (bare(win, hub, cx, pane, kind), note),
        _ => (all(&look, note), None),
    };
    let commit = match (look.kept.screen, pane) {
        (Screen::Pane, Some((pane, PaneKind::Changes))) => {
            changes::pane::foot::sheet(win, hub, pane, (under, room))
        }
        _ => Vec::new(),
    };
    let order = order();
    let at = match look.kept.screen {
        Screen::All => order.len().checked_sub(1),
        _ => order
            .iter()
            .position(|kind| kind.is_some() && *kind == look.lit()),
    };
    let (left, right) = (order.clone(), order);
    // Invariant: Rune widens an edge's band by the host's inset in the window's points; the
    // band is the view's, so what the zoom would have taken off the inset comes off here.
    let [_, inset_right, _, inset_left] = cx.safe_area();
    let band = |inset: f32| (EDGE + inset / k - inset).max(0.0);
    root.on_edge_drag(
        SwipeEdge::Left,
        band(inset_left),
        move |win: &mut Win, drag: &mut Drag, tx: &mut Tx| {
            swipe(win, drag, tx, &left, at, true);
        },
    )
    .on_edge_drag(
        SwipeEdge::Right,
        band(inset_right),
        move |win: &mut Win, drag: &mut Drag, tx: &mut Tx| {
            swipe(win, drag, tx, &right, at, false);
        },
    )
    .child(top(&look).children(host))
    .children(switcher(&look))
    .children(note)
    .child(col().w_full().grow(1.0).min_h(0.0).child(filled))
    .child(foot(&look, under, typing))
    .children(commit)
}
