//! The box round the composer's words: a Mac's, with its chips under the words, and a phone's,
//! which floats on the screen with its buttons a finger tall.

use rune::{El, auto_grow, col, row, spacer};
use yd_ui::theme::look::colour;
use yd_ui::theme::scale::{COMPOSER, COMPOSER_PANE, HIT, LINE_MENU, RADIUS_COMPOSER};

use super::{Composer, Form, Send};

/// The corners of a phone's box: half its height at one line, as a message field's are.
const ROUND: f32 = 19.0;

impl Composer<'_> {
    /// `field` in the box, `lines` tall before it scrolls; `typing` while it has the keyboard.
    pub(super) fn boxed(&self, field: El, lines: usize, typing: bool) -> El {
        let tokens = self.tokens;
        let hit = HIT.of(tokens);
        let frame = col().key(format!("{}.composer", self.key)).w_full();
        let field = auto_grow(field, 1, lines);
        let frame = match self.form {
            Form::Pane if hit > 0.0 => frame
                .px(4.0)
                .py(3.0)
                .radius(ROUND)
                .fill(colour(COMPOSER.of(tokens)))
                .border(1.0, colour(LINE_MENU.of(tokens))),
            Form::Pane => frame
                .pl(6.0)
                .pr(5.0)
                .py(4.0)
                .radius(9.0)
                .fill(colour(COMPOSER_PANE.of(tokens))),
            Form::Reading { gap } => frame
                .pt(11.0)
                .px(12.0)
                .pb(10.0)
                .gap(gap)
                .radius(RADIUS_COMPOSER.of(tokens))
                .fill(colour(COMPOSER.of(tokens)))
                .border(1.0, colour(LINE_MENU.of(tokens))),
        };
        if hit == 0.0 {
            let chips = match self.form {
                Form::Pane => self.chips(),
                Form::Reading { .. } => self.reading_chips(),
            };
            return frame.child(field).child(chips);
        }
        let hide = typing.then(|| self.hide());
        let send = self.button(22.0, hit / 2.0);
        let line = row().w_full().items_end().gap(4.0);
        // A new chat's words are over its buttons, among them the folder it starts in.
        if let (Form::Pane, Send::New(folder)) = (self.form, &self.send) {
            let folder = crate::new_chat::view::capsule(tokens, folder);
            let line = line.children(hide).child(self.plus()).child(folder);
            return frame
                .child(field.px(8.0))
                .child(line.child(spacer()).child(send));
        }
        // A phone's row: the plus, the box and Send, on the box's last line as it grows.
        let line = line.children(hide).child(self.plus());
        frame.child(line.child(field.grow(1.0).min_w(0.0)).child(send))
    }
}
