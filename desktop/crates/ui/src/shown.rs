//! The thread each window shows: picked in the sidebar, read by every pane of the window,
//! and kept open on the wire and on disk for as long as it shows.

use std::collections::{BTreeMap, BTreeSet};

use rune::TextEdit;
use std::path::PathBuf;

use yd_core::address::uri::Address;
use yd_core::command::table::{Route, Run, Target};
use yd_core::feed::{CHANGES, FILES, FeedEvent, OPEN_FILES, SourceCmd};
use yd_core::grid::step::{GridMsg, step};
use yd_core::grid::windows::Windows;
use yd_core::ids::{FeedId, PaneId, RowId, ThreadId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::langs::LangMsg;
use yd_core::reduce::pointed::handoff;
use yd_core::reduce::state::{Link, Wire};
use yd_core::reduce::step::commands::{CLOSE, OPEN};
use yd_core::reduce::threads::{Thread, listed_order};
use yd_core::row::{Rows, Value};
use yd_core::wire::frame::Refusal;
use yd_core::wire::request::RequestId;

use crate::grid_view::view::narrow;
use crate::pane::SCENE_PANE;
use crate::term::view::state::Shells;
use crate::win::{Hub, Win, dispatch, field};

/// The composer's field in a pane: New chat puts refused words back into it.
pub const DRAFT: &str = "draft";

/// The words being written in one pane, as last changed: kept in the hub so they travel
/// with the pane. The window that edits them holds the field itself (`Win.edits`).
#[derive(Clone, Default)]
pub struct Draft(pub TextEdit);

/// A window's view of a thread as the wire and the sources last heard of it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Open {
    thread: Option<ThreadId>,
    /// The folder the `fs` and `git` sources were pointed at.
    folder: String,
}

/// The first words of a New chat on their way to the server as the request `ticket`: a refusal
/// puts them back in `pane`'s field, also once the window shows something else.
#[derive(Debug)]
struct Sent {
    window: WindowId,
    ticket: RequestId,
    pane: PaneId,
    words: String,
}

/// Why New chat did not start a thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// No folder was known to start it in: said until one is.
    NoFolder,
    /// Incident: nothing is asked of a far host that is away, so the words sent to it were gone.
    Away,
    /// What the server said.
    Said(String),
}

/// Each window's pick and what it has open. It lives in the hub (`hub.panes`, under no
/// pane) so every pane reads it and a scene can set it.
#[derive(Debug, Default)]
pub struct Shown {
    picked: BTreeMap<WindowId, ThreadId>,
    open: BTreeMap<WindowId, Open>,
    /// The windows that show New chat in place of a thread, each with the request that carries
    /// its first words once they are sent: the thread born of that one shows.
    fresh: BTreeMap<WindowId, Option<RequestId>>,
    sent: Vec<Sent>,
    /// The folder each window's New chat was pointed at, while it shows.
    chosen: BTreeMap<WindowId, String>,
    /// Why New chat did not start a thread, until New chat changes.
    refused: BTreeMap<WindowId, Refused>,
    /// The checkout git named for a thread the server never said worked in one. Kept, since
    /// the git source drops its rows each time it is pointed at another folder.
    lanes: BTreeMap<ThreadId, String>,
    /// Threads whose Files, Changes and Code panes were asked to show the project folder.
    project: BTreeSet<ThreadId>,
    /// The thread (none for New chat) whose shells each window's Terminal panes hold now.
    owner: BTreeMap<WindowId, Option<ThreadId>>,
    /// Invariant: the shells of every other thread a pane has seen, running; one thread's
    /// shells are here or in the pane, never both.
    parked: BTreeMap<(PaneId, Option<ThreadId>), Shells>,
    /// The windows no one can see: hidden, minimised, or covered whole.
    unseen: BTreeSet<WindowId>,
}

/// The sources told no one sees them: one that starts later is told so before its first ask.
#[derive(Debug, Default)]
pub struct Resting(BTreeSet<FeedId>);

impl Resting {
    /// Notes what `ask` says of `feed`; true when it starts no source: word to rest, and word
    /// to wake what rested, are nothing to a source that does not run.
    pub fn note(&mut self, feed: FeedId, ask: &SourceCmd) -> bool {
        match ask {
            SourceCmd::Seen(false) => {
                self.0.insert(feed);
                true
            }
            SourceCmd::Seen(true) => self.0.remove(&feed),
            _ => false,
        }
    }

    pub fn has(&self, feed: FeedId) -> bool {
        self.0.contains(&feed)
    }
}

/// Notes whether this window is on screen. Its poll says so, which Rune runs at each change.
pub fn look(win: &mut Win, visible: bool) {
    crate::kept::turn();
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    if let Some(shown) = hub.panes.get_mut::<Shown>(None) {
        match visible {
            true => shown.unseen.remove(&win.window),
            false => shown.unseen.insert(win.window),
        };
    }
}

/// Whether someone can see `window`.
pub fn seen(hub: &Hub, window: WindowId) -> bool {
    let shown = hub.panes.get::<Shown>(None);
    shown.is_none_or(|shown| !shown.unseen.contains(&window))
}

/// Whether someone can see `pane`: a window on screen draws it, and no other fills that one.
pub fn in_sight(hub: &Hub, pane: PaneId) -> bool {
    let grid = &hub.model.grid;
    let Some(at) = grid.window_of(pane) else {
        return pane == SCENE_PANE;
    };
    let one = narrow::of(hub, at);
    seen(hub, at)
        && grid.fills(at).is_none_or(|full| full == pane)
        && one.is_none_or(|one| one.screen == narrow::Screen::Pane)
}

/// Whether someone can see a pane of `kind`.
pub fn sees(hub: &Hub, kind: PaneKind) -> bool {
    let mut panes = hub.model.grid.panes.iter();
    panes.any(|pane| pane.kind == kind && in_sight(hub, pane.id))
}

