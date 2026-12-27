//! The thread list: threads grouped by project, forks under their parent. A Mac's sidebar, a
//! narrow window's home and a wide window's column draw it; `base` names a project's branch.

pub(crate) mod order;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::Write;
use std::rc::Rc;

use rune::{Cursor, Cx, El, GrowthSpec, Icon, ScrollSpec, Tx, col, el, memo, row, text};
use yd_core::address::uri::Address;
use yd_core::command::table::{Run, Target};
use yd_core::ids::{Millis, ThreadId};
use yd_core::kind::Kind;
use yd_core::reduce::state::Wire;
use yd_core::reduce::step::commands::{NEW, PIN};
use yd_core::reduce::threads::{Status, Thread};
use yd_core::row::Dot;
use yd_core::tokens::{Rgba, Tokens};
use yd_ui::a11y;
use yd_ui::grid_view::view::{grid, narrow};
use yd_ui::kit::icons::{DOWN, glyph};
use yd_ui::kit::status::{dot_colour, thread_dot};
use yd_ui::line_icon;
use yd_ui::menu::command_box;
use yd_ui::menu::context::PIN_ICON;
use yd_ui::shown::{fresh, roots, show, thread as current};
use yd_ui::theme::look::{BODY, LABEL, META, colour, stamp};
use yd_ui::theme::scale::{
    DOT_HOLLOW, HIT, HOVER_QUIET, LINE_BRANCH, LINE_PICKED, RADIUS_CHIP, soft_edges,
};
use yd_ui::win::{Hub, Win};

