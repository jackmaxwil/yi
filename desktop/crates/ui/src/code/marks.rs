//! Line tints, gutter marks, squiggles, hints and followable names: what a caller puts on
//! lines of code, as data. A mark for a line or bytes the text does not have draws nothing.

use std::collections::BTreeMap;

use rune::Icon;
use yd_core::row::Tone;

use super::doc::{Cols, LineNo};
use super::view::Gutter;
use crate::kit::signs::Sign;

/// A line's background and the 2 px bar at its left edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tint {
    /// Added in this thread: a green bar and a `+` sign, no fill (record 4.3).
    Added,
    /// Removed: a red fill, a bar and a `-` sign.
    Removed,
    /// Where the debugger stopped: a fill and a bar (record 6.2).
    Current,
}

/// A mark in the gutter's first column: what a breakpoint does there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GutterMark {
    Breakpoint,
    /// Stops only when its condition is true.
    Condition,
    /// Prints a line and runs on.
    Log,
    Off,
}

macro_rules! mark {
    ($name:literal, $body:literal) => {
        Icon {
            name: $name,
            view: 24.0,
            body: concat!(r#"<g fill="currentColor">"#, $body, "</g>"),
        }
    };
}

static BREAKPOINT: Icon = mark!("breakpoint", r#"<circle cx="12" cy="12" r="7"/>"#);
static CONDITION: Icon = mark!(
    "breakpoint-condition",
    r#"<path fill-rule="evenodd" d="M12 5a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM8 9h8v2H8zM8 13h8v2H8z"/>"#
);
static LOG: Icon = mark!("breakpoint-log", r#"<path d="M12 4l8 8-8 8-8-8z"/>"#);
static OFF: Icon = mark!(
    "breakpoint-off",
    r#"<path fill-rule="evenodd" d="M12 5a7 7 0 1 0 0 14 7 7 0 0 0 0-14zm0 2a5 5 0 1 1 0 10 5 5 0 0 1 0-10z"/>"#
);

/// The mark of a line with a problem. Not a dot, which is a breakpoint's in the next column.
pub(super) static PROBLEM: Icon = mark!(
    "problem",
    r#"<path d="M10 3h4l-1 11h-2zM12 17a2 2 0 1 0 0 4 2 2 0 0 0 0-4z"/>"#
);

/// How bad a wavy line of `tone` is: a line with several is marked by its worst.
pub(super) fn grave(tone: Tone) -> u8 {
    match tone {
        Tone::Bad => 2,
        Tone::Need => 1,
        _ => 0,
    }
}

/// What a line may be marked with beside its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Beside {
    Problem(Tone),
    Stop,
    Test(Sign),
}

/// Which of a line's marks a finger's screen shows, where all share one column: the highest. A
/// failed test is news; else what was set by hand, then what can be run. A wave tells a problem.
pub(super) fn rank(mark: Beside) -> u8 {
    match mark {
        Beside::Test(Sign::Failed) => 5,
        Beside::Stop => 4,
        Beside::Test(_) => 3,
        Beside::Problem(tone) => grave(tone),
    }
}

impl GutterMark {
    pub fn icon(self) -> &'static Icon {
        match self {
            Self::Breakpoint => &BREAKPOINT,
            Self::Condition => &CONDITION,
            Self::Log => &LOG,
            Self::Off => &OFF,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Breakpoint => "Breakpoint",
            Self::Condition => "Breakpoint with a condition",
            Self::Log => "Prints a line and runs on",
            Self::Off => "Breakpoint, off",
        }
    }

    /// The same mark as a character, for a list of them.
    pub fn text(self) -> &'static str {
        match self {
            Self::Breakpoint => "●",
            Self::Condition => "◐",
            Self::Log => "◆",
            Self::Off => "○",
        }
    }
}

