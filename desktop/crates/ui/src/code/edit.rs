//! The code editor: the same lines as the viewer's, typed into. It keeps nothing itself: the
//! text and the caret are the window's own field, and what is drawn on them comes as data.

use std::ops::Range;

use rune::{El, KeyEvent, LineFill, ScrollSpec, TextDecoration, TextEdit, TextHighlight, Tx, col};
use rune_kit::{
    CodeEditor, GutterEvent, GutterLineFill, GutterMarker, GutterPhase, IndentStyle, MarkerEvent,
};
use yd_core::ids::PaneId;
use yd_core::row::Tone;
use yd_core::tokens::Tokens;

use super::doc::{Lang, LineNo};
use super::marks::GutterMark;
use super::view::Look;
use crate::kit::signs::Sign;
use crate::theme::look::{NONE, colour, kit};
use crate::theme::scale::code_line;
use crate::win::{Field, Win};

/// How wide the bar beside a changed line is.
const BAR: f32 = 2.0;

/// What is drawn over the text being typed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Over {
    /// 0-based runs of lines that are not on disk yet.
    pub changed: Vec<Range<usize>>,
    /// The bytes a search found, and which of them is the one shown.
    pub found: Vec<Range<usize>>,
    pub at: usize,
    /// Bytes with a wavy line under them, each in the colour of its tone.
    pub waves: Vec<(Range<usize>, Tone)>,
    /// The tests, each by its 0-based line and its name.
    pub tests: Vec<(usize, String, Sign)>,
    /// Breakpoints by 0-based line; none when there is no room kept for them.
    pub breakpoints: Option<Vec<(usize, GutterMark)>>,
    /// The bytes of the line the program stands on.
    pub stop: Option<Range<usize>>,
    /// The text is only read: it has a caret and takes no keys.
    pub read_only: bool,
}

/// The key of the match shown, which [`reveal`] scrolls to.
const FOUND: &str = "found";

/// Who hears `pane`'s editor: `typed` after each change, `keys`
/// before the editor's own keys.
pub struct Hears {
    pub pane: PaneId,
    pub typed: fn(&mut Win, PaneId, &mut Tx),
    pub keys: fn(&mut Win, PaneId, &KeyEvent, &mut Tx) -> bool,
    /// The sign of the test named so was pressed.
    pub test: fn(&mut Win, PaneId, &str),
    /// A press beside a line's number, on the room kept for breakpoints.
    pub gutter: fn(&mut Win, PaneId, LineNo),
}

/// What one step in is in `text`: a tab where its lines begin with one, else its smallest step of
/// spaces. Read from its first lines, as it is asked on every draw.
pub fn unit(text: &str) -> String {
    let mut steps = Vec::new();
    for line in text.lines().take(1_000) {
        if line.starts_with('\t') {
            return "\t".to_owned();
        }
        steps.push(
            line.len()
                .saturating_sub(line.trim_start_matches(' ').len()),
        );
    }
    // One and three are a comment's or a wrapped line's.
    let steps = steps.into_iter().filter(|step| matches!(step, 2 | 4 | 8));
    " ".repeat(steps.min().unwrap_or(4))
}