/// Whether `window` shows New chat: it was asked for, or the server's thread list came and
/// had no thread in it. Before the first list, no thread known is not yet no thread at all.
pub fn fresh(hub: &Hub, window: WindowId) -> bool {
    let wire = &hub.model.wire;
    let none = matches!(wire.link, Link::Up { .. }) && wire.listed && wire.threads.is_empty();
    asked(hub, window) || none
}

/// Whether New chat was asked for in `window`, not only shown for want of a thread.
pub fn asked(hub: &Hub, window: WindowId) -> bool {
    let shown = hub.panes.get::<Shown>(None);
    shown.is_some_and(|shown| shown.fresh.contains_key(&window))
}

/// Shows New chat in this window, waiting for `to` if that is given, or leaves it; whether it
/// showed before.
fn set_fresh(win: &mut Win, to: Option<Option<RequestId>>) -> bool {
    let window = win.window;
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return false;
    };
    let Some(shown) = hub.panes.get_mut::<Shown>(None) else {
        return false;
    };
    let was = match to {
        Some(fresh) => shown.fresh.insert(window, fresh).is_some(),
        None => {
            shown.chosen.remove(&window);
            shown.fresh.remove(&window).is_some()
        }
    };
    // Words refused while something else showed are told of once New chat shows again.
    if was {
        shown.refused.remove(&window);
    }
    was
}

/// Shows New chat in this window: what `thread.new` with no words does.
pub fn start(win: &mut Win) {
    set_fresh(win, Some(None));
}

/// Shows New chat in `window` before any window runs, as a scene sets it.
pub fn start_in(hub: &mut Hub, window: WindowId) {
    if let Some(shown) = hub.panes.get_mut::<Shown>(None) {
        shown.fresh.insert(window, None);
    }
}

/// Shows New chat in this window, its thread to start in `folder`.
pub fn choose(win: &mut Win, folder: String) {
    start(win);
    hand_over(win, None);
    restart_shells(win, Some(&folder));
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(shown) = hub.panes.get_mut::<Shown>(None)
    {
        shown.chosen.insert(win.window, folder);
    }
}

/// Whether New chat can start nothing in `folder` now; it says why, and its words stay.
pub fn stuck(win: &mut Win, folder: &str) -> bool {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return true;
    };
    let why = match (folder, hub.model.wire.offline()) {
        ("", _) => Refused::NoFolder,
        (_, true) => Refused::Away,
        (_, false) => return false,
    };
    if let Some(shown) = hub.panes.get_mut::<Shown>(None) {
        // The words were for this folder, whichever project the host names newest.
        if why == Refused::Away {
            shown.chosen.insert(win.window, folder.to_owned());
        }
        shown.refused.insert(win.window, why);
    }
    true
}

/// What New chat in `window` says of the send that did nothing, if one did not.
pub fn refusal(hub: &Hub, window: WindowId) -> Option<&Refused> {
    let shown = hub.panes.get::<Shown>(None)?;
    shown.refused.get(&window)
}

/// The folder New chat in `window` was pointed at, if one was chosen.
pub fn chosen(hub: &Hub, window: WindowId) -> Option<&str> {
    let shown = hub.panes.get::<Shown>(None)?;
    shown.chosen.get(&window).map(String::as_str)
}

/// New chat's first words are on their way: the thread they make shows once it exists.
/// Call it just before the run that sends `session/new`, so the ticket is that request's.
pub fn sent(win: &mut Win, pane: PaneId, words: String) {
    let ticket = win.hub.try_borrow().map(|hub| hub.model.wire.ticket());
    let Ok(ticket) = ticket else { return };
    set_fresh(win, Some(Some(ticket.clone())));
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(shown) = hub.panes.get_mut::<Shown>(None)
    {
        shown.sent.push(Sent {
            window: win.window,
            ticket,
            pane,
            words,
        });
    }
}

/// Leaves New chat with nothing sent; false when it was not showing.
pub fn leave(win: &mut Win) -> bool {
    set_fresh(win, None)
}

/// The thread New chat's words made is picked once the server has it, unless the window shows
/// something else by now. Refused, the words are back in New chat's field, with why.
fn made(win: &mut Win) {
    let window = win.window;
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let Hub { model, panes, .. } = &mut *hub;
    let Some(shown) = panes.get_mut::<Shown>(None) else {
        return;
    };
    let wire = &model.wire;
    let came = |sent: &Sent| {
        let ticket = &sent.ticket;
        sent.window == window && (wire.born(ticket).is_some() || wire.failed(ticket).is_some())
    };
    let Some(at) = shown.sent.iter().position(came) else {
        return;
    };
    let Sent {
        ticket,
        pane,
        words,
        ..
    } = shown.sent.remove(at);
    let waits = shown.fresh.get_mut(&window);
    let waits = waits.filter(|fresh| fresh.as_ref() == Some(&ticket));
    if let Some(born) = model.wire.born(&ticket) {
        if waits.is_none() {
            return;
        }
        let thread = born.id.clone();
        shown.picked.insert(window, thread.clone());
        shown.fresh.remove(&window);
        shown.chosen.remove(&window);
        // The panes opened beside New chat are this session's; the next New chat has none.
        step(&mut model.grid, GridMsg::Born { window, thread });
    } else if let Some(failure) = model.wire.failed(&ticket) {
        if let Some(fresh) = waits {
            *fresh = None;
        }
        let said = match &failure.why {
            Refusal::Server { message, .. } => message.clone(),
            other => other.to_string(),
        };
        shown.refused.insert(window, Refused::Said(said));
        // Incident: put in the window's field alone, they were taken for old words and the hub's
        // empty copy was drawn over them.
        let own = win.edits.entry(field(pane, DRAFT)).or_default();
        let since = std::mem::take(&mut own.text);
        let words = match since.is_empty() {
            true => words,
            false => format!("{since}\n{words}"),
        };
        let focused = own.focused;
        *own = TextEdit::new(&words);
        own.focused = focused;
        if let Some(kept) = panes.get_mut::<Draft>(Some(pane)) {
            kept.0 = own.clone();
        }
    }
}

