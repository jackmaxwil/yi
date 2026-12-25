//! An app's side of one file's open timeline: the rows, the one picked, what it is compared with
//! and what to ask next. Every app draws this and none of them keeps its own.

use crate::acp_method::AcpWhyAnswer;
use crate::draft::changed_lines;
use crate::history::{HistoryAsk, HistoryResult, HistoryRow};

/// What the picked row's version is shown beside.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Against {
    /// The version before it: what this change did.
    #[default]
    Before,
    /// The file as it is on disk now: what a restore would undo.
    Now,
}

type Pair = (Option<String>, Option<String>);

#[derive(Debug, Clone, PartialEq)]
struct Shown {
    pair: Pair,
    told: Result<HistoryResult, String>,
}

/// Invariant: one ask is out at a time, so an answer is always to the ask this holds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Past {
    /// The file as the host is asked about it.
    path: String,
    rows: Vec<HistoryRow>,
    notes: Vec<String>,
    total: u64,
    next: Option<String>,
    picked: usize,
    against: Against,
    /// The row it was opened on, until a page holds it or the person picks another.
    seek: Option<String>,
    shown: Option<Shown>,
    out: Option<HistoryAsk>,
    listed: bool,
    more: bool,
    wanted: Option<String>,
    refused: Option<String>,
}

