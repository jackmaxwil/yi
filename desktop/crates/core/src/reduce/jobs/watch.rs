//! Watch panes: a background job's output, read from its session's worker a slice at a time.

use std::borrow::Cow;

use serde_json::json;
use yi_types::acp::{AcpJobOutput, JOB_OUTPUT_METHOD};
use yi_types::event::AgentEvent;
use yi_types::job;

use crate::address::uri::Address;
use crate::grid::step::{GridMsg, step};
use crate::grid::windows::Windows;
use crate::ids::{Millis, PaneId, SettingKey, ThreadId, WindowId};
use crate::kind::Kind;
use crate::model::Model;
use crate::msg::Effect;
use crate::pane::PaneKind;
use crate::reduce::state::Link;
use crate::settings::schema::{Control, Setting, SettingValue, Store};
use crate::wire::frame::Kept;

/// A running job is read again this long after its last read was answered.
pub const POLL: Millis = Millis(300);
/// The most lines of a job's output a watch keeps and draws, the last ones.
// ponytail: a line a row; a virtual list if a person wants the whole log.
pub const MAX_LINES: usize = 1_000;
/// The most bytes a watch keeps: output with no line break (progress redrawn with `\r`) never
/// reaches [`MAX_LINES`], so the head past this many bytes is let go and counted in `dropped`.
pub const MAX_BYTES: usize = 1 << 20;

pub const AUTO: &str = "terminal.watch";
pub const ROW: Setting = Setting {
    key: SettingKey::fixed(AUTO),
    group: Cow::Borrowed("Terminal"),
    name: Cow::Borrowed("Watch commands"),
    description: Cow::Borrowed(
        "A command the agent moves to the background opens a quiet tab of its output.",
    ),
    control: Control::Toggle,
    store: Store::App,
    default: Some(SettingValue::Flag(false)),
    value: None,
};

/// One job of one session, as a watch names it.
pub type Watched = (ThreadId, u64);

/// What a watch pane shows of its job, and where its reading stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Watch {
    pub command: String,
    /// The output read so far, its last [`MAX_LINES`] lines.
    pub text: String,
    /// Lines let go off the front at [`MAX_LINES`].
    pub cut: u64,
    /// Bytes the worker let go before they were read.
    pub dropped: u64,
    /// `exited <code>`, `killed`, or why the job can no longer be read.
    pub ended: Option<String>,
    next: u64,
    asked: Option<Millis>,
    waiting: bool,
}

impl Watch {
    /// A read's answer: the text added, the offset to ask from next, the end once it settled.
    pub(crate) fn read(&mut self, output: AcpJobOutput, at: Millis) {
        self.text.push_str(&output.text.replace("\r\n", "\n"));
        let over = self.text.lines().count().saturating_sub(MAX_LINES);
        let last = over.checked_sub(1);
        let end = last.and_then(|last| self.text.match_indices('\n').nth(last));
        if let Some(rest) = end.and_then(|(end, _)| self.text.get(end.saturating_add(1)..)) {
            self.text = rest.to_owned();
            self.cut = self
                .cut
                .saturating_add(u64::try_from(over).unwrap_or(u64::MAX));
        }
        let mut over = self.text.len().saturating_sub(MAX_BYTES);
        while over < self.text.len() && !self.text.is_char_boundary(over) {
            over = over.saturating_add(1);
        }
        self.text.drain(..over);
        (self.command, self.next) = (output.command, output.next);
        let gone = u64::try_from(over).unwrap_or(u64::MAX);
        self.dropped = self
            .dropped
            .saturating_add(output.dropped)
            .saturating_add(gone);
        if output.done {
            let code = output.exit_code.map(|code| format!("exited {code}"));
            self.ended
                .get_or_insert(code.unwrap_or_else(|| "killed".to_owned()));
        }
        (self.asked, self.waiting) = (Some(at), false);
    }

    /// The worker holds no such job: nothing more will be read.
    pub(crate) fn lost(&mut self, why: &str) {
        self.ended.get_or_insert_with(|| why.to_owned());
        self.waiting = false;
    }

    /// The read got no answer: the next poll asks again.
    pub(crate) fn retry(&mut self, at: Millis) {
        (self.asked, self.waiting) = (Some(at), false);
    }
}

/// The thing a watch pane is about: one job of one session.
pub fn thing(thread: &ThreadId, job: u64) -> Option<Address> {
    let address = Address::new(Kind::Thread, thread.as_str()).ok()?;
    let address = address.part(format!("job-{job}"));
    address.part_text().is_some().then_some(address)
}

