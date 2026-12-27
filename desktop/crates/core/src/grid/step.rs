//! Grid changes that are not commands: a line dragged, a pane dropped, a pane pulled out.

use crate::address::uri::Address;
use crate::grid::layout::{Axis, ChatSide, Edge, GridError, Hole, Layout, Line, Size};
use std::collections::BTreeSet;

use crate::grid::leave::{close, close_tab, front, leave, next_tab, rejoin, rest, split, unstack};
use crate::grid::resize::{even, position, resize};
use crate::grid::saved::{FIRST_OWN, MAX_OWN, Own, OwnId, Shape, Slug, find as find_saved, named};
use crate::grid::swap::{Spot, land, own, swap};
use crate::grid::windows::{Frame, Pane, Scope, Window, WindowOp, Windows, session};
use crate::ids::{PaneId, ThreadId, WindowId};
use crate::msg::Effect;
use crate::pane::{PaneKind, Place};

#[derive(Debug, Clone, PartialEq)]
pub enum GridMsg {
    /// Show a saved layout, by slug, in a window; a window the grid lacks is made.
    Show {
        window: WindowId,
        saved: &'static str,
    },
    /// Drag a line to `to` points from the left or top of a grid of `size`, as drawn.
    Resize {
        window: WindowId,
        line: Line,
        to: f32,
        size: Size,
    },
    /// Give the panes either side of a line equal room.
    Even {
        window: WindowId,
        line: Line,
        size: Size,
    },
    Swap {
        window: WindowId,
        a: PaneId,
        b: PaneId,
    },
    /// Drop a carried pane at a spot of a grid drawn at `size`: swapped, beside another pane,
    /// or along the window's edge. Refused where a pane would go under the minimum.
    Drop {
        window: WindowId,
        pane: PaneId,
        at: Spot,
        size: Size,
    },
    /// Pull a pane out into a window of its own.
    Leave(PaneId),
    /// Dock a pulled-out pane back into the window it left.
    Rejoin(PaneId),
    /// Put a second pane of the same kind on an edge of a pane's slot, as drawn. Said of a
    /// tab behind another, the slot is the one it waits in.
    SplitAt {
        pane: PaneId,
        edge: Edge,
    },
    /// Move a pane to a place: a tab in front of that place's stack, else a slot where the
    /// place goes. It is of that place from then on, whatever its kind.
    Place {
        pane: PaneId,
        place: Place,
    },
    /// Close a pane for good; its neighbours fill the room.
    Close(PaneId),
    /// Give a pane its window's whole grid, the others out of sight; said again of it or of
    /// a tab of its stack, the grid is back as it was.
    Fill(PaneId),
    /// Show a pane of `kind` in a window that draws none: it takes half of the largest pane.
    Open {
        window: WindowId,
        kind: PaneKind,
    },
    /// Show the pane of `kind` about `thing`: the one the window has in front, else a new
    /// tab in its place. A pane about another thing is another pane.
    About {
        window: WindowId,
        kind: PaneKind,
        thing: Address,
    },
    /// [`GridMsg::About`], but a pane newly shown takes a slot of its own: cut from `edge`, as
    /// drawn, of the slot `pane` is in, or with none named of the slot its place's tabs are in.
    Beside {
        window: WindowId,
        kind: PaneKind,
        thing: Address,
        pane: Option<PaneId>,
        edge: Edge,
    },
    /// [`GridMsg::About`], but the pane lands at `at` in a grid drawn at `size`, as one carried
    /// there by its bar does: a thing dropped on a pane, on its edge, or on the window's.
    Put {
        window: WindowId,
        kind: PaneKind,
        thing: Address,
        at: Spot,
        size: Size,
    },
    /// The model points at `thing`: its pane of `kind` joins its place as a tab, in front
    /// only with `front`. Behind, it carries a dot; whatever the person has in front stays.
    Point {
        window: WindowId,
        kind: PaneKind,
        thing: Address,
        front: bool,
    },
    /// The session a window shows and the kinds with something in it. Its own panes show and no
    /// other: something new opens none, but of a kind the person always opens.
    Have {
        window: WindowId,
        kinds: Vec<PaneKind>,
        thread: Option<ThreadId>,
    },
    /// New chat in a window became session `thread`: what is open in it is that session's.
    Born {
        window: WindowId,
        thread: ThreadId,
    },
    /// Bring a pane that waits behind another as a tab in front of its stack.
    Front(PaneId),
    /// Show a pane in every session of its window, or only in the one shown now.
    Across {
        pane: PaneId,
        on: bool,
    },
    /// The real window moved or changed size. A frame that is no place is not kept.
    Moved {
        window: WindowId,
        frame: Frame,
    },
    /// Keep the window's arrangement as a layout of the person's own, under the lowest
    /// number free; it then shows that layout.
    Keep {
        window: WindowId,
        name: String,
    },
    /// Show a layout of the person's own in a window.
    Wear {
        window: WindowId,
        own: OwnId,
    },
    Rename {
        own: OwnId,
        name: String,
    },
    /// Forget a layout of the person's own; a window showing it keeps its arrangement.
    Forget(OwnId),
}