/// `edit` as code, keyed `key`, in a viewport keyed `<key>.code` as the viewer's is, so a file
/// stays where it was scrolled to.
pub fn editor(
    tokens: &Tokens,
    key: &str,
    field: Field,
    edit: &TextEdit,
    lang: Lang,
    over: Over,
    hears: Hears,
) -> El {
    let look = Look::of(tokens);
    let bar = |lines: &Range<usize>| {
        let last = lines.end.saturating_sub(1).max(lines.start);
        GutterLineFill::new(lines.start, last).left_bar(BAR, look.accent)
    };
    let shown = |(n, bytes): (usize, Range<usize>)| {
        match n == over.at {
            true => TextHighlight::new(bytes, look.need.alpha(0.6)).key(FOUND),
            false => TextHighlight::new(bytes, look.need.alpha(0.22)),
        }
        .pad(0.0)
    };
    let wave = |(bytes, tone): (Range<usize>, Tone)| {
        TextDecoration::underline(bytes)
            .wavy()
            .color(look.tone(tone))
    };
    let mark = |(line, mark): (usize, GutterMark)| {
        GutterMarker::new(format!("breakpoint-{line}"), line, mark.icon())
            .color(look.breakpoint)
            .label(mark.label())
    };
    let stop = |bytes: Range<usize>| {
        let fill = LineFill::new(bytes.start, bytes.end).bg(look.need.alpha(0.16));
        fill.left_bar(BAR, look.need)
    };
    let breaks = over.breakpoints.is_some();
    let lanes = usize::from(breaks).saturating_add(usize::from(!over.tests.is_empty()));
    let sign = |(line, name, sign): (usize, String, Sign)| {
        GutterMarker::new(format!("test:{name}"), line, sign.icon())
            .lane(u8::from(breaks))
            .color(look.tone(sign.tone()))
            .label(format!("Run {name}"))
    };
    let Hears {
        pane,
        typed,
        keys,
        test,
        gutter,
    } = hears;
    // The numbers stand on the pane as the viewer's do, so a press does not redraw the file.
    let mut kit = kit(tokens);
    (kit.c.layer_01, kit.c.border_muted) = (colour(NONE), colour(NONE));
    let text = CodeEditor::new(edit)
        .key(format!("{key}.edit"))
        .label("The file's text")
        .language_opt(lang.name().map(str::to_owned))
        .syntax_theme(look.syntax)
        .style(code_line(tokens))
        .selection_color(look.selection)
        .caret_color(look.accent)
        .padding(4.0, 0.0)
        .plain()
        .indent(match unit(&edit.text) {
            tab if tab == "\t" => IndentStyle::Tabs,
            spaces => IndentStyle::Spaces(spaces.len()),
        })
        .internal_scroll(false)
        .gutter_line_fills(over.changed.iter().map(bar))
        .gutter_marker_lanes(lanes)
        .markers(
            (over.breakpoints.into_iter().flatten().map(mark))
                .chain(over.tests.into_iter().map(sign)),
        )
        .line_fills(over.stop.map(stop))
        .on_marker_press(move |win: &mut Win, at: MarkerEvent, _: &mut Tx| {
            match at.id.strip_prefix("test:") {
                Some(name) => test(win, pane, name),
                None => gutter(win, pane, LineNo::from_index(at.line)),
            }
        })
        .on_gutter_press(move |win: &mut Win, event: GutterEvent, _: &mut Tx| {
            if breaks && event.phase == GutterPhase::Up && event.line == event.anchor_line {
                gutter(win, pane, LineNo::from_index(event.line));
            }
            breaks
        })
        .read_only(over.read_only)
        .text_decorations(over.waves.into_iter().map(wave))
        .text_highlights(over.found.into_iter().enumerate().map(shown))
        // Never a blank in its place: its first change would be told as the whole file.
        .on_edit_opt(move |win: &mut Win| win.edits.get_mut(&field))
        .on_change(move |win: &mut Win, tx| typed(win, pane, tx))
        .on_key(move |win: &mut Win, event, tx| keys(win, pane, event, tx))
        .build(&kit);
    col()
        .key(format!("{key}.code"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_xy()
        .child(text)
}

/// Brings the match shown into the middle of the viewport of the editor keyed `key`.
pub fn reveal(tx: &mut Tx, key: &str) {
    tx.scroll_center_in(format!("{key}.code"), FOUND);
}

/// Gives the editor keyed `key` the keyboard, once it is drawn.
pub fn focus(tx: &mut Tx, key: &str) {
    tx.focus_when_shown(format!("{key}.edit"), false);
}

#[cfg(test)]
mod tests;