/// The listed threads that hang under no other listed thread, in list order.
pub fn roots(wire: &Wire) -> Vec<&Thread> {
    wire.listed().into_iter().filter(|t| top(wire, t)).collect()
}

/// Whether `thread` hangs under no other listed thread.
fn top(wire: &Wire, thread: &Thread) -> bool {
    let parent = thread.forked_from.as_ref();
    parent.is_none_or(|id| !wire.threads.contains_key(id))
}

/// The root thread worked in last: a pin heads the list, never what a window opens. Found
/// without sorting every thread; `min_by` keeps the first of equals in list order.
fn newest(wire: &Wire) -> Option<&Thread> {
    let tops = wire.threads.values().filter(|t| top(wire, t));
    tops.min_by(|a, b| {
        b.last_activity
            .cmp(&a.last_activity)
            .then_with(|| listed_order(a, b))
    })
}

/// The thread `window` shows: the one picked there, else the newest.
pub fn thread(hub: &Hub, window: WindowId) -> Option<&Thread> {
    let wire = &hub.model.wire;
    let shown = hub.panes.get::<Shown>(None);
    let picked = shown.and_then(|shown| shown.picked.get(&window));
    picked
        .and_then(|id| wire.threads.get(id))
        .or_else(|| newest(wire))
}

/// The thread `pane` shows: its window's, or the first window's for a pane drawn alone.
pub fn of_pane(hub: &Hub, pane: PaneId) -> Option<&Thread> {
    let window = hub.model.grid.window_of(pane);
    thread(hub, window.unwrap_or(WindowId(0)))
}

/// Picks the thread `window` shows. The wire and the sources hear of it on the next [`sync`];
/// a handler calls [`show`], which does both.
pub fn pick(hub: &mut Hub, window: WindowId, id: ThreadId) {
    let Some(shown) = hub.panes.get_mut::<Shown>(None) else {
        return;
    };
    if shown.picked.insert(window, id.clone()) != Some(id) {
        narrow::repicked(hub, window);
    }
}

/// Drops what `window` picked and had open, as it closes, and gives the thread it had open
/// on the wire for the caller to close. The next window with the id starts with neither.
pub fn forget(hub: &mut Hub, window: WindowId) -> Option<ThreadId> {
    let shown = hub.panes.get_mut::<Shown>(None)?;
    shown.picked.remove(&window);
    shown.owner.remove(&window);
    shown.open.remove(&window)?.thread
}

/// Shows `id` in this window, from a handler; New chat, if it was showing, goes.
pub fn show(win: &mut Win, id: ThreadId) {
    yd_core::spans::opened();
    leave(win);
    if let Ok(mut hub) = win.hub.try_borrow_mut() {
        pick(&mut hub, win.window, id);
    }
    sync(win);
}

/// The folder a thread works in as the server said: its own worktree, else where it was made.
pub fn folder(thread: &Thread) -> &str {
    let lane = thread.workdir.as_ref().map(|workdir| workdir.cwd.as_str());
    lane.unwrap_or(thread.cwd.as_str())
}

/// The folder a thread really works in: [`folder`], or the checkout git names for it.
pub fn works_in<'a>(hub: &'a Hub, thread: &'a Thread) -> &'a str {
    let lanes = hub.panes.get::<Shown>(None).map(|shown| &shown.lanes);
    let lane = lanes.and_then(|lanes| lanes.get(&thread.id));
    match (&thread.workdir, lane) {
        (None, Some(lane)) => lane,
        _ => folder(thread),
    }
}

/// Whether the panes of `thread` were asked to show its project folder, not its checkout.
pub fn in_project(hub: &Hub, thread: &ThreadId) -> bool {
    let shown = hub.panes.get::<Shown>(None);
    shown.is_some_and(|shown| shown.project.contains(thread))
}

/// The folder the Files, Changes and Code panes read for `thread`.
pub fn panes_in<'a>(hub: &'a Hub, thread: &'a Thread) -> &'a str {
    match in_project(hub, &thread.id) {
        true => thread.cwd.as_str(),
        false => works_in(hub, thread),
    }
}

/// Points the panes of the thread this window shows at its project folder, or back at the
/// agent's checkout, from a handler.
pub fn flip_project(win: &mut Win) {
    if let Ok(mut hub) = win.hub.try_borrow_mut() {
        let id = thread(&hub, win.window).map(|thread| thread.id.clone());
        if let (Some(id), Some(shown)) = (id, hub.panes.get_mut::<Shown>(None))
            && !shown.project.remove(&id)
        {
            shown.project.insert(id);
        }
    }
    sync(win);
}

/// Each thread's own checkout, as the server said it or git named it: what a restart keeps.
pub fn checkouts(hub: &Hub) -> Vec<(String, String)> {
    let said = hub.model.wire.threads.values().filter_map(|thread| {
        let workdir = thread.workdir.as_ref().filter(|w| w.lane.is_some())?;
        Some((thread.id.as_str().to_owned(), workdir.cwd.clone()))
    });
    let lanes = hub.panes.get::<Shown>(None).into_iter();
    let named = lanes.flat_map(|shown| shown.lanes.iter());
    let named = named.map(|(id, path)| (id.as_str().to_owned(), path.clone()));
    said.chain(named).collect()
}

