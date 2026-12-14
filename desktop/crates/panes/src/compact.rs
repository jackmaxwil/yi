//! A window too narrow for the grid: a top row, the one pane it is filled with, and a bottom
//! bar of Chat, the panels opened most lately, and All, which lists every panel by its name.

use rune::{
    Cursor, Cx, Drag, El, Icon, Phase, ScrollSpec, SwipeEdge, TextStyle, Tx, col, el, row, text,
};
use std::io::Write;

use yd_core::command::table::Run;
use yd_core::grid::step::GridMsg;
use yd_core::ids::{PaneId, SettingKey, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::NEW;
use yd_core::reduce::threads::Thread;
use yd_core::row::Dot;
use yd_core::settings::store::SettingsMsg;
use yd_core::settings::store::bar::{BAR, Bar, PINNED, SLOTS};
use yd_core::tokens::{Rgba, Tokens};
use yd_ui::chrome::tabs::icon_of;
use yd_ui::grid_view::view::narrow::{self, One, Screen};
use yd_ui::grid_view::view::{Act, act, bare, focused, show_pane, tabs_of};
use yd_ui::kit::icons::{DOWN, glyph};
use yd_ui::kit::label::section;
use yd_ui::kit::status::thread_dot;
use yd_ui::line_icon;
use yd_ui::menu::command_box;
use yd_ui::pane::PaneCx;
use yd_ui::shown;
use yd_ui::theme::look::{BODY, LABEL, META, TITLE, colour};
use yd_ui::theme::scale::{
    HOVER_QUIET, LINE_BAR, MEDIUM, PRESS, RADIUS_CARD, SEMIBOLD, SOFT, zoom,
};
use yd_ui::win::{Hub, Win, dispatch};

use crate::{has, thread_list};

static BACK: Icon = line_icon!("back", r#"<path d="M15 5l-7 7 7 7"/>"#);
static ALL: Icon = line_icon!(
    "all",
    r#"<path d="M5 5h5v5H5zM14 5h5v5h-5zM5 14h5v5H5zM14 14h5v5h-5z"/>"#
);

/// The key every part of the narrow view sits under.
pub const KEY: &str = "narrow";
/// Buttons a full bar holds: Chat, the slots, All.
const SLOTS_SHOWN: f32 = (SLOTS + 2) as f32;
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

/// Whether All lets a panel be opened here: it has something to show, or it needs nothing a
/// host must send. A panel the host does not offer never takes a slot of the bar.
fn offered(hub: &Hub, window: WindowId, kind: PaneKind) -> bool {
    has::shows(hub, window, kind) || has::lacks(hub, kind).is_none()
}

/// Keeps `kind` among the bar's panels, in the app's settings file. A window whose app declares
/// no bar draws the defaults.
fn record(win: &Win, kind: PaneKind) {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let rows = &hub.model.settings.rows;
    if !rows.iter().any(|row| row.key.as_str() == BAR) {
        return;
    }
    let mut bar = Bar::read(&hub.model.settings);
    bar.used(kind);
    let key = SettingKey::new(BAR);
    let set = SettingsMsg::Set(key.clone(), Some(bar.value()));
    yd_core::msg::step(&mut hub.model, Msg::Settings(set));
    if let Err(why) = crate::settings::pane::file::keep(&mut hub, &key) {
        let _ = writeln!(std::io::stderr(), "yi-phone: the bar was not kept: {why}");
    }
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

    /// The panels between Chat and All the bar holds and this host offers, left to right.
    fn slots(&self) -> Vec<PaneKind> {
        let held = Bar::read(&self.hub.model.settings).kinds();
        let kept = |kind: &PaneKind| PINNED.contains(kind) || offered(self.hub, self.window, *kind);
        held.into_iter().flatten().filter(kept).collect()
    }

    /// Whether a pane of `kind` in this window has not been drawn since it arrived or was
    /// pointed at: the grid's own word, which a filled window keeps for all but its fill.
    fn news(&self, kind: PaneKind) -> bool {
        let grid = &self.hub.model.grid;
        let here = |pane: PaneId| grid.home_of(pane) == Some(self.window);
        let unseen =
            |pane: &yd_core::grid::windows::Pane| pane.kind == kind && pane.unseen && here(pane.id);
        grid.panes.iter().any(unseen) && has::filled(self.hub, self.window, kind)
    }

    fn dot(&self) -> Dot {
        let wire = &self.hub.model.wire;
        self.thread
            .map_or(Dot::Idle, |thread| thread_list::dot(wire, thread))
    }
}

/// Shows the panel of `kind`, which fills the window and takes its place in the bar. With no
/// pane of the kind alone, a pane about one thing is it: a file's code, not a new empty viewer.
fn go(win: &mut Win, tx: &mut Tx, kind: PaneKind) {
    // New chat is drawn over the narrow view: a panel pressed there leaves it to be seen.
    if kind != PaneKind::Chat {
        shown::leave(win);
    }
    record(win, kind);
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

fn screen(win: &mut Win, to: Screen) {
    narrow::change(win, |one| {
        // The list is drawn again from nothing: its first layout puts it where it was.
        if to == Screen::Threads && one.screen != Screen::Threads {
            one.list_at.1.set(true);
        }
        (one.screen, one.switching) = (to, false);
    });
}

/// A panel picked from All, which is then its back.
fn from_all(win: &mut Win, tx: &mut Tx, kind: PaneKind) {
    go(win, tx, kind);
    narrow::change(win, |one| one.from_all = true);
}

/// A bar tab: a top level, with no back.
fn tab(win: &mut Win, tx: &mut Tx, kind: PaneKind) {
    go(win, tx, kind);
    narrow::change(win, |one| one.from_all = false);
}

/// Where a screen's back goes: its fixed parent, as an iPhone's does, never where the reader
/// was before. Tabs are not moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Up {
    /// A chat's: the session list.
    List,
    /// A panel opened from All.
    All,
    /// A child agent's conversation: its parent's chat.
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
        _ if one.from_all => Some(Up::All),
        _ => None,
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
        .w_frac(1.0 / SLOTS_SHOWN)
        .min_w(0.0)
        .h_full()
        .center()
        .gap(2.0)
        .cursor(Cursor::Pointer)
        .press(colour(PRESS.of(tokens)))
        .child(drawing)
        .child(text(name).font(WORD).color(colour(ink)).truncate())
}

/// The bar: Chat, the panels opened most lately that this host offers, All. Each button is a
/// fifth of the bar and the row is centred, as an iOS tab bar is: fewer panels, fewer buttons.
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
    .on_press_tx(|win: &mut Win, tx: &mut Tx| tab(win, tx, PaneKind::Chat));
    let slots = look.slots();
    let middle = slots.iter().map(|kind| {
        let kind = *kind;
        let dot = look.news(kind).then_some(tokens.accent);
        bar_button(
            look,
            (kind.slug(), kind.title()),
            icon_of(kind),
            lit == Some(kind),
            dot,
        )
        .on_press_tx(move |win: &mut Win, tx: &mut Tx| tab(win, tx, kind))
    });
    // All carries a dot for news the bar has no button for.
    let outside = |kind: &&PaneKind| !slots.contains(*kind) && **kind != PaneKind::Chat;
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
    col()
        .key(format!("{KEY}.bar"))
        .role("tablist")
        .label("Panels")
        .w_full()
        .pb(under)
        .border_sides([1.0, 0.0, 0.0, 0.0], colour(LINE_BAR.of(tokens)))
        .child(
            row()
                .w_full()
                .h(tokens.bar)
                .justify_center()
                .child(chat)
                .children(middle)
                .child(all),
        )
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
            .on_press_tx(self::back)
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
    row()
        .key(format!("{KEY}.top"))
        .w_full()
        .h(tokens.row)
        .pl(lead)
        .pr(tokens.gutter + 4.0)
        .gap(2.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], colour(LINE_BAR.of(tokens)))
        .children(back)
        .child(named_row(look))
        .child(standing)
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
            .on_press_tx(move |win: &mut Win, tx: &mut Tx| {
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

/// A panel with something to show: its name, one live line, and a dot while it is news.
fn tile(look: &Look<'_>, kind: PaneKind) -> El {
    let tokens = look.tokens;
    let line = match has::failed(look.hub, look.window, kind) {
        true => Some("not available".to_owned()),
        false => has::line(look.hub, look.window, kind),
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
        .on_press_tx(move |win: &mut Win, tx: &mut Tx| from_all(win, tx, kind))
}

/// A panel with nothing to show: its name, dimmer. One a far client lacks is not pressed: it
/// would open an empty pane.
fn quiet(look: &Look<'_>, kind: PaneKind, opens: bool) -> El {
    let tokens = look.tokens;
    let ink = if opens { tokens.dim } else { tokens.faint };
    let item = row()
        .key(format!("{KEY}.all.{}", kind.slug()))
        .w_full()
        .h(tokens.row)
        .px(9.0)
        .gap(7.0)
        .center_y()
        .radius(RADIUS_CARD.of(tokens))
        .child(glyph(icon_of(kind), 12.0, tokens.faint))
        .child(
            text(kind.title())
                .font(LABEL)
                .color(colour(ink))
                .truncate()
                .min_w(0.0),
        );
    if !opens {
        return item.label(format!("{}, not on this device yet", kind.title()));
    }
    item.role("button")
        .label(format!("{}, nothing to show yet", kind.title()))
        .cursor(Cursor::Pointer)
        .hover(colour(HOVER_QUIET.of(tokens)))
        .press(colour(PRESS.of(tokens)))
        .on_press_tx(move |win: &mut Win, tx: &mut Tx| from_all(win, tx, kind))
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

/// All: every kind of panel by its own name. Those with something to show are tiles; the rest
/// sit under "Nothing to show yet", the ones a far client lacks last, each group with its reason.
fn all(look: &Look<'_>) -> El {
    let tokens = look.tokens;
    let (live, rest): (Vec<PaneKind>, Vec<PaneKind>) = PaneKind::ALL
        .iter()
        .partition(|kind| has::shows(look.hub, look.window, **kind));
    let tiles = pairs(live.iter().map(|kind| tile(look, *kind)).collect(), 8.0);
    let fresh = new_chat(tokens, format!("{KEY}.all.new"), Some("New chat"));
    let fresh = fresh
        .w_full()
        .justify_start()
        .px(9.0)
        .fill(colour(SOFT.of(tokens)));
    let mut list = col()
        .w_full()
        .px(tokens.gutter + 4.0)
        .py(10.0)
        .gap(8.0)
        .child(fresh)
        .children(tiles);
    let empty: Vec<El> = rest
        .iter()
        .filter(|kind| has::lacks(look.hub, **kind).is_none())
        .map(|kind| quiet(look, *kind, true))
        .collect();
    if !rest.is_empty() {
        let heading = section(tokens, "Nothing to show yet", None, None);
        list = list.child(heading.key(format!("{KEY}.all.nothing")).px(5.0).mt(6.0));
    }
    list = list.children(pairs(empty, 8.0));
    for reason in has::LACKS {
        let lacking = rest
            .iter()
            .filter(|kind| has::lacks(look.hub, **kind) == Some(reason));
        let items: Vec<El> = lacking.map(|kind| quiet(look, *kind, false)).collect();
        if items.is_empty() {
            continue;
        }
        let why = text(reason)
            .font(META)
            .color(colour(tokens.faint))
            .px(9.0)
            .mt(8.0);
        list = list.child(why).children(pairs(items, 8.0));
    }
    col()
        .key(format!("{KEY}.all"))
        .role("list")
        .label("All panels")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(list)
}

/// Opens New chat, as the list's New row does: the window's app says where.
fn compose(win: &mut Win, tx: &mut Tx) {
    command_box::run(win, tx, Run::new(NEW));
}

/// New chat as a button a row tall, keyed `key`: a plus, and `words` when there are any.
fn new_chat(tokens: &Tokens, key: String, words: Option<&str>) -> El {
    let ink = if words.is_some() {
        tokens.fg
    } else {
        tokens.dim
    };
    row()
        .key(key)
        .role("button")
        .label("New chat")
        .min_w(tokens.row)
        .h(tokens.row)
        .gap(7.0)
        .center()
        .radius(RADIUS_CARD.of(tokens))
        .cursor(Cursor::Pointer)
        .press(colour(PRESS.of(tokens)))
        .child(glyph(&thread_list::PLUS, 14.0, ink))
        .children(words.map(|words| text(words).font(BODY).color(colour(ink))))
        .on_press_tx(compose)
}

/// The thread list, the narrow window's home: a heading with New chat, then every session.
fn threads(win: &Win, look: &Look<'_>) -> El {
    let tokens = look.tokens;
    let heading = row()
        .key(format!("{KEY}.threads"))
        .w_full()
        .h(tokens.row)
        .pl(tokens.gutter + 4.0)
        .center_y()
        .justify_between()
        .border_sides([0.0, 0.0, 1.0, 0.0], colour(LINE_BAR.of(tokens)))
        .child(text("Sessions").font(TITLE).color(colour(tokens.fg)))
        .child(new_chat(tokens, format!("{KEY}.threads.new"), None));
    col().w_full().grow(1.0).min_h(0.0).child(heading).child(
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(4.0)
            .child(thread_list::view(win, look.hub, tokens.row, |_| None)),
    )
}

/// The bar's panels in order, for a swipe: Chat, the slots that hold one, All.
fn order(look: &Look<'_>) -> Vec<Option<PaneKind>> {
    let slots = look.slots().into_iter().map(Some);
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
    noted(win, hub, cx, None)
}

/// [`view`] with `note`, a line of the host app's own, under the top row or over the list.
pub fn noted(win: &Win, hub: &Hub, cx: &mut Cx<Win>, note: Option<El>) -> El {
    shell(win, hub, cx, note, None)
}

/// [`noted`] with `page`, a screen of the host app's own with its own top row, drawn over the
/// bar in place of the pane: the bar is under every screen of a narrow window.
pub fn shell(win: &Win, hub: &Hub, cx: &mut Cx<Win>, note: Option<El>, page: Option<El>) -> El {
    let tokens = &hub.model.tokens;
    let k = zoom(tokens);
    cx.zoom(k);
    let kept = narrow::of(hub, win.window).cloned().unwrap_or_default();
    // The host's insets are the window's points; a scene poses its own for a picture.
    let (safe, keyboard) = kept.insets.unwrap_or((cx.safe_area(), cx.keyboard_inset()));
    let [over, _, under, _] = safe.map(|inset| inset / k);
    let typing = keyboard > 0.0;
    let under = under.max(keyboard / k);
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
        let list = threads(win, &look);
        return root
            .children(note)
            .child(list)
            .child(foot(&look, under, typing));
    }
    let body = match (look.kept.screen, pane) {
        (Screen::Pane, Some((pane, kind))) => bare(win, hub, cx, pane, kind),
        _ => all(&look),
    };
    let order = order(&look);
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
    .child(top(&look))
    .children(switcher(&look))
    .children(note)
    .child(col().w_full().grow(1.0).min_h(0.0).child(body))
    .child(foot(&look, under, typing))
}
