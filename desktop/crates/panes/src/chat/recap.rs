//! The recap under the last answer: `↳ Recap:`, where the work stands, then `Next:` hung under
//! it in the accent, as the terminal draws it.

use rune::{El, Span, TextStyle, col, row, text};
use yd_core::reduce::step::recap::Recap;
use yd_core::tokens::Tokens;
use yd_ui::theme::look::colour;

pub(crate) fn view(tokens: &Tokens, key: &str, recap: &Recap, font: TextStyle) -> El {
    let (dim, accent) = (colour(tokens.dim), colour(tokens.accent));
    let next = recap.next.as_ref().map(|next| {
        let bold = Span::new(0, "Next:".len()).bold();
        text(format!("Next: {next}"))
            .font(font)
            .color(accent)
            .spans(vec![bold])
            .wrap()
    });
    let summary = text(recap.summary.clone())
        .font(font)
        .color(dim)
        .spans(vec![Span::new(0, recap.summary.len()).italic()])
        .wrap();
    let said = col().grow(1.0).min_w(0.0).gap(2.0);
    let mark = Span::new(0, "↳".len()).color(colour(tokens.faint));
    let name = Span::new("↳ ".len(), "↳ Recap:".len()).bold();
    row()
        .key(format!("{key}.recap"))
        .w_full()
        .gap(6.0)
        .child(
            text("↳ Recap:")
                .font(font)
                .color(colour(tokens.fg))
                .spans(vec![mark, name]),
        )
        .child(said.child(summary).children(next))
}
