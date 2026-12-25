//! What the header says of the run, and what each control asks while it stands so.

use yd_core::reduce::debug::{DebugAsk, DebugState, DebugStatus};

/// The six controls of the header, in the order it draws them. The first pauses a program that
/// runs and lets go one that is paused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Go,
    StepOver,
    StepIn,
    StepOut,
    Restart,
    Stop,
}

/// What `control` asks of a program that stands as `status` says, when it can be asked.
pub fn asks(control: Control, status: &DebugStatus) -> Option<DebugAsk> {
    let ask = match control {
        Control::Go if *status == DebugStatus::Running => DebugAsk::Pause,
        Control::Go => DebugAsk::Continue,
        Control::StepOver => DebugAsk::Over,
        Control::StepIn => DebugAsk::Into,
        Control::StepOut => DebugAsk::Out,
        Control::Restart => DebugAsk::Restart,
        Control::Stop => DebugAsk::Stop,
    };
    status.takes(&ask).then_some(ask)
}

/// What the header says after the program: its number in dim, `pid 48213 · `, then where it
/// stands, `paused at a breakpoint`.
pub fn headline(state: &DebugState) -> (String, String) {
    let first = state.reason.lines().next().unwrap_or_default().trim();
    let stands = match (&state.status, first) {
        (DebugStatus::Idle, _) => "not started".to_owned(),
        (DebugStatus::Missing, _) => "debugger not installed".to_owned(),
        (DebugStatus::Paused, "breakpoint") => "paused at a breakpoint".to_owned(),
        (DebugStatus::Paused, "step") => "paused after a step".to_owned(),
        (DebugStatus::Paused, "" | "pause") => "paused".to_owned(),
        (DebugStatus::Failed, _) => "could not go on".to_owned(),
        (status, "") => status.word().to_owned(),
        (status, why) => format!("{}: {why}", status.word()),
    };
    let pid = state.pid.map(|pid| format!("pid {pid} · "));
    (pid.unwrap_or_default(), stands)
}

/// The pane's facts on the tab bar: `pid 48213 · 5 threads`.
pub fn meta(state: &DebugState) -> String {
    let pid = state.pid.map(|pid| format!("pid {pid}"));
    let shown = u64::try_from(state.threads.len()).unwrap_or(u64::MAX);
    let threads = match state.threads_total.unwrap_or(shown) {
        0 => None,
        1 => Some("1 thread".to_owned()),
        many => Some(format!("{many} threads")),
    };
    let facts: Vec<String> = pid.into_iter().chain(threads).collect();
    facts.join(" · ")
}