/// Applies a change to the grid. One that cannot be made changes nothing and asks nothing.
pub fn step(grid: &mut Windows, change: GridMsg) -> Vec<Effect> {
    // Invariant: a change happens whole or not at all, so it is made on a copy first.
    let mut next = grid.clone();
    // Invariant: a fill lasts only through changes that arrange nothing, so the grid a
    // person arranges is always the one they see. A tab of the filled stack may come in front.
    let tab = |pane: &PaneId| {
        grid.filled.iter().any(|(window, filled)| {
            let layout = grid.window(*window).map(|window| &window.layout);
            layout.is_some_and(|layout| layout.front(*filled) == layout.front(*pane))
        })
    };
    let told = match &change {
        GridMsg::Have { window, .. } => Some(*window),
        _ => None,
    };
    let quiet = match &change {
        GridMsg::Fill(_) | GridMsg::Moved { .. } | GridMsg::Point { .. } => true,
        GridMsg::Front(pane) => tab(pane),
        _ => false,
    };
    // What a telling found filling its window: a pane that arrives then is behind it.
    let filling = told.and_then(|window| Some((window, grid.fills(window)?)));
    let Ok(ops) = apply(&mut next, change) else {
        return Vec::new();
    };
    if !quiet && told.is_none_or(|window| changed(grid, &next, window)) {
        next.filled.clear();
    }
    seen(&mut next, filling);
    forget_gone(&mut next);
    *grid = next;
    ops.into_iter().map(Effect::Window).collect()
}

/// Forgets what was told of windows that are gone: a window made later takes a number anew.
fn forget_gone(grid: &mut Windows) {
    let open: BTreeSet<WindowId> = grid.windows.iter().map(|window| window.id).collect();
    grid.shows.retain(|window, _| open.contains(window));
    grid.have.retain(|(window, _), _| open.contains(window));
    grid.fronts.retain(|(window, _), _| open.contains(window));
    grid.news.retain(|(window, _), _| open.contains(window));
}

/// Takes the dots off what is drawn: a pane drawn, or one of its kind, has been seen.
/// Invariant: a filled window draws its fill alone, so a pane docked behind it is not seen.
fn seen(grid: &mut Windows, filling: Option<(WindowId, PaneId)>) {
    if !grid.panes.iter().any(|pane| pane.unseen) && grid.news.is_empty() {
        return;
    }
    let alone = |id: WindowId| {
        let was = filling.filter(|(window, _)| *window == id);
        grid.fills(id).or(was.map(|(_, pane)| pane))
    };
    let drawn = |window: &Window| match alone(window.id) {
        Some(pane) => vec![pane],
        None => window.layout.docked().map(|(pane, _)| pane).collect(),
    };
    let drawn = grid
        .windows
        .iter()
        .map(|window| (window.id, drawn(window)))
        .collect::<Vec<(WindowId, Vec<PaneId>)>>();
    for (window, panes) in drawn {
        let kinds: Vec<PaneKind> = panes.iter().filter_map(|pane| grid.kind(*pane)).collect();
        let shown = grid.shows.get(&window).cloned();
        if let Some(news) = grid.news.get_mut(&(window, shown)) {
            news.retain(|kind| !kinds.contains(kind));
        }
        for pane in grid
            .panes
            .iter_mut()
            .filter(|pane| panes.contains(&pane.id))
        {
            pane.unseen = false;
        }
    }
    grid.news.retain(|_, kinds| !kinds.is_empty());
}

/// Whether the grid would take `change` and be different for it, found on a copy: what a
/// menu asks before it offers a row.
#[must_use]
pub fn takes(grid: &Windows, change: GridMsg) -> bool {
    let mut next = grid.clone();
    apply(&mut next, change).is_ok() && next != *grid
}

