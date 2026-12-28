//! What a person who asks for the problems of a file is told, in whatever state its server is.

use std::ops::Range;

use super::{Ask, Found, Help};
use crate::acp_method::{LspItem, LspSpan};

pub(super) const CHECKING: &str = "Still checking this file.";
const UNCHECKED: &str = "This file was not checked.";

impl Help {
    /// Makes a list of the file's problems, for an app with no room beside the lines.
    pub(super) fn list_problems(&mut self, answered: bool) {
        let lines = self.lines();
        let place = |(at, item): &(Range<usize>, LspItem)| {
            let ((line, col), (end_line, end_col)) = (lines.place(at.start), lines.place(at.end));
            let at = LspSpan {
                line,
                col,
                end_line,
                end_col,
            };
            LspItem {
                path: self.path.clone(),
                at: Some(at),
                ..item.clone()
            }
        };
        let items: Vec<_> = self.problems.iter().map(place).collect();
        let none = self.no_problems(answered).map(str::to_owned);
        self.close();
        self.refusal = none.filter(|_| items.is_empty());
        self.found = Some(items)
            .filter(|items| !items.is_empty())
            .map(|items| Found {
                ask: Ask::Problems,
                items,
                total: self.all_problems,
            });
    }

    /// Incident: "No problems" was said by a server that was starting, missing or had failed, or
    /// that watched a part of the project. Nothing here: the note says why.
    pub(super) fn no_problems(&self, answered: bool) -> Option<&'static str> {
        if self.offline {
            return Some(Ask::Problems.unsent());
        }
        let mut asked =
            (self.out.iter().map(|out| &out.ask)).chain(self.wants.iter().map(|want| &want.1));
        let ready = self.state == "ready";
        let read = ready && self.checked.as_ref() == Some(&self.text);
        // Incident: a server with news at every question was "still checking" for ever, so the
        // answer just given stands though the next question is due.
        let still = asked.any(|ask| *ask == Ask::Problems) && !(answered && read);
        match still {
            true if ready || self.note.is_none() => Some(CHECKING),
            false if self.note.is_none() && read => Some(Ask::Problems.none()),
            false if self.note.is_none() => Some(UNCHECKED),
            _ => None,
        }
    }

    /// What an empty list of the file's problems says, for an app that shows one unasked.
    pub fn none_listed(&self) -> Option<&str> {
        let whole = self.problems.is_empty();
        let known = whole.then(|| self.no_problems(false)).flatten();
        known.or(self.note.as_deref())
    }

    /// "No problems" stands only until the text, the server or an answer says otherwise.
    pub(super) fn unsay(&mut self) {
        let said = |said: &mut String| said == Ask::Problems.none();
        self.refusal.take_if(said);
    }

    /// The person asked for the problems, and did nothing since, before they were known.
    pub(super) fn checking(&self) -> bool {
        self.refusal.as_deref() == Some(CHECKING)
    }
}