pub static PLUS: Icon = line_icon!("plus", r#"<path d="M12 5v14M5 12h14"/>"#);
static SHUT: Icon = line_icon!("shut", r#"<path d="M9 6l6 6-6 6"/>"#);
/// Tree connectors, drawn in a box as wide as the gutter and cut at the row's height.
static STUB: Icon = Icon {
    name: "tree-stub",
    view: 22.0,
    body: r#"<path d="M10 16V22" fill="none" stroke="currentColor" stroke-width="1.2"/>"#,
};
static MID: Icon = Icon {
    name: "tree-mid",
    view: 34.0,
    body: r#"<path d="M10 0V22M10 0V7q0 4 4 4h7" fill="none" stroke="currentColor" stroke-width="1.2"/>"#,
};
static LAST: Icon = Icon {
    name: "tree-last",
    view: 34.0,
    body: r#"<path d="M10 0V7q0 4 4 4h7" fill="none" stroke="currentColor" stroke-width="1.2"/>"#,
};

/// A fork's mark on a phone, whose rows have no gutter.
static ELBOW: Icon = line_icon!("tree-elbow", r#"<path d="M8 4v7q0 4 4 4h7"/>"#);
/// The words a phone's list is searched by, by the name Rune keeps the field's edit under.
pub const FIND: &str = "narrow.find.input";
/// The most characters of a thread's last words its row draws.
const SAID: usize = 80;

/// Where a row sits in the tree, which picks its gutter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Place {
    Root,
    /// A root with children under it.
    Parent,
    /// A child with siblings after it.
    Mid,
    Last,
}

/// Each parent's threads, oldest activity first.
fn children(wire: &Wire) -> BTreeMap<&ThreadId, Vec<&Thread>> {
    let mut under: BTreeMap<&ThreadId, Vec<&Thread>> = BTreeMap::new();
    for thread in wire.threads.values() {
        if let Some(parent) = &thread.forked_from {
            under.entry(parent).or_default().push(thread);
        }
    }
    for threads in under.values_mut() {
        threads.sort_by_key(|thread| thread.last_activity);
    }
    under
}

fn ink(word: &str, tokens: &Tokens) -> Rgba {
    if word == "now" {
        tokens.need
    } else {
        tokens.faint
    }
}

/// One row of the tree as what it draws, so a row is built again only when its hash moves.
#[derive(Hash)]
enum Entry {
    Label {
        name: String,
        count: usize,
        base: Option<String>,
        folded: bool,
    },
    Thread(Item),
}

#[derive(Hash)]
struct Item {
    id: String,
    title: String,
    place: Place,
    dot: Dot,
    picked: bool,
    age: Option<String>,
    /// A phone's second line: [`under`].
    under: Option<String>,
    pinned: bool,
    hovered: bool,
    /// The list the row is in, `thread` or a group's slug, which keys its pin button.
    form: &'static str,
}

impl Item {
    fn of(hub: &Hub, picked: bool, at: (&Thread, Place), form: &'static str) -> Self {
        let (thread, place) = at;
        let then = thread.last_activity;
        let hovered = hub.panes.get::<Hovered>(None).and_then(|on| on.0.as_ref());
        let touch = HIT.of(&hub.model.tokens) > 0.0;
        let dot = match dot(&hub.model.wire, thread) {
            // A failure that was read asks nothing more of a phone's list.
            Dot::Fail if touch && thread.unseen() == 0 => Dot::Idle,
            dot => dot,
        };
        Self {
            id: thread.id.as_str().to_owned(),
            title: hub.model.wire.name(thread),
            place,
            dot,
            picked,
            age: (then != Millis(0)).then(|| hub.model.now.age(then)),
            under: touch.then(|| under(&hub.model.wire, thread, dot)).flatten(),
            pinned: thread.pinned.is_some(),
            hovered: hovered == Some(&thread.id),
            form,
        }
    }
}

/// What a phone's row says under the title of a thread that is not idle: how it stands, then what
/// it asks or its last words.
fn under(wire: &Wire, thread: &Thread, dot: Dot) -> Option<String> {
    let stands = match dot {
        Dot::Need | Dot::Ask => "Waiting for you",
        Dot::Work | Dot::Run => "Working",
        Dot::Fail => "Failed",
        Dot::Done => "Finished",
        Dot::Pause | Dot::Stop | Dot::Idle => return None,
    };
    let ask = wire.asks.iter().find(|ask| ask.thread == thread.id);
    let asked = ask.map(|ask| crate::chat::approval::about(thread, ask));
    let words = asked.or_else(|| thread.transcript.last_words());
    let words = words.map(|words| crate::chat::messages::line(&words, SAID));
    Some(match words.filter(|words| !words.is_empty()) {
        Some(words) => format!("{stands} · {words}"),
        None => stands.to_owned(),
    })
}

/// The thread the pointer rests on, whose row shows its pin button; a finger never sets it.
#[derive(Default)]
struct Hovered(Option<ThreadId>);

fn hover(win: &mut Win, id: &ThreadId, inside: bool) {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    if let Some(hovered) = hub.panes.get_mut::<Hovered>(None) {
        if inside {
            hovered.0 = Some(id.clone());
        } else if hovered.0.as_ref() == Some(id) {
            hovered.0 = None;
        }
    }
}

/// The pin at a row's right: always on a pinned row, on any row under the pointer; a press
/// pins or unpins as the row's menu does.
fn pin_button(tokens: &Tokens, item: &Item) -> Option<El> {
    if !item.pinned && !item.hovered {
        return None;
    }
    let target = thing(Kind::Thread, &item.id);
    let ink = if item.pinned {
        tokens.dim
    } else {
        tokens.faint
    };
    // A finger's theme makes the pin a finger's size, so unpinning never opens the row instead.
    let side = HIT.of(tokens).max(16.0);
    let button = el()
        .key(["shell.pin.", item.form, ".", &item.id].concat())
        .label(if item.pinned {
            "Unpin"
        } else {
            "Pin to the top"
        })
        .size(side, side)
        .center()
        .radius(RADIUS_CHIP.of(tokens))
        .cursor(Cursor::Pointer)
        .hover(colour(HOVER_QUIET.of(tokens)))
        .on_press(move |win: &mut Win, tx: &mut Tx| {
            let on = target.clone().unwrap_or_default();
            command_box::run(win, tx, Run::new(PIN).on(on));
        })
        .child(glyph(&PIN_ICON, 11.0, ink));
    Some(button.ml(3.0))
}

impl Entry {
    /// What a row is and whether it is two lines tall, which is all its height depends on.
    fn ident(&self) -> (bool, &str, bool) {
        match self {
            Entry::Label { name, .. } => (false, name, false),
            Entry::Thread(item) => (true, &item.id, item.under.is_some()),
        }
    }

    fn key(&self) -> String {
        match self {
            Entry::Label { name, .. } => ["shell.group.", name, ".sidebar-label"].concat(),
            Entry::Thread(item) => ["shell.thread.", &item.id, ".sidebar-row"].concat(),
        }
    }

    fn draw(&self, tokens: &Tokens) -> El {
        match self {
            Entry::Label {
                name,
                count,
                base,
                folded,
            } => folding(
                tokens,
                name,
                *folded,
                label(tokens, name, *count, base.as_deref()),
            ),
            Entry::Thread(item) => tree_row(tokens, item),
        }
    }
}

/// A thread row: picking it shows the thread in this window.
fn line(tokens: &Tokens, picked: bool, id: &str) -> El {
    let key = ["shell.thread.", id, ".sidebar-row"].concat();
    let id = ThreadId::new(id);
    let over = id.clone();
    let base = a11y::item(row(), tokens, picked)
        .key(key)
        .h(tokens.row)
        .w_full()
        .center_y()
        .radius(RADIUS_CHIP.of(tokens))
        .cursor(Cursor::Pointer)
        .hover(colour(HOVER_QUIET.of(tokens)))
        .on_hover_change(move |win: &mut Win, inside, _: &mut Tx| hover(win, &over, inside))
        .on_press(move |win: &mut Win| {
            show(win, id.clone());
            narrow::opened(win);
        });
    if picked {
        base.fill(colour(tokens.selected))
            .border_sides([0.0, 0.0, 0.0, 2.0], colour(LINE_PICKED.of(tokens)))
    } else {
        base
    }
}

/// How long ago the thread was active, in `words`.
fn age_text(tokens: &Tokens, words: &str) -> El {
    let age = text(words).font(META.features("'tnum' 1"));
    age.color(colour(ink(words, tokens)))
}

/// The gutter: connector lines, and the dot filled for need and done, a ring otherwise.
fn gutter(tokens: &Tokens, place: Place, state: Dot) -> El {
    let child = matches!(place, Place::Mid | Place::Last);
    let (width, centre, radius) = if child {
        (34.0, 25.0, 2.8)
    } else {
        (22.0, 10.0, 3.6)
    };
    let ink = dot_colour(tokens, state);
    let filled = matches!(state, Dot::Need | Dot::Done);
    let fill = if filled { ink } else { DOT_HOLLOW.of(tokens) };
    let mark = el()
        .absolute(centre - radius, tokens.row / 2.0 - radius)
        .size(radius * 2.0, radius * 2.0)
        .radius(radius)
        .fill(colour(fill))
        .border(1.5, colour(ink));
    let lines = match place {
        Place::Root => None,
        Place::Parent => Some(&STUB),
        Place::Mid => Some(&MID),
        Place::Last => Some(&LAST),
    };
    // Incident: the drawings are 22 points tall, and at a finger's 44 none met the next row's.
    // In a taller row they sit about its middle, and plain lines carry them to its edges.
    let drop = ((tokens.row - 22.0) / 2.0).max(0.0);
    let branch = LINE_BRANCH.of(tokens);
    let lines = lines.map(|drawing| glyph(drawing, width, branch).absolute(0.0, drop));
    let reach = |top: f32| el().absolute(9.4, top).size(1.2, drop).fill(colour(branch));
    let (over, under) = match place {
        _ if drop == 0.0 => (false, false),
        Place::Root => (false, false),
        Place::Parent => (false, true),
        Place::Mid => (true, true),
        Place::Last => (true, false),
    };
    el().w(width)
        .h(tokens.row)
        .clip_rounded(0.0)
        .children(lines)
        .children(over.then(|| reach(0.0)))
        .children(under.then(|| reach(drop + 22.0)))
        .child(mark)
}

/// A finger's row: the title over how the thread stands, its age, then a dot while it wants
/// something or has news. An idle thread's title says all there is; a fork sits in, under an elbow.
fn touch_row(tokens: &Tokens, item: &Item) -> El {
    let fork = matches!(item.place, Place::Mid | Place::Last);
    let waits = item.dot.needs_you();
    let (tall, ink) = match (item.under.is_some(), waits) {
        (true, true) => (tokens.row * 1.3, tokens.need),
        (true, false) => (tokens.row * 1.3, tokens.dim),
        (false, _) => (tokens.row, tokens.dim),
    };
    let title = text(item.title.as_str()).font(BODY).truncate();
    let under = item.under.as_deref().map(|said| {
        let said = text(said).font(META).color(colour(ink)).truncate();
        said.key(["shell.under.", item.form, ".", &item.id].concat())
    });
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(title.color(colour(tokens.fg)))
        .children(under);
    let news = item.dot != Dot::Idle;
    let mark = || {
        let key = ["shell.dot.", item.form, ".", &item.id].concat();
        thread_dot(tokens, item.dot, 7.0, false).key(key)
    };
    line(tokens, item.picked, &item.id)
        .h(tall)
        .pl(touch_lead(tokens))
        .pr(touch_lead(tokens))
        .gap(6.0)
        .children(fork.then(|| glyph(&ELBOW, 14.0, LINE_BRANCH.of(tokens))))
        .child(words)
        .children(pin_button(tokens, item))
        .children(item.age.as_deref().map(|age| age_text(tokens, age)))
        .children(news.then(mark))
}

/// Where a touch row's words start in the list, under the heading's.
fn touch_lead(tokens: &Tokens) -> f32 {
    tokens.gutter - 2.0
}

fn tree_row(tokens: &Tokens, item: &Item) -> El {
    if HIT.of(tokens) > 0.0 {
        return touch_row(tokens, item);
    }
    let ink = if item.picked { tokens.fg } else { tokens.dim };
    line(tokens, item.picked, &item.id)
        .pr(5.0)
        .child(gutter(tokens, item.place, item.dot))
        .child(
            text(item.title.as_str())
                .font(BODY)
                .color(colour(ink))
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(pin_button(tokens, item))
        .children(item.age.as_deref().map(|age| age_text(tokens, age).ml(5.0)))
}

/// A project's label row, with its root count and the branch its repository is based on.
fn label(tokens: &Tokens, name: &str, count: usize, base: Option<&str>) -> El {
    let noun = if count == 1 { "thread" } else { "threads" };
    let summary = match base {
        Some(base) => format!("{count} {noun} · {base}"),
        None => format!("{count} {noun}"),
    };
    row()
        .key(["shell.group.", name, ".sidebar-label"].concat())
        .h(tokens.row)
        .w_full()
        .pt(4.0)
        .px(match HIT.of(tokens) > 0.0 {
            true => touch_lead(tokens),
            false => 5.0,
        })
        .pb(1.0)
        .center_y()
        .child(
            text(name)
                .font(LABEL.tracking(0.21))
                .color(colour(tokens.faint))
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .child(text(summary).font(META).color(colour(tokens.faint)))
}

/// A project's `label`, which a press folds to the heading alone or opens; the list keeps the
/// fold in the settings file, so it holds across launches.
fn folding(tokens: &Tokens, name: &str, folded: bool, label: El) -> El {
    let (shape, does) = if folded {
        (&SHUT, "open")
    } else {
        (&DOWN, "fold")
    };
    let project = name.to_owned();
    label
        .role("button")
        .label(format!("{name}, {does}"))
        .cursor(Cursor::Pointer)
        .child(glyph(shape, 10.0, tokens.faint).ml(5.0))
        .on_press(move |win: &mut Win| fold(win, &project, !folded))
}

fn fold(win: &mut Win, project: &str, fold: bool) {
    use yd_core::settings::store::{FOLDED, SettingsMsg};
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let value = hub.model.settings.with_folded(project, fold);
    let key = yd_core::ids::SettingKey::new(FOLDED);
    let set = SettingsMsg::Set(key.clone(), Some(value));
    yd_core::msg::step(&mut hub.model, yd_core::msg::Msg::Settings(set));
    if let Err(why) = crate::settings::pane::file::keep(&mut hub, &key) {
        let _ = writeln!(
            std::io::stderr(),
            "yi-desktop: the fold was not kept: {why}"
        );
    }
}

fn new_row(tokens: &Tokens, place: Option<String>) -> El {
    row()
        .key("shell.new")
        .h(tokens.row)
        .w_full()
        .px(5.0)
        .gap(5.0)
        .center_y()
        .radius(RADIUS_CHIP.of(tokens))
        .cursor(Cursor::Pointer)
        .hover(colour(HOVER_QUIET.of(tokens)))
        .on_press(move |win: &mut Win, tx: &mut Tx| {
            let target = place.as_deref().and_then(|cwd| thing(Kind::Place, cwd));
            command_box::run(win, tx, Run::new(NEW).on(target.unwrap_or_default()));
        })
        .child(glyph(&PLUS, 10.0, tokens.faint))
        .child(text("New").font(LABEL).color(colour(tokens.dim)))
}

/// The Pinned group over the projects: Yi's pins in the order they were made, gone with the
/// last. A thread Yi no longer lists leaves the wire, and the group with it.
fn pinned(win: &Win, hub: &Hub, tokens: &Tokens) -> Vec<El> {
    let listed = hub.model.wire.listed();
    let pins: Vec<&Thread> = listed.into_iter().filter(|t| t.pinned.is_some()).collect();
    group(win, hub, tokens, "Pinned", "pinned", pins)
}

/// The Waits on you group: the threads the dot draws in the need colour, above the Pinned group.
fn waiting(win: &Win, hub: &Hub, tokens: &Tokens) -> Vec<El> {
    let wire = &hub.model.wire;
    let listed = wire.listed();
    let waits: Vec<&Thread> = listed
        .into_iter()
        .filter(|thread| dot(wire, thread).needs_you())
        .collect();
    group(win, hub, tokens, "Waits on you", "waits", waits)
}

/// A group heading and its rows, keyed `shell.<slug>.…`; no rows, no heading.
fn group(
    win: &Win,
    hub: &Hub,
    tokens: &Tokens,
    title: &str,
    slug: &'static str,
    threads: Vec<&Thread>,
) -> Vec<El> {
    if threads.is_empty() {
        return Vec::new();
    }
    let picked = current(hub, win.window).map(|thread| &thread.id);
    let head =
        label(tokens, title, threads.len(), None).key(["shell.", slug, ".sidebar-label"].concat());
    let rows = threads.into_iter().map(|thread| {
        let chosen = picked == Some(&thread.id);
        let item = Item::of(hub, chosen, (thread, Place::Root), slug);
        tree_row(tokens, &item)
            .key(["shell.", slug, ".", thread.id.as_str(), ".sidebar-row"].concat())
    });
    std::iter::once(head).chain(rows).collect()
}

fn tree(win: &Win, hub: &Hub, base: impl Fn(&str) -> Option<String>) -> Vec<Entry> {
    let wire = &hub.model.wire;
    let picked = current(hub, win.window).map(|thread| thread.id.clone());
    let mut roots = roots(wire);
    // The Pinned group holds the pins, so a project stays newest first, its pins in place.
    roots.sort_by_key(|thread| std::cmp::Reverse(thread.last_activity));
    let mut forks = children(wire);
    let folds = hub.model.settings.folded();
    let mut out = Vec::new();
    for name in order::painted(hub, win.window) {
        let members: Vec<&&Thread> = roots
            .iter()
            .filter(|thread| project(&thread.cwd) == name)
            .collect();
        let base = base(name);
        let count = members.len();
        let folded = folds.iter().any(|fold| fold == name);
        let name = name.to_owned();
        out.push(Entry::Label {
            name,
            count,
            base,
            folded,
        });
        for root in members.into_iter().filter(|_| !folded) {
            let under = forks.remove(&root.id).unwrap_or_default();
            let place = if under.is_empty() {
                Place::Root
            } else {
                Place::Parent
            };
            let chosen = |thread: &Thread| picked.as_ref() == Some(&thread.id);
            out.push(Entry::Thread(Item::of(
                hub,
                chosen(root),
                (root, place),
                "thread",
            )));
            let last = under.len().saturating_sub(1);
            for (index, child) in under.into_iter().enumerate() {
                let place = if index == last {
                    Place::Last
                } else {
                    Place::Mid
                };
                let item = Item::of(hub, chosen(child), (child, place), "thread");
                out.push(Entry::Thread(item));
            }
        }
    }
    out
}

/// The words the list is searched by, lower case, while a phone's search field holds any.
fn sought(win: &Win, hub: &Hub) -> Option<String> {
    narrow::of(hub, win.window).filter(|one| one.finding)?;
    let words = win.edits.get(&(None, FIND))?.text.trim().to_lowercase();
    (!words.is_empty()).then_some(words)
}

/// Every thread whose title or project holds each of `words`, the newest first, folds ignored.
/// One that is idle says its project under its title, which no heading does here.
fn found(win: &Win, hub: &Hub, words: &str) -> Vec<Entry> {
    let picked = current(hub, win.window).map(|thread| &thread.id);
    let mut threads: Vec<&Thread> = hub.model.wire.threads.values().collect();
    threads.sort_by_key(|thread| std::cmp::Reverse(thread.last_activity));
    let items = threads.into_iter().filter_map(|thread| {
        let project = project(&thread.cwd);
        let said = format!("{} {project}", hub.model.wire.name(thread)).to_lowercase();
        if !words.split_whitespace().all(|word| said.contains(word)) {
            return None;
        }
        let chosen = picked == Some(&thread.id);
        let mut item = Item::of(hub, chosen, (thread, Place::Root), "thread");
        item.under = item.under.or_else(|| Some(project.to_owned()));
        Some(Entry::Thread(item))
    });
    items.collect()
}

/// The list: Pinned over the projects, then New, each row `row` tall, in a scroll area. `base`
/// names the branch a project's repository is based on; with no git feed, pass `|_| None`.
pub fn view(win: &Win, hub: &Hub, row: f32, base: impl Fn(&str) -> Option<String>) -> El {
    let tokens = &Rc::new(Tokens {
        row,
        ..hub.model.tokens.clone()
    });
    let place = current(hub, win.window).map(|thread| thread.cwd.clone());
    let phone = narrow::of(hub, win.window).is_some();
    // Incident: 306 threads were built, laid out and drawn every view run, past half a frame.
    let sought = sought(win, hub);
    let entries = Rc::new(match &sought {
        Some(words) => found(win, hub, words),
        None => tree(win, hub, base),
    });
    let order: Vec<(bool, &str, bool)> = entries.iter().map(Entry::ident).collect();
    let (keyed, built, look) = (Rc::clone(&entries), Rc::clone(&entries), stamp(tokens));
    let drawn = Rc::clone(tokens);
    let rows = col()
        .key("shell.sidebar.rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            entries.len(),
            tokens.row,
            move |_: &Win, at| Cow::Owned(keyed.get(at).map(Entry::key).unwrap_or_default()),
            move |_: &Win, at| {
                let Some(entry) = built.get(at) else {
                    return el();
                };
                memo(entry.key(), (look, entry), || entry.draw(&drawn))
            },
        )
        .virtual_rows_version(&order)
        // Incident: a list drawn from one thread, then the host's, kept that thread at its top
        // and hid every newer thread and the project's heading above it, at launch on a phone.
        .no_scroll_anchor();
    let list = a11y::list(col(), "Threads").w_full().px(2.0).py(1.0);
    let list = match &sought {
        Some(_) if entries.is_empty() => list.child(
            text("No sessions match")
                .key("shell.none")
                .font(BODY)
                .color(colour(tokens.dim))
                .px(touch_lead(tokens))
                .py(8.0),
        ),
        Some(_) => list.child(rows),
        // A phone's message box, under the list, starts the next thread.
        None => list
            .children(order::refused(hub).map(|why| {
                text(why)
                    .key("shell.order-refused")
                    .role("button")
                    .font(LABEL)
                    .color(colour(tokens.need))
                    .wrap()
                    .min_h(HIT.of(tokens))
                    .px(touch_lead(tokens))
                    .py(6.0)
                    .on_press(order::heard)
            }))
            .children(waiting(win, hub, tokens))
            .children(pinned(win, hub, tokens))
            .child(rows)
            .children((!phone).then(|| new_row(tokens, place))),
    };
    let scroll = col()
        .key("shell.sidebar.scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(list);
    let scroll = soft_edges(tokens, scroll);
    // A narrow window draws the list again from nothing each time it comes back to it: the
    // list is put back where the reader left it, not at its top.
    let Some((at, back)) = narrow::of(hub, win.window).map(|one| one.list_at.clone()) else {
        return scroll;
    };
    let kept = Rc::clone(&at);
    scroll
        .on_scroll_offset(move |pos: rune::ScrollPos| {
            if matches!(
                pos.source,
                rune::ScrollSource::Direct | rune::ScrollSource::Momentum
            ) {
                kept.set(pos.offset[1]);
            }
        })
        .on_layout_tx(move |_: &mut Win, _, tx: &mut Tx| {
            if back.replace(false) {
                tx.scroll_to_y("shell.sidebar.scroll", at.get());
            }
        })
}

/// The thread list's width beside the grid, in a wide window.
pub const LIST_W: f32 = 280.0;

/// The wide window's body, drawn by the phone's root and the shell's iPad scene: the thread list a
/// finger's column wide, then the grid, or New chat in the grid's place as Desktop puts it.
pub fn beside(win: &Win, hub: &Hub, cx: &mut Cx<Win>, key: &str) -> El {
    let list =
        col()
            .key(key)
            .w(LIST_W)
            .h_full()
            .child(view(win, hub, hub.model.tokens.row, |_| None));
    let rest = col().grow(1.0).min_w(0.0).h_full();
    let rest = match fresh(hub, win.window) {
        true => rest.child(crate::new_chat::view::body(win, hub, cx)),
        false => rest.child(grid(win, hub, cx)),
    };
    row().w_full().h_full().child(list).child(rest)
}

pub fn thing(kind: Kind, id: &str) -> Option<Target> {
    Address::new(kind, id).ok().map(Target::Thing)
}

/// The project a thread belongs to: the last folder of where it runs.
pub fn project(cwd: &str) -> &str {
    cwd.rsplit('/').find(|part| !part.is_empty()).unwrap_or(cwd)
}

/// A thread's dot: a held approval needs you, a question asked without one is a ring.
pub(crate) fn dot(wire: &Wire, thread: &Thread) -> Dot {
    match wire.status(&thread.id) {
        Status::NeedsYou if wire.asks.iter().any(|ask| ask.thread == thread.id) => Dot::Need,
        Status::NeedsYou => Dot::Ask,
        Status::Working => Dot::Work,
        Status::Failed => Dot::Fail,
        Status::Done => Dot::Done,
        Status::Idle => Dot::Idle,
    }
}
