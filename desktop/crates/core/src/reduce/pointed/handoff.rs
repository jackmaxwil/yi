//! The model's hand-off: a command typed, not run, into a shell tab of the person's own, and
//! the word back to its worker once that shell ends.

use serde_json::Value;
use yi_types::acp::{AcpHandoffDone, AcpHandoffParams, AcpHandoffResult, HANDOFF_DONE_METHOD};

use crate::address::uri::Address;
use crate::feed::{FeedStatus, SourceCmd, TERMINAL, Table};
use crate::grid::step::{GridMsg, step};
use crate::grid::windows::Windows;
use crate::ids::{FeedId, PaneId, RowId, ThreadId};
use crate::kind::Kind;
use crate::model::Model;
use crate::msg::Effect;
use crate::pane::PaneKind;
use crate::wire::request::Request;

/// Invariant: the terminal pane numbers its own shells up from 1, so a hand-off's shell takes
/// an instance from the top half, which no pane's count reaches.
const FIRST_SHELL: u32 = 1 << 31;

/// Where a hand-off's shell stands, as far as its worker has been told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Told {
    Running,
    /// The person closed the pane first: the shell is hung up, its text still to come.
    Closing,
    Done,
}

/// One command handed to the person, in its own Terminal pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handoff {
    pub thread: ThreadId,
    /// The worker's number for it, which `_yi/handoff_done` names back.
    pub number: u64,
    /// What was typed at the prompt, `; exit` included.
    pub line: String,
    pub cwd: String,
    /// The shell's feed: the reducer names it, so its end is read without asking the pane.
    pub feed: FeedId,
    pub told: Told,
}

/// The thing a hand-off's pane is about: one hand-off of one session.
pub fn thing(thread: &ThreadId, number: u64) -> Option<Address> {
    let address = Address::new(Kind::Thread, thread.as_str()).ok()?;
    let address = address.part(format!("handoff-{number}"));
    address.part_text().is_some().then_some(address)
}

/// The hand-off a pane shows, when it is a hand-off's pane.
pub fn of_pane(model: &Model, pane: PaneId) -> Option<&Handoff> {
    let thing = model.grid.thing(pane)?;
    let number: u64 = thing.part_text()?.strip_prefix("handoff-")?.parse().ok()?;
    let thread = ThreadId::new(thing.id());
    let mut handoffs = model.wire.handoffs.iter();
    handoffs.find(|handoff| handoff.thread == thread && handoff.number == number)
}

/// The hand-off whose shell is `feed`, and the pane that shows it.
pub fn of_feed(model: &Model, feed: FeedId) -> Option<(&Handoff, PaneId)> {
    let handoff = model.wire.handoffs.iter().find(|h| h.feed == feed)?;
    let thing = thing(&handoff.thread, handoff.number)?;
    let pane = model.grid.panes_about(PaneKind::Terminal, &thing).next()?;
    Some((handoff, pane))
}

fn not_opened(note: &str) -> AcpHandoffResult {
    AcpHandoffResult {
        opened: false,
        note: Some(note.to_owned()),
    }
}

/// Opens the hand-off's pane in front of the window that shows its session and types the line
/// into a new shell there, with no Enter: the person runs it.
fn open(
    model: &mut Model,
    params: &AcpHandoffParams,
    effects: &mut Vec<Effect>,
) -> AcpHandoffResult {
    let thread = ThreadId::new(params.session_id.as_str());
    let mut shows = model.grid.shows.iter();
    let Some(window) = shows
        .find(|(_, shown)| **shown == thread)
        .map(|(id, _)| *id)
    else {
        return not_opened("That session is not on screen.");
    };
    let Some(thing) = thing(&thread, params.handoff) else {
        return not_opened("The session's name is no address.");
    };
    model.grid.rules = model.settings.opens();
    let kind = PaneKind::Terminal;
    let point = GridMsg::Point {
        window,
        kind,
        thing: thing.clone(),
        front: true,
    };
    effects.extend(step(&mut model.grid, point));
    if model.grid.about_in(window, kind, &thing).is_none() {
        return not_opened("There is no room for another pane.");
    }
    let feed = TERMINAL.instance(FIRST_SHELL.saturating_add(model.wire.handed));
    model.wire.handed = model.wire.handed.saturating_add(1);
    model.wire.handoffs.push(Handoff {
        thread,
        number: params.handoff,
        line: params.line.clone(),
        cwd: params.cwd.clone(),
        feed,
        told: Told::Running,
    });
    let typed = SourceCmd::Input(params.line.clone().into_bytes());
    effects.push(Effect::Source(feed, typed));
    AcpHandoffResult {
        opened: true,
        note: None,
    }
}

/// Carries out one hand-off and answers it under the id the server gave.
pub(crate) fn answer(model: &mut Model, id: &Value, params: &AcpHandoffParams) -> Vec<Effect> {
    let mut effects = Vec::new();
    let result = open(model, params, &mut effects);
    let result = serde_json::to_value(result).unwrap_or_default();
    effects.push(Effect::Wire(Request::answer(id, result)));
    effects
}

fn shown(grid: &Windows, handoff: &Handoff) -> bool {
    let thing = thing(&handoff.thread, handoff.number);
    thing.is_some_and(|thing| {
        grid.panes_about(PaneKind::Terminal, &thing)
            .next()
            .is_some()
    })
}

/// Tells each worker once that its hand-off ended: the shell's exit row came, or the person
/// closed the pane first. A closed pane's shell is hung up and told of once its text comes.
pub fn settle(model: &mut Model) -> Vec<Effect> {
    let Model {
        wire,
        tables,
        grid,
        now,
        ..
    } = model;
    let mut effects = Vec::new();
    let mut ended = Vec::new();
    for handoff in &mut wire.handoffs {
        let table = tables.get(handoff.feed);
        let exit = table.and_then(|table| table.find(&RowId::new("shell")));
        let exit_code = match (handoff.told, exit) {
            (Told::Done, _) | (Told::Closing, None) => continue,
            (Told::Running, Some(row)) => row.words("exit").and_then(|code| code.parse().ok()),
            (Told::Closing, Some(_)) => None,
            (Told::Running, None) if shown(grid, handoff) => continue,
            (Told::Running, None) => {
                let status = table.map(Table::status);
                if matches!(status, Some(FeedStatus::Live | FeedStatus::Empty)) {
                    effects.push(Effect::Source(handoff.feed, SourceCmd::Close));
                    handoff.told = Told::Closing;
                    continue;
                }
                None
            }
        };
        handoff.told = Told::Done;
        let output = exit.and_then(|row| row.words("output"));
        ended.push(AcpHandoffDone {
            session_id: handoff.thread.as_str().to_owned(),
            handoff: handoff.number,
            exit_code,
            output: output.unwrap_or_default().to_owned(),
        });
    }
    let mut out = Vec::new();
    for told in ended {
        let at = wire.clock(*now);
        let params = serde_json::to_value(told).unwrap_or_default();
        wire.call(HANDOFF_DONE_METHOD, params, at, &mut out);
    }
    wire.handoffs
        .retain(|handoff| handoff.told != Told::Done || shown(grid, handoff));
    effects.extend(out.into_iter().map(Effect::Wire));
    effects
}
