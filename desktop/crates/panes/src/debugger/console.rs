//! What the program and its adapter wrote, following the tail, and the line that evaluates.

use rune::{Color, El, ScrollSpec, TextStyle, col, row, text};
use yd_core::reduce::debug::{DebugLine, DebugRole, DebugView};
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{CODE_LINE, colour, white};
use yd_ui::theme::scale::CONSOLE;

use super::fields::{self, EVAL};

pub const HEIGHT: f32 = 92.0;
const PROMPT: TextStyle = TextStyle {
    weight: 500.0,
    ..CODE_LINE
};

/// `(lldb)` for the adapter that runs the program.
fn prompt(adapter: &str) -> String {
    match adapter.trim() {
        "" => "(debug)".to_owned(),
        name => format!("({})", name.to_lowercase()),
    }
}

/// The console, `height` tall, or as tall as its lines in a pane that scrolls as one.
pub fn view(pane: &PaneCx<'_>, key: &str, view: &DebugView, height: Option<f32>) -> El {
    let tokens = pane.tokens();
    let key = format!("{key}.console");
    let prompt = prompt(&view.state.adapter);
    let (dim, bad, accent) = (
        colour(tokens.dim),
        colour(tokens.bad),
        colour(tokens.accent),
    );
    let words = |said: &str, ink: Color| {
        let said = text(said.to_owned()).font(CODE_LINE).color(ink);
        said.wrap_anywhere().selectable(true).grow(1.0).min_w(0.0)
    };
    let asked = || text(prompt.clone()).font(PROMPT).color(accent);
    let line = |line: &DebugLine| {
        let drawn = row().key(format!("{key}.out:{}", line.n)).w_full().gap(6.0);
        match line.role {
            DebugRole::Input => drawn.child(asked()).child(words(&line.text, dim)),
            DebugRole::Error => drawn.child(words(&line.text, bad)),
            DebugRole::Output | DebugRole::Other(_) => drawn.child(words(&line.text, dim)),
        }
    };
    let cut = view.cut().map(|said| words(&said, colour(tokens.faint)));
    let typing = row()
        .key(format!("{key}.prompt"))
        .w_full()
        .min_h(16.0)
        .gap(6.0)
        .center_y()
        .child(asked())
        .child(fields::input(pane, EVAL, "Debugger console", "Evaluate"));
    let lines = col()
        .key(format!("{key}.lines"))
        .w_full()
        .children(cut)
        .children(view.lines().map(line))
        .child(typing);
    let lines = match height {
        Some(_) => lines
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec { stick_bottom: true }),
        None => lines,
    };
    let frame = col()
        .key(key)
        .w_full()
        .px(8.0)
        .py(4.0)
        .fill(colour(CONSOLE.of(tokens)))
        .border_sides([1.0, 0.0, 0.0, 0.0], colour(white(tokens.inner_lines)))
        .clip_rounded(0.0)
        .child(lines);
    match height {
        Some(height) => frame.h(height),
        None => frame,
    }
}
