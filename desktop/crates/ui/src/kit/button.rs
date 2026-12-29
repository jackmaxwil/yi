//! Button: plain, primary, ghost; presses in and springs back (record 1.6.1, 1.8).

use rune::{Cursor, El, Shadow, TextStyle, Tx, row, text};
use yd_core::tokens::Tokens;

use crate::kit::key_hint::key_hint_in;
use crate::theme::look::{LABEL, NONE, colour};
use crate::theme::scale::{HIT, MEDIUM, ON_PRIMARY, PRESS, RADIUS_BUTTON, SHADOW_BUTTON};
use crate::win::Win;

/// 10.5 at weight 500.
pub const WORDS: TextStyle = TextStyle {
    weight: MEDIUM,
    ..LABEL
};

/// Press-in: scale .95 and the brightness drop, both springing back on release.
pub const PRESS_SCALE: f32 = 0.95;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    Plain,
    Primary,
    Ghost,
}

/// A 20 tall button, or as tall as a finger needs; a keyboard hint rides at .55 in the button's own
/// ink, and a finger's theme, which has no keys to press, draws none. The caller adds the handler.
pub fn button(tokens: &Tokens, kind: Button, label: &str, hint: Option<&str>) -> El {
    shaped(tokens, kind, label, hint, false)
}

/// [`button`] whose words wrap when its row is narrower than they are, so none is cut.
pub fn wrapping(tokens: &Tokens, kind: Button, label: &str, hint: Option<&str>) -> El {
    shaped(tokens, kind, label, hint, true)
}

/// `el` as the button that puts a touch screen's keyboard away.
pub fn hides_keyboard(el: El) -> El {
    el.label("Hide the keyboard")
        .on_press(|_: &mut Win, tx: &mut Tx| tx.blur())
}

/// `el` no smaller either way than a finger needs. A Mac's theme asks nothing, and `el` is
/// returned as it came.
pub fn finger(el: El, tokens: &Tokens) -> El {
    match HIT.of(tokens) {
        hit if hit > 0.0 => el.min_h(hit).min_w(hit),
        _ => el,
    }
}

/// `face`, a button named `name`, as one that cannot be pressed now, with the reason it gives.
pub fn off(face: El, name: &str, why: &str) -> El {
    face.role("button")
        .disabled(true)
        .cursor(Cursor::Default)
        .opacity(0.5)
        .label(format!("{name}: {why}"))
}

/// The reasons beside a row of buttons, each said once.
pub fn reasons(whys: impl IntoIterator<Item = &'static str>) -> Option<String> {
    let mut said: Vec<&str> = Vec::new();
    for why in whys {
        if !said.contains(&why) {
            said.push(why);
        }
    }
    (!said.is_empty()).then(|| said.join(" · "))
}

fn shaped(tokens: &Tokens, kind: Button, label: &str, hint: Option<&str>, wraps: bool) -> El {
    let (fill, line, ink) = match kind {
        Button::Plain => (tokens.panel, tokens.control_line, tokens.fg),
        Button::Primary => (tokens.fg, tokens.fg, ON_PRIMARY.of(tokens)),
        Button::Ghost => (NONE, NONE, tokens.dim),
    };
    let words = text(label).font(WORDS).color(colour(ink));
    let hit = HIT.of(tokens);
    let tall = hit.max(20.0);
    let (words, body) = match wraps {
        true => (
            words.wrap().min_w(0.0).shrink(),
            row().min_h(tall).min_w(hit).shrink().py(2.0),
        ),
        false if hit > 0.0 => (words, row().h(tall).min_w(hit).justify_center()),
        false => (words, row().h(tall)),
    };
    let body = body
        .px(7.0)
        .gap(6.0)
        .center_y()
        .radius(RADIUS_BUTTON.of(tokens))
        .fill(colour(fill))
        .border(1.0, colour(line))
        .cursor(Cursor::Pointer)
        .press(colour(PRESS.of(tokens)))
        .press_scale(PRESS_SCALE)
        .child(words)
        .children(
            hint.and_then(|keys| key_hint_in(tokens, ink, ink, keys))
                .map(|cap| cap.opacity(0.55)),
        );
    match kind {
        Button::Plain | Button::Primary => body.box_shadow(Shadow {
            y: 1.0,
            blur: 2.0,
            color: colour(SHADOW_BUTTON.of(tokens)),
            ..Shadow::default()
        }),
        Button::Ghost => body,
    }
}
