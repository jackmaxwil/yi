//! How a reply's Markdown is set, the same in every view that draws one.

use rune::TextStyle;
use rune_kit::MarkdownStyle;
use yd_core::tokens::Tokens;

use crate::theme::look::{BODY, colour};
use crate::theme::scale::{BOLD, HEAVY, STRONG, code_line};

/// Markdown around `body`: four heading levels told apart by size and weight alone, since blue
/// means a link, over lists that start close to the edge. Sizes grow with `body`.
pub fn prose(tokens: &Tokens, body: TextStyle) -> MarkdownStyle {
    let k = body.size / BODY.size;
    let face = |size: f32, line: f32, weight: f32| {
        TextStyle {
            size: size * k,
            weight,
            ..body
        }
        .lh(line * k)
    };
    let ink = |alpha: f32| colour(tokens.fg.alpha(alpha));
    let code = code_line(tokens);
    let strong = colour(STRONG.of(tokens));
    MarkdownStyle::neutral(true)
        .body_font(body)
        .text(colour(tokens.fg))
        .muted(colour(tokens.dim))
        .strong_color(strong)
        .strong_weight(HEAVY)
        .heading_color(strong)
        .heading_font(1, face(19.0, 24.0, BOLD))
        .heading_margin(1, 20.0 * k, 9.0 * k)
        .heading_rule(1, ink(0.14), 6.0 * k)
        .heading_font(2, face(15.5, 21.0, BOLD))
        .heading_margin(2, 20.0 * k, 6.0 * k)
        .heading_font(3, face(13.0, 18.0, HEAVY))
        .heading_margin(3, 16.0 * k, 4.0 * k)
        .heading_font(4, face(11.5, 16.5, HEAVY))
        .heading_margin(4, 13.0 * k, 3.0 * k)
        .paragraph_margin(0.0, 9.0 * k)
        .list(15.0 * k, 3.0 * k)
        .list_markers_outside(true)
        .list_margin(4.0 * k, 9.0 * k)
        .rule_margin(14.0 * k, 14.0 * k)
        .inline_code_bg(ink(0.09))
        .inline_code_pad(3.0)
        .code_block_font(TextStyle {
            size: code.size * k,
            line_height: code.line_height * k,
            ..code
        })
        .code_block(ink(0.05), ink(0.1))
        .code_block_padding(10.0, 8.0)
        .code_margin(6.0 * k, 12.0 * k)
        .table_margin(6.0 * k, 12.0 * k)
        .table_outline(Some(ink(0.16)))
        .table_rules(ink(0.12))
        .quote(
            colour(tokens.accent.alpha(0.7)),
            2.5,
            10.0 * k,
            colour(tokens.dim),
        )
}