/// Takes `path` as the checkout `thread` works in, as a restart remembers it.
pub fn remember(hub: &mut Hub, thread: ThreadId, path: String) {
    if let Some(shown) = hub.panes.get_mut::<Shown>(None) {
        shown.lanes.insert(thread, path);
    }
}

/// Incident: Yi told only the client attached as a session attached that it works in a checkout
/// of its own (`_yi/workdir`); a host that still does leaves a second client to read it off git.
fn learn(hub: &mut Hub, window: WindowId) {
    let Hub { model, panes, .. } = hub;
    let picked = panes.get::<Shown>(None).and_then(|s| s.picked.get(&window));
    let thread = picked.and_then(|id| model.wire.threads.get(id));
    let Some(thread) = thread.or_else(|| newest(&model.wire)) else {
        return;
    };
    let row = RowId::new(["worktree:", &thread.branch()].concat());
    let found = model.tables.get(CHANGES).and_then(|table| table.find(&row));
    let Some(path) = found.and_then(|row| row.words("path")) else {
        return;
    };
    // Invariant: Yi may hold a checkout for a session whose steps run in the project, so a
    // checkout is followed once it holds work: it differs from where it came from.
    if found.and_then(|row| row.get("changed")) != Some(&Value::Flag(true)) {
        return;
    }
    if let Some(shown) = panes.get_mut::<Shown>(None) {
        shown.lanes.insert(thread.id.clone(), path.to_owned());
    }
}

/// Whether `pane` is one of `window`'s, drawn or not. Incident: a Terminal pane out of sight in
/// the thread switched to kept the shells of the one left, and a blank one took their place.
fn holds(grid: &Windows, window: WindowId, pane: PaneId) -> bool {
    grid.window_of(pane).or(grid.home_of(pane)) == Some(window)
}

/// Gives this window's Terminal panes the shells of `to` and parks the ones they hold, still
/// running; a thread new to a pane takes the shells made before any thread, else gets one.
fn hand_over(win: &mut Win, to: Option<ThreadId>) -> bool {
    let window = win.window;
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return false;
    };
    let Hub { model, panes, .. } = &mut *hub;
    let held = panes.get::<Shown>(None).and_then(|s| s.owner.get(&window));
    let held = held.cloned().unwrap_or_default();
    if held == to {
        return false;
    }
    // A hand-off's shell belongs to its command, not to the thread the window shows.
    let mine = |pane: &&yd_core::grid::windows::Pane| {
        pane.kind == PaneKind::Terminal
            && holds(&model.grid, window, pane.id)
            && handoff::of_pane(model, pane.id).is_none()
    };
    let mut took = false;
    for pane in model.grid.panes.iter().filter(mine) {
        let Some(shown) = panes.get_mut::<Shown>(None) else {
            return false;
        };
        let next = shown.parked.remove(&(pane.id, to.clone()));
        if next.is_none() && held.is_none() {
            took = true;
            continue;
        }
        let Some(shells) = panes.get_mut::<Shells>(Some(pane.id)) else {
            continue;
        };
        let old = std::mem::replace(shells, next.unwrap_or_default());
        if let Some(shown) = panes.get_mut::<Shown>(None) {
            shown.parked.insert((pane.id, held.clone()), old);
        }
    }
    if let Some(shown) = panes.get_mut::<Shown>(None) {
        shown.owner.insert(window, to);
    }
    took
}

/// Hangs up the shells of this window's Terminal panes that started outside `folder` (every
/// one when none), and gives each pane a new shell in the folder the window now works in.
pub fn restart_shells(win: &mut Win, folder: Option<&str>) {
    let window = win.window;
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let Hub { model, panes, .. } = &mut *hub;
    let mine = |pane: &&yd_core::grid::windows::Pane| {
        pane.kind == PaneKind::Terminal
            && holds(&model.grid, window, pane.id)
            && handoff::of_pane(model, pane.id).is_none()
    };
    let mut hung = Vec::new();
    for pane in model.grid.panes.iter().filter(mine) {
        let Some(shells) = panes.get_mut::<Shells>(Some(pane.id)) else {
            continue;
        };
        let elsewhere = |cwd: &str| folder.is_none_or(|folder| !cwd.is_empty() && cwd != folder);
        if shells.tabs.iter().any(|shell| elsewhere(&shell.cwd)) {
            let old = std::mem::take(shells);
            hung.extend(old.tabs.into_iter().map(|shell| shell.feed));
        }
    }
    drop(hub);
    for feed in hung {
        dispatch(win, Msg::Source(feed, SourceCmd::Close));
    }
}

/// Hangs up the shells no one can reach again, a closed pane's and a deleted thread's, and forgets
/// what was learnt of that thread. A living thread's shells stay, seen or not.
fn sweep(win: &mut Win) {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let Hub { model, panes, .. } = &mut *hub;
    let open = |pane: PaneId| pane == SCENE_PANE || model.grid.kind(pane).is_some();
    let held = panes.all::<Shells>().filter_map(|(pane, _)| pane);
    let closed: Vec<PaneId> = held.filter(|pane| !open(*pane)).collect();
    let closed = closed
        .into_iter()
        .filter_map(|pane| panes.take::<Shells>(pane));
    let mut lost: Vec<Shells> = closed.collect();
    if let Some(shown) = panes.get_mut::<Shown>(None) {
        let gone = &model.wire.gone;
        let over = shown.parked.extract_if(.., |(pane, thread), _| {
            !open(*pane) || thread.as_ref().is_some_and(|thread| gone.contains(thread))
        });
        lost.extend(over.map(|(_, shells)| shells));
        shown.lanes.retain(|thread, _| !gone.contains(thread));
        shown.project.retain(|thread| !gone.contains(thread));
    }
    drop(hub);
    for shell in lost.into_iter().flat_map(|shells| shells.tabs) {
        dispatch(win, Msg::Source(shell.feed, SourceCmd::Close));
    }
}