/// [`make`], and a pane it opened beside the chat leaves the chat half its window.
fn apply(grid: &mut Windows, change: GridMsg) -> Result<Vec<WindowOp>, GridError> {
    let opens = match &change {
        GridMsg::Open { window, .. }
        | GridMsg::About { window, .. }
        | GridMsg::Beside { window, .. }
        | GridMsg::Point { window, .. } => Some(*window),
        GridMsg::Front(pane) | GridMsg::Place { pane, .. } => grid.home_of(*pane),
        _ => None,
    };
    let before = opens.and_then(|window| Some((window, room::chat(grid, window)?)));
    let ops = make(grid, change)?;
    if let Some((window, (chat, was))) = before {
        room::keep(grid, window, chat, was)?;
    }
    Ok(ops)
}

fn make(grid: &mut Windows, change: GridMsg) -> Result<Vec<WindowOp>, GridError> {
    let side = grid.side;
    match change {
        GridMsg::Show { window, saved } => return show(grid, window, saved),
        GridMsg::Wear { window, own } => {
            let found = grid.own.iter().find(|kept| kept.id == own);
            let shape = found.ok_or(GridError::NoSuchLayout)?.shape.clone();
            return wear(grid, window, &shape, (None, Some(own)));
        }
        GridMsg::Keep { window, name } => keep(grid, window, &name)?,
        GridMsg::Rename { own, name } => {
            let kept = grid.own.iter_mut().find(|kept| kept.id == own);
            let kept = kept.ok_or(GridError::NoSuchLayout)?;
            kept.name = named(&name).ok_or(GridError::NoName)?;
        }
        GridMsg::Forget(own) => {
            grid.own.retain(|kept| kept.id != own);
            for window in grid.windows.iter_mut().filter(|w| w.own == Some(own)) {
                window.own = None;
            }
        }
        GridMsg::Have {
            window,
            kinds,
            thread,
        } => {
            let layout = &find(grid, window)?.layout;
            // The tabs in front as the window turns away: back in front when it turns back.
            let fronts = layout
                .stacks
                .iter()
                .filter_map(|stack| layout.front(*stack.first()?));
            let fronts: Vec<PaneId> = fronts.filter(|pane| !layout.is_away(*pane)).collect();
            let was = grid.shows.get(&window).cloned();
            let turned = was != thread;
            if turned {
                grid.fronts.insert((window, was), fronts);
            }
            let untold = !grid.have.keys().any(|(told, _)| *told == window);
            let now: BTreeSet<PaneKind> = kinds.into_iter().collect();
            let before = grid.have.insert((window, thread.clone()), now.clone());
            let first = |kind: &PaneKind| before.as_ref().is_none_or(|had| !had.contains(kind));
            let arrived: Vec<PaneKind> = now.iter().copied().filter(first).collect();
            match thread.clone() {
                Some(thread) => grid.shows.insert(window, thread),
                None => grid.shows.remove(&window),
            };
            let new = arrived.iter().copied().filter(|kind| kind.news());
            let news = grid.news.entry((window, thread.clone())).or_default();
            news.extend(new);
            arrivals(grid, window, arrived);
            // What opened before its window was told of any session is this one's.
            if untold {
                if let Some(thread) = &thread {
                    inherit(grid, window, thread)?;
                }
                adopt(grid, window);
            }
            let back = grid.fronts.get(&(window, thread)).cloned();
            for pane in back.unwrap_or_default().into_iter().filter(|_| turned) {
                let here = grid.home_of(pane) == Some(window) && grid.showing(window, pane);
                if here {
                    front(&mut find(grid, window)?.layout, pane)?;
                }
            }
            settle(grid, window)?;
            opening::never_bare(grid, window)?;
        }
        GridMsg::Born { window, thread } => {
            inherit(grid, window, &thread)?;
            // Told of as New chat, it is told of as the session: nothing in it is new.
            let told = grid.have.get(&(window, None)).cloned();
            if let Some(told) = told.filter(|_| !grid.shows.contains_key(&window)) {
                let born = (window, Some(thread.clone()));
                grid.have.entry(born).or_insert(told);
                grid.shows.insert(window, thread);
            }
        }
        GridMsg::Front(pane) => {
            let window = grid.home_of(pane).ok_or(GridError::NoSuchPane(pane))?;
            handled(grid, window, pane);
            raise(grid, window, pane)?;
        }
        GridMsg::Across { pane, on } => {
            let window = grid.window_of(pane).ok_or(GridError::NoSuchPane(pane))?;
            let shown = grid.shows.get(&window).cloned();
            let found = grid.panes.iter_mut().find(|other| other.id == pane);
            let found = found.ok_or(GridError::NoSuchPane(pane))?;
            found.seated = false;
            found.scope = match on {
                true => Scope::Window,
                false => Scope::new(shown.as_ref()),
            };
        }
        GridMsg::Leave(pane) => return pull(grid, pane),
        GridMsg::Rejoin(pane) => return dock(grid, pane),
        GridMsg::Close(pane) => return shut(grid, pane),
        GridMsg::Place { pane, place } => {
            let window = grid.home_of(pane).ok_or(GridError::NoSuchPane(pane))?;
            // Incident: a pane out in its own window, once that window held other panes,
            // was moved into their tabs; behind one of them it was in two windows at once.
            if grid.slot_place(pane) == Some(place) || grid.origin_of(pane).is_some() {
                return Ok(Vec::new());
            }
            // The tab left in the slot may be another session's: the slot settles on its own.
            let mate = next_tab(&find(grid, window)?.layout, pane);
            edit(grid, window, |layout| close(layout, pane))?;
            for moved in grid.panes.iter_mut().filter(|other| other.id == pane) {
                moved.at = Some(place);
            }
            handled(grid, window, pane);
            if seat(grid, window, pane)? {
                raise(grid, window, pane)?;
            }
            if mate.is_some() {
                settle_in(grid, window, mate)?;
            }
        }
        GridMsg::Fill(pane) => {
            let window = grid.home_of(pane).ok_or(GridError::NoSuchPane(pane))?;
            let was = grid.filled.remove(&window);
            let layout = &find(grid, window)?.layout;
            let (old, new) = (was.and_then(|was| layout.front(was)), layout.front(pane));
            if old != new {
                grid.filled.insert(window, pane);
            }
        }
        GridMsg::SplitAt { pane, edge } => {
            let from = grid.window_of(pane).or_else(|| grid.home_of(pane));
            let (kind, from) = grid
                .kind(pane)
                .zip(from)
                .ok_or(GridError::NoSuchPane(pane))?;
            let beside = find(grid, from)?.layout.front(pane).unwrap_or(pane);
            let copy = add(grid, kind)?;
            fresh(grid, from, copy);
            edit(grid, from, |layout| {
                split(layout, beside, own(edge, side), copy)
            })?;
        }
        GridMsg::Open { window, kind } => return open(grid, window, kind, None, None),
        GridMsg::About {
            window,
            kind,
            thing,
        } => return open(grid, window, kind, Some(thing), None),
        GridMsg::Beside {
            window,
            kind,
            thing,
            pane,
            edge,
        } => return open(grid, window, kind, Some(thing), Some((pane, edge))),
        GridMsg::Put {
            window,
            kind,
            thing,
            at,
            size,
        } => return put(grid, window, kind, &thing, at, size),
        GridMsg::Point {
            window,
            kind,
            thing,
            front,
        } => point(grid, window, kind, &thing, front)?,
        GridMsg::Resize {
            window,
            line,
            to,
            size,
        } => {
            let mirrored = line.axis == Axis::Cols && side == ChatSide::Left;
            let to = if mirrored { size.w - to } else { to };
            edit(grid, window, |layout| {
                let by = to - position(layout, line, size)?;
                resize(layout, line, by, size)
            })?;
        }
        GridMsg::Even { window, line, size } => {
            edit(grid, window, |layout| even(layout, line, size))?
        }
        GridMsg::Swap { window, a, b } => edit(grid, window, |layout| swap(layout, a, b))?,
        GridMsg::Drop {
            window,
            pane,
            at,
            size,
        } => {
            if grid.visiting(window, pane, at) {
                return Err(GridError::NoSuchPane(pane));
            }
            // The tab left in the slot may be another session's: the slot settles on its own.
            let before = find(grid, window)?.layout.clone();
            let mate = next_tab(&before, pane);
            edit(grid, window, |layout| land(layout, side, pane, at, size))?;
            // A pane dropped where it was is not moved: nothing of it or its slot changes.
            if find(grid, window)?.layout == before {
                return Ok(Vec::new());
            }
            handled(grid, window, pane);
            if mate.is_some() {
                settle_in(grid, window, mate)?;
            }
        }
        GridMsg::Moved { window, frame } => {
            let window = find(grid, window)?;
            window.frame = Some(frame).filter(Frame::fits).or(window.frame);
        }
    }
    Ok(Vec::new())
}

