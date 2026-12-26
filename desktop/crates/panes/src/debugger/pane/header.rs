//! The header: the adapter in use, the program, where it stands, and the six controls.

use rune::{Cursor, El, TextStyle, Tx, row, text};
use yd_core::command::table::{Run, Target};
use yd_core::command::tools::debug;
use yd_core::ids::{CommandId, PaneId};
use yd_core::reduce::debug::{DebugState, DebugStatus};
use yd_core::row::Tone;
use yd_core::tokens::Tokens;
use yd_ui::kit::bars::{LEAD, header};
use yd_ui::menu::command_box;
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{LABEL, colour, tone};
use yd_ui::theme::scale::{HIT, ON_OK, PRESS, RADIUS_CHIP, RADIUS_HINT, SEGMENT_ON};
use yd_ui::win::Win;

use super::session::{Control, asks, stands};

/// The most a narrow bar gives to where the program stands, over the program's name.
const STANDS: f32 = 200.0;
const GLYPH: TextStyle = TextStyle::new(9.5, 400.0);

/// Glyph, words for the tooltip, the command, and the key part.
const CONTROLS: [(Control, &str, &str, CommandId, &str); 6] = [
    (Control::Go, "▶", "Continue", debug::CONTINUE, "continue"),
    (
        Control::StepOver,
        "↷",
        "Step over",
        debug::STEP_OVER,
        "step-over",
    ),
    (Control::StepIn, "↓", "Step in", debug::STEP_IN, "step-in"),
    (
        Control::StepOut,
        "↑",
        "Step out",
        debug::STEP_OUT,
        "step-out",
    ),
    (Control::Restart, "⟲", "Restart", debug::RESTART, "restart"),
    (Control::Stop, "■", "Stop", debug::STOP, "stop"),
];

/// The adapter that runs the program, once one does.
fn adapter(tokens: &Tokens, key: &str, state: &DebugState) -> Option<El> {
    let name = Some(&state.adapter).filter(|name| !name.is_empty())?;
    let chip = row()
        .key(format!("{key}.adapter"))
        .h(17.0)
        .px(7.0)
        .center()
        .radius(RADIUS_CHIP.of(tokens))
        .fill(colour(SEGMENT_ON.of(tokens)))
        .child(text(name.clone()).font(LABEL).color(colour(tokens.fg)));
    Some(chip)
}

fn control(
    pane: &PaneCx<'_>,
    key: &str,
    state: &DebugState,
    (which, glyph, words, command, slug): (Control, &str, &str, CommandId, &str),
) -> El {
    let tokens = pane.tokens();
    let running = which == Control::Go && state.status == DebugStatus::Running;
    let (glyph, words, command, slug) = match running {
        true => ("⏸", "Pause", debug::PAUSE, "pause"),
        false => (glyph, words, command, slug),
    };
    let (fill, ink) = match which {
        Control::Go if !running => (tokens.ok, ON_OK.of(tokens)),
        Control::Stop => (tokens.raised, tokens.bad),
        _ => (tokens.raised, tokens.fg),
    };
    let hit = HIT.of(tokens);
    let mut face = row()
        .key(format!("{key}.control.{slug}"))
        .w(20.0_f32.max(hit))
        .h(16.0_f32.max(hit))
        .center()
        .radius(RADIUS_HINT.of(tokens))
        .fill(colour(fill))
        .help(words)
        .label(words)
        .child(text(glyph.to_owned()).font(GLYPH).color(colour(ink)));
    if asks(which, &state.status).is_none() {
        return face.opacity(0.35).disabled(true);
    }
    let id: PaneId = pane.pane;
    face = face.cursor(Cursor::Pointer).press(colour(PRESS.of(tokens)));
    face.on_press(move |win: &mut Win, tx: &mut Tx| {
        command_box::run(win, tx, Run::new(command).on(Target::Pane(id)));
    })
}

/// The header, one bar when `wide`; else the controls on a line of their own under it.
pub fn view(pane: &PaneCx<'_>, key: &str, state: &DebugState, wide: bool) -> Vec<El> {
    let tokens = pane.tokens();
    let ink = match state.status {
        DebugStatus::Paused => tone(tokens, Tone::Need),
        DebugStatus::Failed | DebugStatus::Missing => tone(tokens, Tone::Bad),
        _ => tokens.dim,
    };
    let mut left: Vec<El> = adapter(tokens, key, state).into_iter().collect();
    left.push(
        text(state.program.clone())
            .font(LEAD)
            .color(colour(tokens.fg))
            .truncate(),
    );
    let said = |words: String, ink| text(words).font(LABEL).color(colour(ink));
    // The number needs the room of a wide bar; what parts the two goes with the words after it.
    left.push(match state.pid.filter(|_| wide) {
        Some(pid) => row()
            .min_w(0.0)
            .child(said(format!("pid {pid}"), tokens.dim))
            .child(said(format!(" · {}", stands(state)), ink).truncate()),
        None => said(stands(state), ink).max_w(STANDS).truncate(),
    });
    let controls = CONTROLS.map(|at| control(pane, key, state, at));
    if wide {
        let bar = header(tokens, left, controls.into());
        return vec![bar.key(format!("{key}.pane-header"))];
    }
    let line = row()
        .key(format!("{key}.controls"))
        .w_full()
        .px(tokens.gutter)
        .py(6.0)
        .gap(6.0)
        .center_y()
        .children(controls.into_iter().map(|control| control.grow(1.0)));
    let bar = header(tokens, left, Vec::new());
    vec![bar.key(format!("{key}.pane-header")), line]
}