/// Points language help at the files of `thread` under `folder`, as this app.
pub fn help_in(win: &mut Win, thread: ThreadId, folder: &str) {
    // Another app on the same thread asks under a name of its own.
    static APP: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let since = std::time::SystemTime::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default();
        format!("{}-{}", std::process::id(), since.as_nanos())
    });
    if folder.is_empty() {
        return;
    }
    if let Ok(mut hub) = win.hub.try_borrow_mut() {
        hub.model.wire.langs.app.clone_from(&APP);
    }
    dispatch(win, Msg::Lang(LangMsg::Root(thread, folder.to_owned())));
}

/// Closes the thread this window showed, opens the one it shows now and points the `fs` and
/// `git` sources at its folder; true when anything was sent. The window's poll calls it.
pub fn sync(win: &mut Win) -> bool {
    made(win);
    sweep(win);
    let window = win.window;
    if let Ok(mut hub) = win.hub.try_borrow_mut() {
        learn(&mut hub, window);
    }
    let (was, now) = {
        let Ok(hub) = win.hub.try_borrow() else {
            return false;
        };
        let shown = hub.panes.get::<Shown>(None);
        let was = shown.and_then(|shown| shown.open.get(&window)).cloned();
        let was = was.unwrap_or_default();
        let thread = thread(&hub, window);
        // A thread just picked that the list never named, such as a child agent's session:
        // opening it by id is what makes it known.
        let picked = shown.and_then(|shown| shown.picked.get(&window));
        let known = |id: &&ThreadId| hub.model.wire.threads.contains_key(*id);
        let new = picked.filter(|id| !known(id) && was.thread.as_ref() != Some(*id));
        let now = Open {
            thread: new.cloned().or(thread.map(|thread| thread.id.clone())),
            // New chat's `@` lists the project it will start in, not the thread behind it.
            folder: chosen(&hub, window)
                .filter(|_| fresh(&hub, window))
                .or(thread.map(|thread| panes_in(&hub, thread)))
                .unwrap_or_default()
                .to_owned(),
        };
        (was, now)
    };
    let mine = {
        let Ok(hub) = win.hub.try_borrow() else {
            return false;
        };
        (!fresh(&hub, window)).then(|| now.thread.clone()).flatten()
    };
    if hand_over(win, mine) {
        restart_shells(win, Some(&now.folder));
    }
    if was == now {
        return false;
    }
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(shown) = hub.panes.get_mut::<Shown>(None)
    {
        shown.open.insert(window, now.clone());
    }
    if was.thread != now.thread {
        for (command, id) in [(CLOSE, &was.thread), (OPEN, &now.thread)] {
            let thread = id
                .as_ref()
                .and_then(|id| Address::new(Kind::Thread, id.as_str()).ok());
            if let Some(thread) = thread {
                let run = Run::new(command).on(Target::Thing(thread));
                dispatch(win, Msg::Command(Route::Wire, run));
            }
        }
        // Incident: a second thread kept the first one's file tabs. They belong to a thread;
        // the first look at one has nothing of another's to drop.
        if was.thread.is_some() {
            dispatch(win, Msg::Feed(OPEN_FILES, FeedEvent::Reset(Vec::new())));
        }
    }
    if let Some(thread) = &now.thread {
        help_in(win, thread.clone(), &now.folder);
    }
    if was.folder != now.folder && !now.folder.is_empty() {
        // Another folder's files and changes are not this one's: they go before its own come.
        let others = [FILES, CHANGES].iter().filter(|_| !was.folder.is_empty());
        for feed in others.copied() {
            dispatch(win, Msg::Feed(feed, FeedEvent::Reset(Vec::new())));
        }
        for feed in [FILES, CHANGES] {
            let root = SourceCmd::Root(PathBuf::from(&now.folder));
            dispatch(win, Msg::Source(feed, root));
        }
        // The source drops what it read when it is pointed elsewhere: a tab kept through the
        // move, as when a checkout is found for the thread, is asked for again.
        let open = win.hub.try_borrow().ok().and_then(|hub| {
            let table = hub.model.tables.get(OPEN_FILES)?;
            let paths = (0..table.len()).filter_map(|at| table.get(at)?.words("path"));
            Some(paths.map(PathBuf::from).collect::<Vec<_>>())
        });
        for path in open.unwrap_or_default() {
            dispatch(win, Msg::Source(FILES, SourceCmd::Read(path)));
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::error::Error;
    use std::rc::Rc;

    use yd_core::feed::FeedEvent;
    use yd_core::ids::Millis;
    use yd_core::msg::Effect;
    use yd_core::pane::PaneKind;
    use yd_core::reduce::step::commands::NEW;
    use yd_core::row::Row;
    use yd_core::wire::replay::{play, play_line};

    use super::*;

    /// A real server's list of six threads; five are known only from the list.
    const LISTED: &str = include_str!("../../../fixtures/wire/lists.jsonl");
    const WINDOW: WindowId = WindowId(0);

    type Asked = Rc<RefCell<Vec<Effect>>>;

    #[test]
    fn new_chat_waits_for_the_first_thread_list_before_it_shows() -> Result<(), Box<dyn Error>> {
        let hub = Hub::new(&[], Vec::new());
        let mut hub = hub.try_borrow_mut()?;
        let up: Vec<&str> = LISTED.lines().take(2).collect();
        play(&mut hub.model, &up.join("\n"))?;
        assert!(matches!(hub.model.wire.link, Link::Up { .. }));
        assert!(
            !fresh(&hub, WINDOW),
            "up, and no list yet: no thread is not yet known"
        );
        Ok(())
    }

    /// Dies when the fast fallback differs from the newest root found by sorting the list.
    #[test]
    fn the_fallback_thread_is_the_newest_root_the_list_shows() -> Result<(), Box<dyn Error>> {
        let mut wire = Wire::default();
        // Two pins with one stamp, a fork whose parent is listed, and unpinned ties.
        let rows = [
            ("a", None, 50, None),
            ("b", Some(7), 10, None),
            ("c", Some(7), 90, None),
            ("d", Some(3), 5, Some("a")),
            ("e", None, 50, None),
            ("f", None, 99, Some("gone")),
        ];
        let check = |wire: &Wire| {
            let slow = roots(wire)
                .into_iter()
                .min_by_key(|t| std::cmp::Reverse(t.last_activity));
            assert_eq!(
                newest(wire).map(|t| t.id.clone()),
                slow.map(|t| t.id.clone())
            );
        };
        for (id, pinned, active, fork) in rows {
            let mut thread = Thread::new(ThreadId::new(id));
            thread.pinned = pinned.map(Millis);
            thread.last_activity = Millis(active);
            thread.forked_from = fork.map(ThreadId::new);
            wire.threads.insert(thread.id.clone(), thread);
            check(&wire);
        }
        assert_eq!(newest(&wire).map(|t| t.id.as_str()), Some("f"));
        for thread in wire.threads.values_mut() {
            thread.pinned = None;
        }
        check(&wire);
        assert_eq!(newest(&wire).map(|t| t.id.as_str()), Some("f"));
        for gone in ["f", "c"] {
            wire.threads.remove(&ThreadId::new(gone));
        }
        check(&wire);
        assert_eq!(newest(&wire).map(|t| t.id.as_str()), Some("a"));
        Ok(())
    }

    /// Dies with every picture ever drawn held, since no redraw is known to have ended.
    #[test]
    fn a_poll_ends_the_redraw_whose_pictures_make_no_room() {
        let mut win = Win::new(Hub::new(&[], Vec::new()), WINDOW);
        let mut kept = crate::kept::Kept::new(1, 1);
        kept.push(1, 'a');
        look(&mut win, true);
        kept.push(1, 'b');
        assert!(kept.find(|value| *value == 'a').is_none());
    }

    fn window() -> Result<(Win, Asked), Box<dyn Error>> {
        let hub = Hub::new(&[], Vec::new());
        let asked = Asked::default();
        {
            let mut hub = hub.try_borrow_mut()?;
            let listed: Vec<&str> = LISTED.lines().take(29).collect();
            play(&mut hub.model, &listed.join("\n"))?;
            let log = Rc::clone(&asked);
            hub.set_sink(move |effect| log.borrow_mut().push(effect));
        }
        Ok((Win::new(hub, WINDOW), asked))
    }

    fn views(win: &Win, id: &ThreadId) -> Result<u32, Box<dyn Error>> {
        let hub = win.hub.try_borrow()?;
        Ok(hub.model.wire.threads.get(id).ok_or("no thread")?.views)
    }

    fn roots_sent(asked: &Asked) -> Vec<(yd_core::ids::FeedId, PathBuf)> {
        let asked = asked.borrow();
        let roots = asked.iter().filter_map(|effect| match effect {
            Effect::Source(feed, SourceCmd::Root(folder)) => Some((*feed, folder.clone())),
            _ => None,
        });
        roots.collect()
    }

    #[test]
    fn the_thread_a_window_shows_is_opened_once_and_the_sources_get_its_folder()
    -> Result<(), Box<dyn Error>> {
        let (mut win, asked) = window()?;
        let (first, folder) = {
            let hub = win.hub.try_borrow()?;
            let shown = thread(&hub, WINDOW).ok_or("the list shows no thread")?;
            (shown.id.clone(), PathBuf::from(works_in(&hub, shown)))
        };
        assert_eq!(
            views(&win, &first)?,
            0,
            "nothing shows it before the window does"
        );
        assert!(sync(&mut win), "the first look opens it");
        assert_eq!(views(&win, &first)?, 1);
        assert_eq!(
            roots_sent(&asked),
            [(FILES, folder.clone()), (CHANGES, folder.clone()),]
        );
        let hub = win.hub.try_borrow()?;
        let helped = hub
            .model
            .wire
            .langs
            .root()
            .map(|(id, at)| (id.clone(), PathBuf::from(at)));
        assert_eq!(
            helped,
            Some((first.clone(), folder)),
            "its files have language help"
        );
        drop(hub);
        assert!(!sync(&mut win), "a second look sends nothing");
        assert_eq!(views(&win, &first)?, 1, "and opens nothing twice");
        Ok(())
    }

    const ASK: &str = include_str!("../../../fixtures/wire/approval-allow.jsonl");
    const LANE: &str = "/Users/someone/.yi/lanes/5e1f0c2a/0";

    /// The recorded session as a second client hears it, which is never `_yi/workdir`, then
    /// git's row for its checkout, which has the session's work in it or not.
    fn checkout(changed: bool) -> Result<(Win, Asked), Box<dyn Error>> {
        let shared = Hub::new(&[], Vec::new());
        let asked = Asked::default();
        let heard: Vec<&str> = ASK.lines().filter(|l| !l.contains("_yi/workdir")).collect();
        {
            let mut hub = shared.try_borrow_mut()?;
            play(&mut hub.model, &heard.join("\n"))?;
            let log = Rc::clone(&asked);
            hub.set_sink(move |effect| log.borrow_mut().push(effect));
        }
        let mut win = Win::new(shared, WINDOW);
        sync(&mut win);
        let mut hub = win.hub.try_borrow_mut()?;
        let id = thread(&hub, WINDOW).ok_or("no thread")?.id.clone();
        let row = Row::new(format!("worktree:yi/{}", id.as_str())).text("path", LANE);
        let row = row.cell("changed", Value::Flag(changed));
        yd_core::msg::step(&mut hub.model, Msg::Feed(CHANGES, FeedEvent::Upsert(row)));
        drop(hub);
        asked.borrow_mut().clear();
        Ok((win, asked))
    }

    #[test]
    fn a_thread_with_work_in_a_checkout_of_its_own_roots_the_sources_there()
    -> Result<(), Box<dyn Error>> {
        let (mut win, asked) = checkout(true)?;
        assert!(sync(&mut win));
        let lane = PathBuf::from(LANE);
        let roots = [(FILES, lane.clone()), (CHANGES, lane)];
        assert_eq!(roots_sent(&asked), roots);
        // The git source reads the checkout afresh and its rows go a moment: the thread stays.
        let reset = Msg::Feed(CHANGES, FeedEvent::Reset(Vec::new()));
        yd_core::msg::step(&mut win.hub.try_borrow_mut()?.model, reset);
        asked.borrow_mut().clear();
        assert!(!sync(&mut win), "nothing is pointed back at the project");
        assert_eq!(roots_sent(&asked), []);
        Ok(())
    }

    /// Dies with a file tab that waits for ever: the files source drops what it read when the
    /// checkout is found, and the tab, still open, was never asked for again.
    #[test]
    fn a_file_open_when_the_checkout_is_found_is_read_again() -> Result<(), Box<dyn Error>> {
        let (mut win, asked) = checkout(true)?;
        let file = Address::new(Kind::File, "src/lib.rs")?;
        let run = Run::new(yd_core::command::table::OPEN_FILE).on(Target::Thing(file));
        dispatch(&mut win, Msg::Command(Route::Model, run));
        asked.borrow_mut().clear();
        assert!(sync(&mut win));
        let reads = asked.borrow().iter().filter(|effect| {
            matches!(effect, Effect::Source(FILES, SourceCmd::Read(path)) if path.ends_with("src/lib.rs"))
        }).count();
        assert_eq!(reads, 1, "{:?}", asked.borrow());
        Ok(())
    }

    #[test]
    fn new_chat_pointed_at_a_project_lets_at_find_that_projects_files() -> Result<(), Box<dyn Error>>
    {
        let (mut win, asked) = window()?;
        sync(&mut win);
        asked.borrow_mut().clear();
        choose(&mut win, "/Users/someone/tally".to_owned());
        assert!(sync(&mut win));
        let chosen = PathBuf::from("/Users/someone/tally");
        let roots = [(FILES, chosen.clone()), (CHANGES, chosen)];
        assert_eq!(
            roots_sent(&asked),
            roots,
            "the sources read the chosen folder"
        );
        Ok(())
    }

    /// Dies with Yi's lane held for a session whose own steps ran in the project.
    #[test]
    fn a_checkout_with_nothing_in_it_is_not_followed() -> Result<(), Box<dyn Error>> {
        let (mut win, asked) = checkout(false)?;
        sync(&mut win);
        assert_eq!(roots_sent(&asked), []);
        Ok(())
    }

    #[test]
    fn picking_another_thread_closes_the_old_view_and_opens_the_new() -> Result<(), Box<dyn Error>>
    {
        let (mut win, asked) = window()?;
        sync(&mut win);
        let (first, other) = {
            let hub = win.hub.try_borrow()?;
            let mut listed = roots(&hub.model.wire).into_iter();
            let first = listed.next().ok_or("no thread")?.id.clone();
            (first, listed.next().ok_or("one thread only")?.id.clone())
        };
        asked.borrow_mut().clear();
        show(&mut win, other.clone());
        assert_eq!((views(&win, &first)?, views(&win, &other)?), (0, 1));
        let hub = win.hub.try_borrow()?;
        assert_eq!(thread(&hub, WINDOW).map(|thread| &thread.id), Some(&other));
        assert_eq!(
            of_pane(&hub, PaneId(9)).map(|thread| &thread.id),
            Some(&other)
        );
        let resumed = asked.borrow().iter().any(|effect| match effect {
            Effect::Wire(request) => request.line.contains("session/resume"),
            _ => false,
        });
        assert!(resumed, "the thread now shown is resumed on the wire");
        Ok(())
    }

    /// Sends New chat's words as the composer does and gives the id `session/new` went with.
    fn send_new(win: &mut Win, asked: &Asked) -> Result<u64, Box<dyn Error>> {
        start(win);
        sent(win, SCENE_PANE, "make it".to_owned());
        let place = Address::new(Kind::Place, "/work")?;
        let run = Run {
            text: Some("make it".to_owned()),
            ..Run::new(NEW).on(Target::Thing(place))
        };
        dispatch(win, Msg::Command(Route::Wire, run));
        let asked = asked.borrow();
        let new = asked.iter().rev().find_map(|effect| match effect {
            Effect::Wire(request) if request.line.contains("session/new") => request.id.clone(),
            _ => None,
        });
        match new.ok_or("no session/new was sent")? {
            RequestId::Number(n) => Ok(n),
            RequestId::Text(_) => Err("session/new went with a text id".into()),
        }
    }

    fn answer(win: &Win, line: &str) -> Result<(), Box<dyn Error>> {
        let mut hub = win.hub.try_borrow_mut()?;
        play_line(
            &mut hub.model,
            &format!(r#"{{"dir":"recv","frame":{line}}}"#),
        )?;
        Ok(())
    }

    #[test]
    fn new_chat_shows_the_thread_its_own_call_made_not_one_listed_meanwhile()
    -> Result<(), Box<dyn Error>> {
        let (mut win, asked) = window()?;
        let id = send_new(&mut win, &asked)?;
        {
            let mut hub = win.hub.try_borrow_mut()?;
            let other = ThreadId::new("000-made-by-the-cli");
            hub.model
                .wire
                .threads
                .insert(other.clone(), Thread::new(other));
        }
        sync(&mut win);
        assert!(
            fresh(&*win.hub.try_borrow()?, WINDOW),
            "another client's thread is not ours"
        );
        let made = r#"{"sessionId":"zzz-ours"}"#;
        answer(
            &win,
            &format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{made}}}"#),
        )?;
        sync(&mut win);
        let hub = win.hub.try_borrow()?;
        assert!(!fresh(&hub, WINDOW));
        let shows = thread(&hub, WINDOW).map(|thread| thread.id.as_str());
        assert_eq!(shows, Some("zzz-ours"));
        Ok(())
    }

    /// Dies with a panel opened beside New chat gone, or in New chat still, once its words are
    /// a session.
    #[test]
    fn the_panes_opened_in_new_chat_are_the_sessions_it_becomes() -> Result<(), Box<dyn Error>> {
        let (mut win, asked) = window()?;
        let (window, kind) = (WINDOW, PaneKind::Trace);
        let show = GridMsg::Show {
            window,
            saved: "chat",
        };
        for change in [show, GridMsg::Open { window, kind }] {
            step(&mut win.hub.try_borrow_mut()?.model.grid, change);
        }
        let open_in = |win: &Win, thread: Option<&ThreadId>| -> Result<bool, Box<dyn Error>> {
            let hub = win.hub.try_borrow()?;
            let mut panes = hub.model.grid.panes.iter();
            let pane = panes.find(|pane| pane.kind == kind).ok_or("no pane")?;
            Ok(pane.scope.holds(thread))
        };
        assert!(open_in(&win, None)?, "opened in New chat");
        let id = send_new(&mut win, &asked)?;
        let made = r#"{"sessionId":"zzz-ours"}"#;
        answer(
            &win,
            &format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{made}}}"#),
        )?;
        sync(&mut win);
        assert!(open_in(&win, Some(&ThreadId::new("zzz-ours")))?);
        assert!(!open_in(&win, None)?, "the next New chat has none");
        Ok(())
    }

    /// Dies with the last session's changes and files on screen under another folder's.
    #[test]
    fn another_folders_files_and_changes_go_as_the_session_does() -> Result<(), Box<dyn Error>> {
        let (mut win, _) = window()?;
        sync(&mut win);
        let other = {
            let hub = win.hub.try_borrow()?;
            let shown = thread(&hub, WINDOW).ok_or("no thread")?;
            let folder = works_in(&hub, shown);
            let elsewhere = |thread: &&Thread| works_in(&hub, thread) != folder;
            let mut threads = hub.model.wire.threads.values();
            threads.find(elsewhere).map(|thread| thread.id.clone())
        };
        for feed in [FILES, CHANGES] {
            let row = FeedEvent::Upsert(Row::new("src/a.rs"));
            dispatch(&mut win, Msg::Feed(feed, row));
        }
        assert!(!sync(&mut win), "the same session keeps them");
        let rows = |win: &Win| -> Result<Vec<usize>, Box<dyn Error>> {
            use yd_core::row::Rows;
            let hub = win.hub.try_borrow()?;
            let rows = |feed| hub.model.tables.get(feed).map_or(0, Rows::len);
            Ok([FILES, CHANGES].map(rows).to_vec())
        };
        assert_eq!(rows(&win)?, [1, 1]);
        show(&mut win, other.ok_or("every thread is in one folder")?);
        sync(&mut win);
        assert_eq!(rows(&win)?, [0, 0]);
        Ok(())
    }

    #[test]
    fn a_refused_new_chat_stays_open_with_its_words_back() -> Result<(), Box<dyn Error>> {
        let (mut win, asked) = window()?;
        win.edits.entry(field(SCENE_PANE, DRAFT)).or_default();
        let id = send_new(&mut win, &asked)?;
        let refused = r#"{"code":-32000,"message":"no model"}"#;
        answer(
            &win,
            &format!(r#"{{"jsonrpc":"2.0","id":{id},"error":{refused}}}"#),
        )?;
        sync(&mut win);
        assert!(fresh(&*win.hub.try_borrow()?, WINDOW));
        let draft = win
            .edits
            .get(&field(SCENE_PANE, DRAFT))
            .map(|edit| edit.text.as_str());
        assert_eq!(draft, Some("make it"));
        let shown = win
            .hub
            .try_borrow()?
            .panes
            .get::<Shown>(None)
            .map(|s| s.fresh.get(&WINDOW).cloned());
        assert_eq!(
            shown,
            Some(Some(None)),
            "a second send is not waited on as the first"
        );
        let hub = win.hub.try_borrow()?;
        assert_eq!(
            refusal(&hub, WINDOW),
            Some(&Refused::Said("no model".to_owned())),
            "the server's words"
        );
        Ok(())
    }

    /// Dies with a window that picked nothing opening a pinned thread, the Pinned group's
    /// first, over the thread worked in last.
    #[test]
    fn a_window_that_picked_nothing_shows_the_newest_thread_pinned_or_not()
    -> Result<(), Box<dyn Error>> {
        let (win, _) = window()?;
        let mut hub = win.hub.try_borrow_mut()?;
        let listed = hub.model.wire.listed();
        let newest = listed.first().ok_or("no thread")?.id.clone();
        let oldest = listed.last().ok_or("no thread")?.id.clone();
        assert_ne!(newest, oldest, "one thread only");
        let pinned = hub.model.wire.threads.get_mut(&oldest).ok_or("no thread")?;
        pinned.pinned = Some(yd_core::ids::Millis(1));
        let shown = thread(&hub, WINDOW).map(|t| t.id.clone());
        assert_eq!(shown, Some(newest));
        Ok(())
    }
}