/// The session and job a pane's thing names, when it is a watch's.
pub fn about(thing: &Address) -> Option<Watched> {
    let job = thing.part_text()?.strip_prefix("job-")?.parse().ok()?;
    (thing.kind() == Kind::Thread).then(|| (ThreadId::new(thing.id()), job))
}

/// The job a command the agent just moved to the background became.
pub(crate) fn backgrounded(event: &Kept<AgentEvent>) -> Option<u64> {
    let Kept::Known(AgentEvent::ToolExecutionEnd { result, .. }) = event else {
        return None;
    };
    let details = &result.details;
    job::became(details).then(|| details.get("job")?.as_u64())?
}

/// The watch pane of `watched` in `window`: the one it holds, else a quiet tab where the
/// terminal goes. It comes in front only with `front`. None when there is no room.
pub(crate) fn open(
    model: &mut Model,
    window: WindowId,
    watched: Watched,
    front: bool,
) -> (Vec<Effect>, Option<PaneId>) {
    let Some(thing) = thing(&watched.0, watched.1) else {
        return (Vec::new(), None);
    };
    model.wire.watches.entry(watched).or_default();
    model.grid.rules = model.settings.opens();
    let kind = PaneKind::Terminal;
    let point = GridMsg::Point {
        window,
        kind,
        thing: thing.clone(),
        front,
    };
    let effects = step(&mut model.grid, point);
    (effects, model.grid.about_in(window, kind, &thing))
}

/// With the person's setting on, each command that moved to the background opens its watch
/// quietly in a window that shows its session.
pub(crate) fn arrive(model: &mut Model) -> Vec<Effect> {
    let moved = std::mem::take(&mut model.wire.backgrounded);
    if model.settings.value(AUTO) != Some(&SettingValue::Flag(true)) {
        return Vec::new();
    }
    let mut effects = Vec::new();
    for (thread, job) in moved {
        let mut shows = model.grid.shows.iter();
        let window = shows
            .find(|(_, shown)| **shown == thread)
            .map(|(id, _)| *id);
        if let Some(window) = window {
            effects.extend(open(model, window, (thread, job), false).0);
        }
    }
    effects
}

fn shown(grid: &Windows, (thread, job): &Watched) -> bool {
    let thing = thing(thread, *job);
    thing.is_some_and(|thing| {
        grid.panes_about(PaneKind::Terminal, &thing)
            .next()
            .is_some()
    })
}

/// Each watch that may be read, and how long until it is: only on a live link, never while a
/// read waits for its answer or after the job settled, and never with its pane closed.
fn waits(model: &Model, now: Millis) -> impl Iterator<Item = (&Watched, u64)> {
    let up = matches!(model.wire.link, Link::Up { .. });
    let readable = move |(watched, watch): &(&Watched, &Watch)| {
        up && watch.ended.is_none() && !watch.waiting && shown(&model.grid, watched)
    };
    let rest = move |at: Millis| POLL.0.saturating_sub(now.0.saturating_sub(at.0));
    let watches = model.wire.watches.iter().filter(readable);
    watches.map(move |(watched, watch)| (watched, watch.asked.map_or(0, rest)))
}

/// How long until a watch is read next, at `now`; none while no watch would be.
pub fn due(model: &Model, now: Millis) -> Option<Millis> {
    waits(model, now).map(|(_, wait)| wait).min().map(Millis)
}

/// Asks each due watch's worker for what its job printed since the last read; a watch whose
/// pane closed is let go.
pub(crate) fn pump(model: &mut Model) -> Vec<Effect> {
    let grid = &model.grid;
    model.wire.watches.retain(|watched, _| shown(grid, watched));
    let now = model.now;
    let due = waits(model, now).filter(|(_, wait)| *wait == 0);
    let due: Vec<Watched> = due.map(|(watched, _)| watched.clone()).collect();
    if due.is_empty() {
        return Vec::new();
    }
    let at = model.wire.clock(now);
    let mut out = Vec::new();
    for watched in due {
        let Some(watch) = model.wire.watches.get_mut(&watched) else {
            continue;
        };
        (watch.asked, watch.waiting) = (Some(at), true);
        let (thread, job) = watched;
        let params = json!({"sessionId": thread.as_str(), "job": job, "since": watch.next});
        model.wire.call(JOB_OUTPUT_METHOD, params, at, &mut out);
    }
    out.into_iter().map(Effect::Wire).collect()
}