fn find(grid: &mut Windows, id: WindowId) -> Result<&mut Window, GridError> {
    let found = grid.windows.iter_mut().find(|window| window.id == id);
    found.ok_or(GridError::NoSuchWindow(id))
}

/// Changes one window's layout. One whose tracks or slots came out different is the saved
/// layout no longer; a pane going out or coming back to its slot leaves it the saved one.
fn edit(
    grid: &mut Windows,
    id: WindowId,
    change: impl FnOnce(&mut Layout) -> Result<(), GridError>,
) -> Result<(), GridError> {
    let window = find(grid, id)?;
    let before = layout_shape(&window.layout);
    change(&mut window.layout)?;
    if layout_shape(&window.layout) != before {
        (window.saved, window.own) = (None, None);
    }
    Ok(())
}

/// A slot is named by its stack's first tab: which tab is in front is no change of layout.
fn layout_shape(layout: &Layout) -> impl PartialEq + use<> {
    let named =
        |(pane, at): &(PaneId, _)| (layout.stack(*pane).first().copied().unwrap_or(*pane), *at);
    let areas: Vec<_> = layout.areas.iter().map(named).collect();
    let tracks = (layout.cols.clone(), layout.rows.clone());
    (tracks, areas, layout.stacks.clone())
}

fn changed(before: &Windows, after: &Windows, window: WindowId) -> bool {
    let shape = |grid: &Windows| grid.window(window).map(|found| layout_shape(&found.layout));
    shape(before) != shape(after)
}