impl Past {
    /// The timeline of `path`, on the row `seek` names when the list has it.
    #[must_use]
    pub fn new(path: &str, seek: Option<String>) -> Self {
        Self {
            path: path.to_owned(),
            seek,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn rows(&self) -> &[HistoryRow] {
        &self.rows
    }

    /// Whether the list goes on past the rows held.
    #[must_use]
    pub fn goes_on(&self) -> bool {
        self.next.is_some()
    }

    /// The `[…]` rows under the list; the first names the page cut, where there is more, and
    /// `how` the app gets it.
    #[must_use]
    pub fn notes(&self, how: &str) -> Vec<String> {
        let cut = self.next.is_some().then(|| {
            let (kept, total) = (self.rows.len(), self.total);
            let page = crate::history::HISTORY_PAGE;
            format!("[… {kept} of {total} changes listed, {page} a page (HISTORY_PAGE); {how}]")
        });
        cut.into_iter().chain(self.notes.iter().cloned()).collect()
    }

    #[must_use]
    pub fn total(&self) -> u64 {
        self.total
    }

    #[must_use]
    pub fn picked(&self) -> usize {
        self.picked
    }

    #[must_use]
    pub fn row(&self) -> Option<&HistoryRow> {
        self.rows.get(self.picked)
    }

    #[must_use]
    pub fn against(&self) -> Against {
        self.against
    }

    /// What stands where the rows would: why there are none, or that they are on their way.
    #[must_use]
    pub fn instead(&self) -> Option<&str> {
        match (&self.refused, self.listed, self.rows.is_empty()) {
            (Some(why), _, true) => Some(why),
            (_, true, false) if self.seek.is_some() => Some("Looking for that change…"),
            (_, false, _) => Some("Reading what changed this file…"),
            (_, true, true) => Some("No change to this file is recorded yet"),
            _ => None,
        }
    }

    /// The picked row's patch; none while it is being read, and the host's word where it refused.
    #[must_use]
    pub fn patch(&self) -> Option<Result<&HistoryResult, &str>> {
        let pair = self.pair()?;
        let shown = self.shown.as_ref().filter(|shown| shown.pair == pair)?;
        Some(shown.told.as_ref().map_err(String::as_str))
    }

    fn pair(&self) -> Option<Pair> {
        let row = self.row()?;
        Some(match self.against {
            Against::Before => (row.was.clone(), row.now.clone()),
            Against::Now => (
                row.version().map(str::to_owned),
                Some(format!("local://{}", self.path)),
            ),
        })
    }

    pub fn pick(&mut self, index: usize) {
        if index < self.rows.len() {
            self.more &= self.seek.is_none();
            (self.picked, self.seek) = (index, None);
        }
    }

    /// Moves the pick; past the last row the next page is asked for.
    pub fn step(&mut self, down: bool) {
        let to = match down {
            true => self.picked.saturating_add(1),
            false => self.picked.saturating_sub(1),
        };
        self.more |= down && to >= self.rows.len();
        self.pick(to);
    }

    /// Asks for the page after the rows held.
    pub fn more(&mut self) {
        self.more = true;
    }

    pub fn compare(&mut self, against: Against) {
        self.against = against;
    }

    /// Asks for the picked row's text, which [`Self::answered`] hands back.
    pub fn restore(&mut self) {
        self.wanted = self.row().and_then(HistoryRow::version).map(str::to_owned);
    }

    /// Whether the text before the picked change is a version of its own to restore.
    #[must_use]
    pub fn has_before(&self) -> bool {
        self.row()
            .is_some_and(|row| row.was.is_some() && row.now.is_some())
    }

    /// [`Self::restore`] with the text the picked change replaced.
    pub fn restore_before(&mut self) {
        if self.has_before() {
            self.wanted = self.row().and_then(|row| row.was.clone());
        }
    }

    /// The file moved: the list is read again, and a patch against the file as it was goes.
    pub fn moved(&mut self) {
        self.listed = false;
        if self.against == Against::Now {
            self.shown = None;
        }
    }

    /// The connection dropped the ask; it is made again.
    pub fn lost(&mut self) {
        match self.out.take() {
            Some(HistoryAsk::Text { version }) => self.wanted = Some(version),
            Some(HistoryAsk::List { after: Some(_) }) => self.more = true,
            _ => {}
        }
    }

    /// The next ask to send, if any.
    pub fn ask(&mut self) -> Option<HistoryAsk> {
        if self.out.is_some() {
            return None;
        }
        let ask = if let Some(version) = self.wanted.take() {
            HistoryAsk::Text { version }
        } else if !self.listed && self.refused.is_none() {
            HistoryAsk::List { after: None }
        } else if let Some(after) = self.next.clone().filter(|_| self.more) {
            HistoryAsk::List { after: Some(after) }
        } else {
            let (was, now) = self.pair().filter(|_| self.patch().is_none())?;
            HistoryAsk::Compare { was, now }
        };
        self.out = Some(ask.clone());
        Some(ask)
    }

    /// Reads the answer to the ask that is out: the text to put back where one was asked for, or
    /// why it cannot be.
    pub fn answered(
        &mut self,
        answer: Result<HistoryResult, String>,
    ) -> Result<Option<String>, String> {
        match self.out.take() {
            None => {}
            Some(HistoryAsk::Text { .. }) => return answer.map(|told| told.text),
            Some(HistoryAsk::Compare { was, now }) => {
                let pair = (was, now);
                self.shown = Some(Shown { pair, told: answer });
            }
            Some(HistoryAsk::List { after: None }) => match answer {
                Ok(told) => self.list(told),
                Err(why) => self.refused = Some(why),
            },
            Some(HistoryAsk::List { after: Some(_) }) => {
                self.more = false;
                match answer {
                    Ok(told) => {
                        let on = self.rows.len();
                        self.rows.extend(told.rows);
                        (self.next, self.total, self.notes) = (told.next, told.total, told.notes);
                        self.settle(None, on);
                    }
                    Err(why) if self.seek.is_some() => {
                        self.next = None;
                        self.notes.push(format!("[… {why}]"));
                        self.settle(None, 0);
                    }
                    // The row the page was after is gone, so the list is read from its top.
                    Err(_) => self.listed = false,
                }
            }
        }
        Ok(None)
    }

    /// A list read again keeps the pages already read under it and the row the person is on.
    fn list(&mut self, told: HistoryResult) {
        let was = self.row().map(|row| row.id.clone());
        let old = std::mem::replace(&mut self.rows, told.rows);
        (self.notes, self.total, self.listed) = (told.notes, told.total, true);
        let last = self.rows.last().map(|row| row.id.clone());
        let mut below = old
            .into_iter()
            .skip_while(|row| Some(&row.id) != last.as_ref());
        below.next();
        let on = self.rows.len();
        self.rows.extend(below);
        if self.rows.len() == on {
            self.next = told.next;
        }
        self.settle(was, self.picked);
    }

    /// Picks the row sought, or asks for the page after while there is one; then the row the
    /// person was on.
    fn settle(&mut self, was: Option<String>, otherwise: usize) {
        let place = |id: &String| self.rows.iter().position(|row| row.id.starts_with(id));
        let sought = self.seek.as_ref().and_then(place);
        let at = sought.or_else(|| was.as_ref().and_then(place));
        self.more = sought.is_none() && self.seek.is_some() && self.next.is_some();
        if !self.more && self.seek.take().is_some() && sought.is_none() {
            let read = self.rows.len();
            self.notes.push(format!(
                "[… 0 of {read} changes read is the one this was opened on; it is no longer listed]"
            ));
        }
        let last = self.rows.len().saturating_sub(1);
        self.picked = at.unwrap_or(otherwise).min(last);
    }

    /// Why no list can be read, said by the app in its own words where the host is too old.
    pub fn refuse(&mut self, why: String) {
        (self.refused, self.out) = (Some(why), None);
    }

    /// Whether the host has yet to answer something.
    #[must_use]
    pub fn waits(&self) -> bool {
        self.out.is_some()
    }
}

/// The 0-based line of `was` that line `at` of `now` still is; none where it was typed since.
#[must_use]
pub fn line_before(was: &str, now: &str, at: usize) -> Option<usize> {
    let fresh =
        |runs: &[std::ops::Range<usize>], at: usize| runs.iter().any(|run| run.contains(&at));
    let (added, gone) = (changed_lines(was, now), changed_lines(now, was));
    if fresh(&added, at) {
        return None;
    }
    let kept = (0..at).filter(|line| !fresh(&added, *line)).count();
    let mut old = was
        .split('\n')
        .enumerate()
        .filter(|(line, _)| !fresh(&gone, *line));
    let (line, text) = old.nth(kept)?;
    (now.split('\n').nth(at) == Some(text)).then_some(line)
}

/// How an app answers "who wrote this line", in one sentence, and the timeline row it is.
#[must_use]
pub fn who_wrote(answer: &AcpWhyAnswer) -> (String, Option<String>) {
    match answer {
        AcpWhyAnswer::Found {
            commit,
            subject,
            goal,
            ..
        } => {
            let short: String = commit.chars().take(9).collect();
            let goal = goal.as_ref().map(|goal| format!(" · for {goal}"));
            let said = format!("{subject} · committed {short}{}", goal.unwrap_or_default());
            (said, Some(commit.clone()))
        }
        AcpWhyAnswer::Uncommitted { by: Some(by), .. } => (by.wrote(), Some(by.id.clone())),
        AcpWhyAnswer::Uncommitted { note, .. } => {
            let outside = || "Changed outside Yi and not committed yet".to_owned();
            (note.clone().unwrap_or_else(outside), None)
        }
        AcpWhyAnswer::Failed { error, .. } => {
            (error.lines().next().unwrap_or(error).to_owned(), None)
        }
        AcpWhyAnswer::Other(_) => ("Yi's answer did not read".to_owned(), None),
    }
}