/// Everything drawn on one line.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct LineMarks {
    pub(crate) tint: Option<Tint>,
    pub(crate) gutter: Option<GutterMark>,
    /// A test begins here; a press of its sign runs it.
    pub(crate) test: Option<Sign>,
    /// Wavy lines under source bytes, each in the colour of its tone.
    pub(crate) squiggles: Vec<(Cols, Tone)>,
    /// Labels put in before a source byte, in byte order.
    pub(crate) hints: Vec<(u32, String)>,
    /// A label after the line's end.
    pub(crate) value: Option<String>,
    /// Names that can be followed; `true` for the one whose references are open.
    pub(crate) follows: Vec<(Cols, bool)>,
}

/// The marks of a text, by line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Marks {
    lines: BTreeMap<LineNo, LineMarks>,
    /// The tint of every line that has none of its own: a file that is new in this thread.
    every: Option<Tint>,
}

impl Marks {
    pub fn new() -> Marks {
        Marks::default()
    }

    /// The marks of `line`, if it has any.
    pub fn line(&self, line: LineNo) -> Option<&LineMarks> {
        self.lines.get(&line)
    }

    pub fn tint(mut self, line: LineNo, tint: Tint) -> Marks {
        self.lines.entry(line).or_default().tint = Some(tint);
        self
    }

    /// Tints every line that has no tint of its own: a whole file added in this thread.
    pub fn tint_all(mut self, tint: Tint) -> Marks {
        self.every = Some(tint);
        self
    }

    /// The tint `line` is drawn with: its own, else the one every line has.
    pub(crate) fn tint_of(&self, line: LineNo) -> Option<Tint> {
        self.line(line).and_then(|marks| marks.tint).or(self.every)
    }

    pub fn test(mut self, line: LineNo, sign: Sign) -> Marks {
        self.lines.entry(line).or_default().test = Some(sign);
        self
    }

    pub fn gutter(mut self, line: LineNo, mark: GutterMark) -> Marks {
        self.lines.entry(line).or_default().gutter = Some(mark);
        self
    }

    /// A wavy line under source bytes `cols` of `line` in the colour of `tone`: `Need` for a
    /// warning, `Bad` for an error.
    pub fn squiggle(mut self, line: LineNo, cols: Cols, tone: Tone) -> Marks {
        self.lines
            .entry(line)
            .or_default()
            .squiggles
            .push((cols, tone));
        self
    }

    /// The columns some line needs beside its number.
    pub fn gutters(&self) -> Gutter {
        let any = |has: fn(&LineMarks) -> bool| self.lines.values().any(has);
        Gutter {
            problems: any(|line| !line.squiggles.is_empty()),
            marks: any(|line| line.gutter.is_some()),
            ..Gutter::default()
        }
    }

    /// A small label put in before source byte `before` of `line` (a type hint).
    pub fn hint(mut self, line: LineNo, before: u32, label: impl Into<String>) -> Marks {
        let hints = &mut self.lines.entry(line).or_default().hints;
        let at = hints.partition_point(|(col, _)| *col <= before);
        hints.insert(at, (before, label.into()));
        self
    }

    /// A label after the end of `line` (a value while debugging).
    pub fn value(mut self, line: LineNo, label: impl Into<String>) -> Marks {
        self.lines.entry(line).or_default().value = Some(label.into());
        self
    }

    /// A name that can be followed: source bytes `cols` of `line`, `open` while its references show.
    pub fn follow(mut self, line: LineNo, cols: Cols, open: bool) -> Marks {
        self.lines
            .entry(line)
            .or_default()
            .follows
            .push((cols, open));
        self
    }

    /// The most cells any line's hints and end label add to it: room to scroll sideways.
    pub(crate) fn widest(&self) -> usize {
        let added = |line: &LineMarks| {
            let hints = line
                .hints
                .iter()
                .map(|(_, label)| label.len().saturating_add(2));
            let value = line
                .value
                .as_ref()
                .map_or(0, |label| label.len().saturating_add(6));
            hints.fold(value, usize::saturating_add)
        };
        self.lines.values().map(added).max().unwrap_or(0)
    }
}