/// Brings `pane` of `window` in front of its stack and back into the grid if its slot rests.
/// A tab changed is no change of layout: the window still shows the layout it showed.
fn raise(grid: &mut Windows, window: WindowId, pane: PaneId) -> Result<(), GridError> {
    let layout = &mut find(grid, window)?.layout;
    front(layout, pane)?;
    if layout.is_resting(pane) {
        rejoin(layout, pane)?;
    }
    Ok(())
}

fn same_pane(pane: &Pane, kind: PaneKind, thing: Option<&Address>) -> bool {
    pane.kind == kind && pane.thing.as_ref() == thing
}

/// The person asked for `pane` in `window` or moved it there: it is theirs, open in the
/// session the window shows, and no longer follows what its kind has.
fn handled(grid: &mut Windows, window: WindowId, pane: PaneId) {
    let thread = grid.shows.get(&window).cloned();
    let Some(pane) = grid.panes.iter_mut().find(|other| other.id == pane) else {
        return;
    };
    match pane.seated {
        // The chat a layout seated is the window's own: it shows whatever session is shown.
        true if pane.kind == PaneKind::Chat => pane.scope = Scope::Window,
        _ if pane.kind.app() => pane.scope = Scope::Window,
        true => pane.scope = Scope::new(thread.as_ref()),
        false => pane.scope.open(thread.as_ref()),
    }
    pane.seated = false;
}

/// A pane the person just made in `window`: theirs, open in the session it shows.
fn fresh(grid: &mut Windows, window: WindowId, pane: PaneId) {
    let thread = grid.shows.get(&window).cloned();
    if let Some(pane) = grid.panes.iter_mut().find(|other| other.id == pane) {
        pane.seated = false;
        pane.scope = match pane.kind.app() {
            true => Scope::Window,
            false => Scope::new(thread.as_ref()),
        };
    }
}

/// What is open in New chat in `window` is open in session `thread` instead.
fn inherit(grid: &mut Windows, window: WindowId, thread: &ThreadId) -> Result<(), GridError> {
    let layout = find(grid, window)?.layout.clone();
    let new_chat = session(None);
    for pane in grid.panes.iter_mut().filter(|pane| layout.holds(pane.id)) {
        if let Scope::Sessions(list) = &mut pane.scope {
            for held in list.iter_mut().filter(|held| **held == new_chat) {
                *held = thread.clone();
            }
        }
    }
    Ok(())
}

/// The seats of the layout in `window` whose kinds have something to show are the person's,
/// open in the session it shows. The others are places, taken once their kind is opened.
fn adopt(grid: &mut Windows, window: WindowId) {
    let shown = grid.shows.get(&window).cloned();
    let Some(have) = grid.have.get(&(window, shown)) else {
        return;
    };
    let Some(layout) = grid.window(window).map(|found| &found.layout) else {
        return;
    };
    let seat = |pane: &&Pane| pane.kind != PaneKind::Chat && have.contains(&pane.kind);
    let slot = |pane: &&Pane| pane.thing.is_none() && layout.slot(pane.id).is_some();
    let seats = grid.panes.iter().filter(seat).filter(slot);
    for pane in seats.map(|pane| pane.id).collect::<Vec<_>>() {
        handled(grid, window, pane);
    }
}

