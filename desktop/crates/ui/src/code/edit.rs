//! The code editor: the same lines as the viewer's, typed into. It keeps nothing itself: the
//! text and the caret are the window's own field, and what is drawn on them comes as data.

use std::ops::Range;

use rune::el::{InputPress, PointerEvent};
use rune::{
    Autocapitalize, Color, El, FieldMenuContext, KeyEvent, LineFill, MultiCaretClick, PopupItem,
    PopupMenu, ScrollSpec, TextDecoration, TextEdit, TextHighlight, TextHit, Tx, col, text_input,
};
use rune_kit::{
    CodeEditor, GutterEvent, GutterLineFill, GutterMarker, GutterPhase, IndentStyle, MarkerEvent,
};
use yd_core::ids::PaneId;
use yd_core::row::Tone;
use yd_core::tokens::{Rgba, Tokens};

use super::doc::{Lang, LineNo};
use super::marks::{Beside, GutterMark, PROBLEM, rank};
use super::view::{INSET, Look, narrow, room};
use crate::kit::signs::Sign;
use crate::theme::look::{CODE_LINE, NONE, colour, kit};
use crate::theme::scale::{code_line, touch};
use crate::win::{Field, Win};

/// How wide the bar beside a changed line is.
const BAR: f32 = 2.0;
/// The kit names the text of its editor so, beside its line numbers.
pub const TEXT: &str = "input";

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
    /// Room is kept beside the numbers for the lines that have one.
    pub problems: bool,
    /// Breakpoints by 0-based line; none when there is no room kept for them.
    pub breakpoints: Option<Vec<(usize, GutterMark)>>,
    /// The bytes of the line the program stands on.
    pub stop: Option<Range<usize>>,
    /// The byte what hangs beside the text hangs from: [`mark`] names it.
    pub mark: Option<usize>,
    /// The text is only read: it has a caret and takes no keys.
    pub read_only: bool,
}

/// The key of the match shown, which [`reveal`] scrolls to.
const FOUND: &str = "found";

/// The key of the byte [`Over::mark`] names in the editor keyed `key`.
pub fn mark(key: &str) -> String {
    format!("{key}.mark")
}

