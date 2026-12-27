//! The pane's scenes: the paused stop of the mockup's frame 8, and how the pane stands without
//! one. A server's notices put each there, so what shows is the reducer's own state.

use yd_core::ids::{RowId, ThreadId};
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::debug::{
    AcpDebugChanged, Breakpoint, DebugAsk, DebugLaunch, DebugLine, DebugRole, DebugState,
    DebugStatus, stand_in,
};
use yd_ui::list::state::Lists;
use yd_ui::pane::{SCENE_PANE, Scene, Stage};
use yd_ui::theme::scale::phone;
use yd_ui::win::Hub;

use crate::code_view::edit::scenes::{THREAD, opened};
use crate::debugger::desc::VARIABLES_PART;

pub(super) const SCENES: &[Scene] = &[
    scene("debugger/mockup", paused),
    scene("debugger/not-started", idle),
    scene("debugger/missing", missing),
    scene("debugger/running", running),
    scene("debugger/older", older),
    scene("debugger/cut", cut),
    scene("debugger/mockup-phone", |hub| {
        paused(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
    scene("debugger/not-started-phone", |hub| {
        idle(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
];

const fn scene(name: &'static str, setup: fn(&mut Hub)) -> Scene {
    Scene {
        name,
        stage: Stage::Pane(PaneKind::Debugger),
        setup,
    }
}

/// The chat of the scenes.
pub(crate) fn thread() -> ThreadId {
    ThreadId::new(THREAD)
}

/// The mockup's stop, as a server tells of it.
pub(crate) fn stop() -> AcpDebugChanged {
    stand_in::read(include_str!("sample/paused.json"))
}

/// A chat whose debugger did what `changed` says.
fn told(hub: &mut Hub, changed: &AcpDebugChanged) {
    drop(opened(hub, ""));
    stand_in::told(&mut hub.model, &thread(), changed);
}

/// Frame 8's left pane: stopped at breakpoint 2 on line 18 with `tokens` open.
fn paused(hub: &mut Hub) {
    told(hub, &stop());
    if let Some(lists) = hub.panes.get_mut::<Lists>(Some(SCENE_PANE)) {
        let open = RowId::new("var:self.tokens");
        lists.list_mut(VARIABLES_PART).set_open(Some(open));
    }
}

/// How a debugger stands with no program, its breakpoints kept.
pub(crate) fn stands(status: DebugStatus) -> DebugState {
    let stop = stop().state.unwrap_or_default();
    DebugState {
        began: stop.began,
        rev: 1,
        root: stop.root,
        breakpoints: stop.breakpoints,
        status,
        ..DebugState::default()
    }
}

fn noticed(state: DebugState) -> AcpDebugChanged {
    AcpDebugChanged {
        state: Some(Box::new(state)),
        ..AcpDebugChanged::default()
    }
}

fn idle(hub: &mut Hub) {
    told(hub, &noticed(stands(DebugStatus::Idle)));
}

fn missing(hub: &mut Hub) {
    let why = "Python needs debugpy in this project. Install it with:\n.venv/bin/python -m pip install debugpy";
    let state = DebugState {
        adapter: "debugpy".to_owned(),
        program: "seed.py".to_owned(),
        reason: why.to_owned(),
        launch: Some(DebugLaunch {
            program: "tools/seed.py".to_owned(),
            args: vec!["--left".to_owned(), "3".to_owned()],
            ..DebugLaunch::default()
        }),
        ..stands(DebugStatus::Missing)
    };
    told(hub, &noticed(state));
}

fn running(hub: &mut Hub) {
    let mut stop = stop();
    if let Some(state) = &mut stop.state {
        state.status = DebugStatus::Running;
        state.reason.clear();
        state.threads.iter_mut().for_each(|one| one.paused = false);
        state.frames.clear();
        state.variables.clear();
        state.watches.clear();
    }
    told(hub, &stop);
}

/// A stop with more frames, values and output than are sent at once.
fn cut(hub: &mut Hub) {
    let mut stop = stop();
    if let Some(state) = &mut stop.state {
        (state.frames_total, state.variables_total) = (Some(250), Some(140));
        if let Some(own) = state.variables.first_mut() {
            own.total = Some(1_000);
        }
    }
    let lines = (9_001..=9_500).map(|n| DebugLine {
        n,
        role: DebugRole::Output,
        text: "took one".to_owned(),
    });
    stop.lines = lines.collect();
    told(hub, &stop);
}

/// A server that predates the debugger answers the pane's first ask.
fn older(hub: &mut Hub) {
    drop(opened(hub, ""));
    let look = step(
        &mut hub.model,
        Msg::Debug(thread(), Box::new(DebugAsk::Look)),
    );
    stand_in::answer(&mut hub.model, &look, Err(-32601));
}

/// The file the program stands in, one of every kind of breakpoint beside its lines.
pub(crate) fn marked(hub: &mut Hub) {
    drop(opened(hub, ""));
    marks(hub);
}

pub(crate) fn marks(hub: &mut Hub) {
    let mut stop = stop();
    if let Some(state) = &mut stop.state {
        let on = |line| Breakpoint {
            path: "/work/atlas-api/src/middleware/rate_limit.rs".to_owned(),
            line,
            ..Breakpoint::default()
        };
        state.breakpoints.extend([
            Breakpoint {
                log: Some("take {now}".to_owned()),
                ..on(7)
            },
            Breakpoint {
                off: true,
                ..on(21)
            },
        ]);
    }
    stand_in::told(&mut hub.model, &thread(), &stop);
}