/// Settles each slot of `id` on what shows here: its front pane if it shows, else the first
/// tab that does, else the slot rests. A pulled-out pane's slot stays; untold, nothing moves.
fn settle(grid: &mut Windows, id: WindowId) -> Result<(), GridError> {
    settle_in(grid, id, None)
}

/// [`settle`] for the one slot `only` is in, or for every slot of the window.
fn settle_in(grid: &mut Windows, id: WindowId, only: Option<PaneId>) -> Result<(), GridError> {
    let thread = grid.shows.get(&id).cloned();
    if !grid.have.contains_key(&(id, thread)) {
        return Ok(());
    }
    let layout = &grid.window(id).ok_or(GridError::NoSuchWindow(id))?.layout;
    let here = |held: &PaneId| !layout.pulled(*held);
    let guest = |pane: PaneId| grid.origin_of(pane).is_some();
    let slots = layout.areas.iter().map(|(pane, _)| *pane).filter(here);
    let slots = slots.filter(|held| !guest(*held));
    let slots = slots.filter(|held| only.is_none_or(|only| layout.front(only) == Some(*held)));
    let next = |held: PaneId| {
        let shows = |pane: &PaneId| !layout.pulled(*pane) && grid.showing(id, *pane);
        let front = Some(held).filter(shows);
        (
            held,
            front.or_else(|| layout.stack(held).iter().copied().find(shows)),
        )
    };
    let slots: Vec<(PaneId, Option<PaneId>)> = slots.map(next).collect();
    let layout = &mut find(grid, id)?.layout;
    let mut bare = Vec::new();
    for (held, next) in slots {
        match next {
            None if !layout.is_away(held) => bare.push(held),
            None => {}
            Some(next) => {
                front(layout, next)?;
                if layout.is_resting(next) {
                    rejoin(layout, next)?;
                }
            }
        }
    }
    // The grid may close up round a pane only once another is out, so those left are tried again
    // while any goes. One it never can stays in.
    loop {
        let left = bare.len();
        bare.retain(|held| rest(layout, *held).is_err());
        if bare.is_empty() || bare.len() == left {
            break;
        }
    }
    Ok(())
}

/// A new pane of `kind`, numbered one past the highest there is.
fn add(grid: &mut Windows, kind: PaneKind) -> Result<PaneId, GridError> {
    let highest = grid.panes.iter().map(|pane| pane.id.0).max().unwrap_or(0);
    let id = highest.checked_add(1).map(PaneId).ok_or(GridError::Full)?;
    let (seated, scope, thing, unseen) = (false, Scope::Window, None, false);
    grid.panes.push(Pane {
        id,
        kind,
        seated,
        scope,
        thing,
        at: None,
        unseen,
    });
    Ok(id)
}

/// Whether `pane` is in no window and out of none: hidden, for any window to show again.
fn idle(grid: &Windows, pane: PaneId) -> bool {
    !grid.windows.iter().any(|window| window.layout.holds(pane))
}

fn hidden_idle(grid: &Windows, kind: PaneKind, thing: Option<&Address>) -> Option<PaneId> {
    grid.panes
        .iter()
        .filter(|pane| same_pane(pane, kind, thing))
        .map(|pane| pane.id)
        .find(|pane| idle(grid, *pane))
}

/// Takes `pane` out of the window it is drawn in, for good. A window left with no pane
/// goes too, unless panes are out of it and would have nowhere to come back to.
fn lift(grid: &mut Windows, pane: PaneId) -> Result<Vec<WindowOp>, GridError> {
    let from = grid.window_of(pane).ok_or(GridError::NoSuchPane(pane))?;
    let window = find(grid, from)?;
    if window.layout.docked().nth(1).is_some() {
        edit(grid, from, |layout| close(layout, pane))?;
        return Ok(Vec::new());
    }
    if !window.layout.away.is_empty() {
        return Err(GridError::LastPane(pane));
    }
    grid.windows.retain(|window| window.id != from);
    Ok(vec![WindowOp::Close(from)])
}

/// Keeps the window's arrangement as drawn under a name and the lowest number free.
fn keep(grid: &mut Windows, id: WindowId, name: &str) -> Result<(), GridError> {
    let name = named(name).ok_or(GridError::NoName)?;
    let numbers = FIRST_OWN..FIRST_OWN.saturating_add(MAX_OWN);
    let mut free = numbers
        .map(OwnId)
        .filter(|n| grid.own.iter().all(|kept| kept.id != *n));
    let number = free.next().ok_or(GridError::TooManyLayouts)?;
    let window = grid.window(id).ok_or(GridError::NoSuchWindow(id))?;
    let shape = Shape::of(&window.layout, |pane| grid.kind(pane));
    let shape = shape.ok_or(GridError::NotTiled)?;
    grid.own.push(Own {
        id: number,
        name,
        shape,
    });
    let window = find(grid, id)?;
    (window.saved, window.own) = (None, Some(number));
    Ok(())
}

