//! How a child agent reads as a table row: where it stands, the word for that, its name as a
//! person reads it and what it is doing. The terminal UI and the desktop draw the same rows.

use crate::status_mark::StatusMark;
use crate::subagent::{ChildActivity, ChildFlag};

/// Every child gets a row up to this many; past it the calm ones are drawn as marks.
pub const ROWS: usize = 8;
/// Working children that keep a row once a table is past [`ROWS`].
pub const CALM_ROWS: usize = 3;

/// Whether a child still runs; each client folds its own status into this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    Running,
    Done,
    Failed,
}

/// What a row is read from, borrowed from whatever a client holds for the child.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    /// The host name: a slug, a `plan/todo` path, or a name the parent chose.
    pub name: &'a str,
    pub run: Run,
    pub flag: Option<&'a ChildFlag>,
    pub activity: &'a ChildActivity,
    /// It has made a call or spent a token; until then it is starting.
    pub begun: bool,
    /// Its latest call as one line: the tool and what it was called on.
    pub last_call: Option<&'a str>,
    pub answer: Option<&'a str>,
    pub error: Option<&'a str>,
    /// How it ended where that says more than failed: `cancelled`, `reaped`.
    pub outcome: Option<&'a str>,
}

/// Declared in the order a table lists children: what needs the reader comes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Standing {
    Asks,
    Failed,
    Stuck,
    Working,
    Starting,
    Done,
}

impl Standing {
    pub fn of(facts: &Facts<'_>) -> Self {
        match (facts.run, facts.flag) {
            (Run::Failed, _) => Self::Failed,
            (Run::Done, _) => Self::Done,
            (Run::Running, Some(ChildFlag::NeedsYou { .. })) => Self::Asks,
            (Run::Running, Some(ChildFlag::Stuck { .. })) => Self::Stuck,
            (Run::Running, _) if !facts.begun => Self::Starting,
            (Run::Running, _) => Self::Working,
        }
    }

    /// It needs the reader: such a child always has a row and its words are drawn to be read.
    pub fn loud(self) -> bool {
        matches!(self, Self::Asks | Self::Failed | Self::Stuck)
    }

    pub fn mark(self) -> StatusMark {
        match self {
            Self::Asks => StatusMark::NeedsYou,
            Self::Failed => StatusMark::Failed,
            Self::Stuck => StatusMark::Stuck,
            Self::Working => StatusMark::Working,
            Self::Starting => StatusMark::Idle,
            Self::Done => StatusMark::DoneUnseen,
        }
    }

    /// The State cell; a child that is simply working has none, its mark says so.
    pub fn word(self) -> &'static str {
        match self {
            Self::Asks => "Asks you",
            Self::Failed => "Failed",
            Self::Stuck => "Stuck",
            Self::Working => "",
            Self::Starting => "Starting",
            Self::Done => "Done",
        }
    }
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    let first: String = chars
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_default();
    format!("{first}{}", chars.as_str())
}

/// The first line worth a cell: a Markdown heading gives way to the prose under it.
fn first_line(text: &str) -> String {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = lines.next().unwrap_or_default();
    let prose = lines.find(|line| !line.starts_with('#'));
    let line = prose.filter(|_| first.starts_with('#')).unwrap_or(first);
    let line = line.trim_start_matches(['#', ' ']).replace("**", "");
    line.chars()
        .filter(|c| !c.is_control() && *c != '`')
        .collect()
}

/// A host name as a person reads it: the leaf of a path, its hash tail dropped, in sentence case.
pub fn sentence(name: &str) -> String {
    let leaf = name.rsplit('/').next().unwrap_or(name);
    let clean: String = leaf.chars().filter(|c| !c.is_control()).collect();
    let hashed = clean
        .rsplit_once('-')
        .filter(|(_, tail)| tail.len() == 8 && tail.bytes().all(|b| b.is_ascii_hexdigit()));
    let head = hashed.map_or(clean.as_str(), |(head, _)| head);
    capital(&head.replace(['-', '_'], " "))
}

impl Facts<'_> {
    /// The State cell: the standing's word, or how the child ended where that is known.
    pub fn state(&self) -> String {
        let standing = Standing::of(self);
        match self.outcome.filter(|_| standing == Standing::Failed) {
            Some(outcome) => capital(outcome),
            None => standing.word().to_owned(),
        }
    }

    /// The Now cell: the question, the stall, the error, the answer's first line or the last call.
    pub fn now(&self) -> String {
        match (Standing::of(self), self.flag) {
            (Standing::Asks, Some(ChildFlag::NeedsYou { note })) => {
                let asked = note.strip_prefix("asks ").and_then(|r| r.split_once(": "));
                let question = asked.map_or(note.as_str(), |(_, question)| question);
                let words = question.split_whitespace().collect::<Vec<_>>().join(" ");
                words.chars().filter(|c| !c.is_control()).collect()
            }
            (Standing::Stuck, Some(ChildFlag::Stuck { note })) => capital(&first_line(note)),
            (Standing::Failed, _) => first_line(self.error.unwrap_or_default()),
            (Standing::Done, _) => first_line(self.answer.unwrap_or_default()),
            (Standing::Starting, _) => String::new(),
            _ => match (self.last_call, self.activity) {
                (Some(call), _) => capital(&first_line(call)),
                (None, ChildActivity::Waiting) => "Waiting".to_owned(),
                (None, ChildActivity::Writing) => "Writing".to_owned(),
                (None, ChildActivity::Executing) => "Running a tool".to_owned(),
                (None, ChildActivity::Other(_)) => "Working".to_owned(),
            },
        }
    }
}

/// Which children get a row and which are marks, as indexes into `standings` (spawn order).
/// Both come back ordered by need, then by spawn order.
pub fn split(standings: &[Standing]) -> (Vec<usize>, Vec<usize>) {
    let mut order: Vec<usize> = (0..standings.len()).collect();
    order.sort_by_key(|index| standings.get(*index).copied());
    if order.len() <= ROWS {
        return (order, Vec::new());
    }
    let is = |index: &usize, want: fn(Standing) -> bool| {
        standings.get(*index).copied().is_some_and(want)
    };
    let loud = order.iter().filter(|i| is(i, Standing::loud)).take(ROWS);
    let mut rows: Vec<usize> = loud.copied().collect();
    let room = ROWS.saturating_sub(rows.len()).min(CALM_ROWS);
    let working = order.iter().filter(|i| is(i, |s| s == Standing::Working));
    rows.extend(working.take(room).copied());
    let marks = order
        .iter()
        .filter(|i| !rows.contains(i))
        .copied()
        .collect();
    (rows, marks)
}
