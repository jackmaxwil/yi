//! A rename, a fix or a format that reaches other files than the open one: it is seen line by
//! line, then made in every file or, where one moved on, in none.

use serde_json::Value;

use super::{Ask, Found, Help};
use crate::acp_method::LspItem;
use crate::edits::EditsParams;
use crate::search::{
    BUSY, Finder, Query, RESTARTING, SearchFile, SearchHit, SearchResult, refusal,
};

const LOST: &str = "No answer came. Look at the files to see what was changed.";

impl Help {
    /// The change waiting for a person's word, or what came of it.
    pub fn change(&self) -> Option<&Finder> {
        self.change.as_ref()
    }

    /// Keeps what row `row` of [`rows`] shows or leaves it out: a line, or a whole file.
    pub fn tick(&mut self, row: usize) {
        let Some(change) = &mut self.change else {
            return;
        };
        let row = rows(change).nth(row);
        let row = row.map(|(file, hit)| (file.path.clone(), hit.map(|hit| hit.line)));
        if let Some((path, line)) = row {
            change.toggle(&path, line);
        }
    }

    /// What to send to make the lines kept or, with `back`, to put back what was made.
    pub fn make(&mut self, session: &str, back: bool) -> Option<EditsParams> {
        let change = self.change.as_mut()?;
        match back {
            true => change.undo(session),
            false => change.replace(session),
        }
    }

    /// What came of [`Help::make`]: the host's result, its JSON-RPC error, or none when no
    /// answer came.
    pub fn change_done(&mut self, answer: Option<Result<Value, Value>>) {
        let Some(change) = &mut self.change else {
            return;
        };
        let unread = |why| format!("Yi's answer could not be read: {why}");
        change.changed(match answer {
            Some(Ok(result)) => serde_json::from_value(result).map_err(unread),
            Some(Err(error)) if error["code"] == BUSY => Err(RESTARTING.to_owned()),
            Some(Err(error)) => Err(refusal(&error)),
            None => Err(LOST.to_owned()),
        });
    }

    /// The text with the fix `item` made, and the caret in it. A fix whose edits are still to come
    /// asks for them first, and one that reaches other files waits in [`Help::change`].
    pub fn fix(&mut self, item: &LspItem, now: u64) -> Option<(String, usize)> {
        if let Some(rest) = item.id.as_ref().filter(|_| item.edits.is_empty()) {
            self.ask(Ask::Fix(rest.clone()), 0, now);
            return None;
        }
        if self.propose(item) {
            return None;
        }
        self.with(&item.edits, self.caret)
    }

    pub(super) fn proposes(&mut self, found: &Found) -> bool {
        let makes = matches!(found.ask, Ask::Rename(_) | Ask::Fix(_) | Ask::Format(_));
        makes && found.items.first().is_some_and(|item| self.propose(item))
    }

    fn propose(&mut self, item: &LspItem) -> bool {
        if item.files.is_empty() {
            return false;
        }
        let mut change = Finder::new(String::new());
        // The finder keeps ticks and sends edits for whatever was found; no search is ever sent.
        change.want(Query {
            query: "change".to_owned(),
            replace: Some(String::new()),
            ..Query::default()
        });
        if let Some((ask, _)) = change.ask("") {
            let files = item.files.clone();
            let found = SearchResult {
                files,
                ..SearchResult::default()
            };
            change.answered(ask, Ok(found));
        }
        self.change = Some(change);
        true
    }

    /// Forgets the change, but for one on its way: a person must hear what came of it.
    pub(super) fn drop_change(&mut self) -> bool {
        let still = self.change.take_if(|change| !change.changing());
        still.is_some()
    }

    pub(super) fn lose_change(&mut self) {
        if self.change.as_ref().is_some_and(Finder::changing) {
            self.change_done(None);
        }
    }
}

/// The rows a change is shown in: each file, then each of its lines.
pub fn rows(change: &Finder) -> impl Iterator<Item = (&SearchFile, Option<&SearchHit>)> {
    let files = change.files().iter();
    files.flat_map(|file| {
        let hits = file.hits.iter().map(move |hit| (file, Some(hit)));
        std::iter::once((file, None)).chain(hits)
    })
}