/// Shows a saved layout in a window.
fn show(grid: &mut Windows, id: WindowId, slug: &str) -> Result<Vec<WindowOp>, GridError> {
    let saved = find_saved(slug).ok_or(GridError::NoSuchLayout)?;
    wear(grid, id, &saved.shape(), (Some(saved.slug), None))
}

/// Shows a layout in a window, marked as the one shown. Each slot goes to a pane of its kind
/// (drawn here, else out of here, else hidden, else new), which rests while its kind has nothing.
fn wear(
    grid: &mut Windows,
    id: WindowId,
    saved: &Shape,
    (slug, own): (Option<Slug>, Option<OwnId>),
) -> Result<Vec<WindowOp>, GridError> {
    let old = grid
        .window(id)
        .map(|window| window.layout.clone())
        .unwrap_or_default();
    let drawn = |pane: PaneId| old.docked().any(|(other, _)| other == pane);
    let here = |pane: PaneId| old.holds(pane);
    let mut seated: Vec<PaneId> = Vec::new();
    for (kind, _) in &saved.areas {
        // A pane about one thing is no seat of a layout: it stays the tab it was opened as.
        let free =
            |pane: &&Pane| pane.kind == *kind && pane.thing.is_none() && !seated.contains(&pane.id);
        let pick = |fits: &dyn Fn(PaneId) -> bool| {
            let found = grid.panes.iter().filter(free).find(|pane| fits(pane.id));
            found.map(|pane| pane.id)
        };
        let known = pick(&drawn)
            .or_else(|| pick(&here))
            .or_else(|| pick(&|pane| idle(grid, pane)));
        let pane = match known {
            Some(pane) => pane,
            None => add(grid, *kind)?,
        };
        seated.push(pane);
    }
    let seats: BTreeSet<PaneId> = seated.iter().copied().collect();
    let mut layout = saved.seat(seated);
    let guest = |pane: &PaneId| grid.origin_of(*pane).is_some() && layout.slot(*pane).is_none();
    if let Some(pane) = old.docked().map(|(pane, _)| pane).find(guest) {
        return Err(GridError::Stranded(pane));
    }
    let mut ops = Vec::new();
    let others: Vec<PaneId> = grid.panes.iter().map(|pane| pane.id).collect();
    let others: Vec<PaneId> = others.into_iter().filter(|pane| old.holds(*pane)).collect();
    for hole in old.away {
        // A layout that cannot close up round a pane that is out takes it back in.
        if hole.resting {
            // A resting pane the layout has no slot for is hidden; one it has rests on.
            rest(&mut layout, hole.pane).ok();
            continue;
        }
        match (layout.slot(hole.pane), leave(&mut layout, hole.pane)) {
            (None, _) => layout.away.push(hole),
            (Some(_), Ok(())) => {}
            (Some(_), Err(GridError::LastPane(pane))) => ops.extend(lift(grid, pane)?),
            (Some(_), Err(error)) => return Err(error),
        }
    }
    for pane in grid.panes.iter_mut() {
        pane.seated = pane.seated || seats.contains(&pane.id);
    }
    match find(grid, id) {
        Ok(window) => (window.layout, window.saved, window.own) = (layout, slug, own),
        Err(_) => {
            grid.windows.push(Window {
                id,
                layout,
                saved: slug,
                own,
                frame: None,
            });
            ops.push(WindowOp::Open(id));
        }
    }
    adopt(grid, id);
    settle(grid, id)?;
    opening::return_others(grid, id, &others)?;
    // A layout sets places only: what the person always opens comes again.
    let shown = grid.shows.get(&id).cloned();
    let has = grid.have.get(&(id, shown)).cloned().unwrap_or_default();
    arrivals(grid, id, has.into_iter().collect());
    Ok(ops)
}