/// Who hears `pane`'s editor.
#[derive(Clone, Copy)]
pub struct Hears {
    pub pane: PaneId,
    /// After each change.
    pub typed: fn(&mut Win, PaneId, &mut Tx),
    /// Before the editor's own keys; true when it took the key.
    pub keys: fn(&mut Win, PaneId, &KeyEvent, &mut Tx) -> bool,
    /// The sign of the test named so was pressed.
    pub test: fn(&mut Win, PaneId, &str),
    /// A press beside a line's number, on the room kept for breakpoints.
    pub gutter: fn(&mut Win, PaneId, LineNo),
    /// The pointer is over this byte, or over none.
    pub point: fn(&mut Win, PaneId, Option<usize>, &mut Tx),
    /// A press with Command held on this byte; true when it was taken.
    pub follow: fn(&mut Win, PaneId, usize, &mut Tx) -> bool,
    /// The rows the text's own menu has besides Copy and Paste, by the names `pick` hears.
    pub menu: fn(&Win, PaneId) -> Vec<(&'static str, &'static str)>,
    pub pick: fn(&mut Win, PaneId, &str, usize, &mut Tx),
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

/// A one-line box that holds code: a phone puts no capital, correction or curly quote into it.
pub fn code_input(edit: &TextEdit) -> El {
    text_input(edit, CODE_LINE)
        .single_line()
        .autocapitalize(Autocapitalize::None)
        .autocorrect(false)
}

/// The match in view, its fill and its letters: the text's own two colours, the other way round.
/// Incident: a theme's code colours over a tint of `need` were green on near white.
fn found_inks(tokens: &Tokens) -> [Color; 2] {
    let window = Rgba {
        a: 1.0,
        ..tokens.window
    };
    [colour(tokens.fg), colour(window)]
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
    let [match_fill, match_ink] = found_inks(tokens);
    let shown = |(n, bytes): (usize, Range<usize>)| {
        match n == over.at {
            true => TextHighlight::new(bytes, match_fill)
                .color(match_ink)
                .key(FOUND),
            false => TextHighlight::new(bytes, look.need.alpha(0.22)).color(look.fg),
        }
        .pad(0.0)
    };
    let wave = |(bytes, tone): (Range<usize>, Tone)| {
        TextDecoration::underline(bytes)
            .wavy()
            .color(look.tone(tone))
    };
    let marked = over.mark.map(|at| {
        let unseen = colour(NONE);
        TextHighlight::caret(at, unseen).key(mark(key))
    });
    let named = format!("{key}.edit");
    let breaks = over.breakpoints.is_some();
    // A finger's screen has no room for a column each: there the first in rank shows.
    let small = touch(tokens);
    let lane = |before: &[bool]| match small {
        true => 0,
        false => before.iter().map(|kept| u8::from(*kept)).sum(),
    };
    let lined = over.breakpoints.iter().any(|marks| !marks.is_empty()) || !over.tests.is_empty();
    let margin = small.then(|| {
        let lines = edit.text.matches('\n').count().saturating_add(1);
        narrow(lines, lined, code_line(tokens))
    });
    let kept = [over.problems, breaks, !over.tests.is_empty()];
    let (stop_lane, test_lane) = (lane(&kept[..1]), lane(&kept[..2]));
    let lanes = if small { u8::from(lined) } else { lane(&kept) };
    let problems = over.problems && (lined || !small);
    let ends: Vec<usize> = match problems && !over.waves.is_empty() {
        true => edit.text.match_indices('\n').map(|(at, _)| at).collect(),
        false => Vec::new(),
    };
    let problem = |(bytes, tone): &(Range<usize>, Tone)| {
        let line = ends.partition_point(|end| *end < bytes.start);
        GutterMarker::new(format!("problem-{line}"), line, &PROBLEM)
            .color(look.tone(*tone))
            .label("Problem")
            .priority(i32::from(rank(Beside::Problem(*tone))))
    };
    let problems = over.waves.iter().filter(|_| problems).map(problem);
    let problems: Vec<_> = problems.collect();
    let breakpoint = |(line, mark): (usize, GutterMark)| {
        GutterMarker::new(format!("breakpoint-{line}"), line, mark.icon())
            .lane(stop_lane)
            .priority(i32::from(rank(Beside::Stop)))
            .color(look.breakpoint)
            .label(mark.label())
    };
    let stop = |bytes: Range<usize>| {
        let fill = LineFill::new(bytes.start, bytes.end).bg(look.need.alpha(0.16));
        fill.left_bar(BAR, look.need)
    };
    let sign = |(line, name, sign): (usize, String, Sign)| {
        GutterMarker::new(format!("test:{name}"), line, sign.icon())
            .lane(test_lane)
            .priority(i32::from(rank(Beside::Test(sign))))
            .color(look.tone(sign.tone()))
            .label(format!("Run {name}"))
    };
    let breakpoints = over.breakpoints.into_iter().flatten().map(breakpoint);
    let signs = over.tests.into_iter().map(sign);
    let Hears {
        pane,
        typed,
        test,
        gutter,
        ..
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
        .padding(INSET, 0.0)
        .plain()
        .indent(match unit(&edit.text) {
            tab if tab == "\t" => IndentStyle::Tabs,
            spaces => IndentStyle::Spaces(spaces.len()),
        })
        .internal_scroll(false)
        .gutter_line_fills(over.changed.iter().map(bar))
        .gutter_width(margin.unwrap_or_default())
        .gutter_marker_lanes(usize::from(lanes))
        .markers(breakpoints.chain(problems).chain(signs))
        .line_fills(over.stop.map(stop))
        .on_marker_press(move |win: &mut Win, at: MarkerEvent, _: &mut Tx| {
            match at.id.strip_prefix("test:") {
                Some(name) => test(win, pane, name),
                None if breaks => gutter(win, pane, LineNo::from_index(at.line)),
                None => {}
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
        .text_highlights(over.found.into_iter().enumerate().map(shown).chain(marked))
        // Never a blank in its place: its first change would be told as the whole file.
        .on_edit_opt(move |win: &mut Win| win.edits.get_mut(&field))
        .on_change(move |win: &mut Win, tx| typed(win, pane, tx))
        .on_key(move |win: &mut Win, event, tx| (hears.keys)(win, pane, event, tx))
        // ⌘ follows a name, as it does where the file is only read; ⌥ adds a caret.
        .multi_caret_click(MultiCaretClick::Alt)
        .on_input_press(move |win: &mut Win, press: &InputPress, tx: &mut Tx| {
            crate::menu::shut(win);
            let at = press.glyph_offset().filter(|_| press.mods().cmd);
            at.is_some_and(|at| (hears.follow)(win, pane, at, tx))
        })
        .field_menu(
            move |win: &mut Win, _: &FieldMenuContext, menu: PopupMenu| {
                let ours = (hears.menu)(win, pane);
                let ours = ours
                    .into_iter()
                    .map(|(id, words)| PopupItem::new(id, words));
                menu.separator().items(ours)
            },
            move |win: &mut Win, id: &str, at: &FieldMenuContext, tx: &mut Tx| {
                let at = at.hit_offset().unwrap_or_else(|| at.caret());
                (hears.pick)(win, pane, id, at, tx);
            },
        )
        .build(&kit);
    // The text's own handler would have to know where it is scrolled to.
    let over = move |_: &mut Win, at: PointerEvent, tx: &mut Tx| {
        tx.live_only();
        // A finger drags over the text and rests on nothing.
        if at.touch() {
            return;
        }
        let find = move |win: &mut Win, at: Option<TextHit>, tx: &mut Tx| {
            tx.live_only();
            // The line numbers are text of the editor too.
            let at = at.filter(|at| at.key() == Some(TEXT));
            (hears.point)(win, pane, at.map(|at| at.offset()), tx);
        };
        tx.text_at_in(named.clone(), at.window_x, at.window_y, false, find);
    };
    let gone = move |win: &mut Win, over: bool, tx: &mut Tx| {
        tx.live_only();
        if !over {
            (hears.point)(win, pane, None, tx);
        }
    };
    let own = key.to_owned();
    let below = move |win: &mut Win, tx: &mut Tx| {
        crate::menu::shut(win);
        if let Some(edit) = win.edits.get_mut(&field) {
            edit.set_caret(edit.text.len());
            focus(tx, &own);
        }
    };
    col()
        .key(format!("{key}.code"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_xy()
        .on_pointer_move_local(over)
        .on_hover_change(gone)
        .child(text)
        .child(room(key, below))
}

/// Brings the match shown into the middle of the viewport of the editor keyed `key`.
pub fn reveal(tx: &mut Tx, key: &str) {
    tx.scroll_center_in(format!("{key}.code"), FOUND);
}

/// Brings [`Over::mark`] into the middle of the viewport of the editor keyed `key`.
pub fn reveal_mark(tx: &mut Tx, key: &str) {
    tx.scroll_center_in(format!("{key}.code"), mark(key));
}

/// Gives the editor keyed `key` the keyboard, once it is drawn. Invariant: its text and not the
/// editor, whose first part that takes the keyboard is a mark in its margin.
pub fn focus(tx: &mut Tx, key: &str) {
    tx.focus_when_shown_in(format!("{key}.edit"), TEXT, false);
}

#[cfg(test)]
mod tests;