/// Pulls `pane` out into a window of one. A pane already out of another window is a guest
/// where it is drawn: it leaves no slot behind there.
fn pull(grid: &mut Windows, pane: PaneId) -> Result<Vec<WindowOp>, GridError> {
    let from = grid.window_of(pane).ok_or(GridError::NoSuchPane(pane))?;
    let highest = grid
        .windows
        .iter()
        .map(|window| window.id.0)
        .max()
        .unwrap_or(0);
    let id = highest
        .checked_add(1)
        .map(WindowId)
        .ok_or(GridError::Full)?;
    let guest = grid.origin_of(pane).is_some();
    let layout = &mut find(grid, from)?.layout;
    if let Some(next) = next_tab(layout, pane).filter(|next| !layout.is_away(*next)) {
        // A tab pulled out leaves its slot to the next and keeps its place in the stack.
        front(layout, next)?;
        let (beside, resting) = (Vec::new(), false);
        layout.away.push(Hole {
            pane,
            beside,
            resting,
        });
        settle_in(grid, from, Some(next))?;
    } else {
        let out = |layout: &mut Layout| {
            if guest {
                close(layout, pane)
            } else {
                leave(layout, pane)
            }
        };
        edit(grid, from, out)?;
    }
    grid.windows.push(Window {
        id,
        layout: Layout::single(pane),
        saved: None,
        own: None,
        frame: None,
    });
    Ok(vec![WindowOp::Open(id)])
}

/// Docks a pulled-out `pane` back into the window it left.
fn dock(grid: &mut Windows, pane: PaneId) -> Result<Vec<WindowOp>, GridError> {
    let home = grid.origin_of(pane).ok_or(GridError::NoSuchPane(pane))?;
    let ops = lift(grid, pane)?;
    edit(grid, home, |layout| rejoin(layout, pane))?;
    // It is docked into the session shown now, which may not be the one it left.
    let shown = grid.shows.get(&home).cloned();
    let docked = grid.panes.iter_mut().find(|other| other.id == pane);
    if let Some(docked) = docked.filter(|docked| !docked.seated) {
        docked.scope.open(shown.as_ref());
    }
    Ok(ops)
}

/// Closes `pane` in the session its window shows when it is open in others too: it rests
/// here and keeps its slot for them. True when that was all there was to close.
fn shut_here(grid: &mut Windows, pane: PaneId) -> Result<bool, GridError> {
    let Some(window) = grid
        .window_of(pane)
        .filter(|_| grid.origin_of(pane).is_none())
    else {
        return Ok(false);
    };
    let shown = grid.shows.get(&window).cloned();
    if !grid.have.contains_key(&(window, shown.clone())) {
        return Ok(false);
    }
    let thread = session(shown.as_ref());
    let found = grid.panes.iter_mut().find(|other| other.id == pane);
    let Some(Scope::Sessions(list)) = found.filter(|pane| !pane.seated).map(|p| &mut p.scope)
    else {
        return Ok(false);
    };
    if !list.iter().any(|other| *other != thread) {
        return Ok(false);
    }
    list.retain(|other| *other != thread);
    settle_in(grid, window, Some(pane))?;
    Ok(true)
}

/// Closes `pane` for good: out of its window, out of the window it left, and forgotten. A
/// pane open in other sessions too only closes in this one.
pub(crate) fn shut(grid: &mut Windows, pane: PaneId) -> Result<Vec<WindowOp>, GridError> {
    if shut_here(grid, pane)? {
        return Ok(Vec::new());
    }
    // A tab among others: it goes, and the next one that shows here takes the slot.
    let mate = |grid: &Windows, window| close_tab(&grid.window(window)?.layout, pane);
    if let Some(window) = grid.home_of(pane)
        && let Some(mate) = mate(grid, window)
        && unstack(&mut find(grid, window)?.layout, pane)
    {
        grid.panes.retain(|other| other.id != pane);
        settle_in(grid, window, Some(mate))?;
        // The window keeps a pane in: its last tab here does not close while others are out.
        find(grid, window)?.layout.check()?;
        return Ok(Vec::new());
    }
    let home = grid.origin_of(pane);
    let ops = lift(grid, pane)?;
    if let Some(home) = home {
        edit(grid, home, |layout| close(layout, pane))?;
    }
    grid.panes.retain(|other| other.id != pane);
    Ok(ops)
}

mod opening;
mod room;
use opening::{arrivals, open, point, put, seat};

#[cfg(test)]
mod about;
#[cfg(test)]
mod bar;
#[cfg(test)]
mod beside;
#[cfg(test)]
mod carry;
#[cfg(test)]
mod dropped;
#[cfg(test)]
mod fill;
#[cfg(test)]
mod halves;
#[cfg(test)]
mod moved;
#[cfg(test)]
mod random;
#[cfg(test)]
mod resting;
#[cfg(test)]
mod rules;
#[cfg(test)]
mod sessions;
#[cfg(test)]
mod stacks;
#[cfg(test)]
mod tests;
