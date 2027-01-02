//! Searches of a session's folder: each session keeps one [`Finder`], which says what to ask the
//! server and what a press of Replace changes.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use yi_types::edits::{EDITS_METHOD, EditsResult};
use yi_types::search::{BUSY, RESTARTING, SEARCH_METHOD, refusal};
pub use yi_types::search::{Count, Finder, Piece, Query, SearchFile, SearchHit, Tick};

use crate::ids::{Millis, ThreadId};
use crate::reduce::state::{Asked, Link, Wire};
use crate::wire::frame::Refusal;
use crate::wire::request::Request;

/// A search goes this long after the last key.
pub const PAUSE: Millis = Millis(150);
/// How long a server that is changing workers is left before it is asked again.
const AGAIN: Millis = Millis(2_000);
/// Sessions whose search is kept; past it the ones looked at longest ago go.
const KEPT: usize = 16;

/// What a person does to a search.
#[derive(Debug, Clone, PartialEq)]
pub enum SearchAct {
    /// The fields and switches are now these.
    Want(Query),
    /// Return in a field: the same search, now.
    Again,
    /// Keeps or drops a line of a file, or with none the whole file.
    Toggle(String, Option<usize>),
    Replace,
    Undo,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SearchMsg {
    Act(ThreadId, SearchAct),
    /// The time is now this: what is due is sent. A window's poll sends it, as
    /// [`Wire::searches_due`] asks.
    Now(Millis),
}

/// When a session's next ask may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum When {
    #[default]
    Now,
    /// Typed into since the clock was last read.
    Typed,
    At(Millis),
}

#[derive(Debug, Clone, PartialEq, Default)]
struct Search {
    finder: Finder,
    when: When,
    looked: u64,
}

/// Every session's search.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Searches {
    /// Names this app to the server, so its newer search stops its older one and no other app's.
    /// Invariant: two apps under one name would stop each other for good; unnamed, nothing stops.
    pub app: String,
    of: BTreeMap<ThreadId, Search>,
    looks: u64,
}

impl Searches {
    pub fn get(&self, thread: &ThreadId) -> Option<&Finder> {
        self.of.get(thread).map(|search| &search.finder)
    }

    pub(super) fn forget(&mut self, gone: &BTreeSet<ThreadId>) {
        self.of.retain(|thread, _| !gone.contains(thread));
    }

    fn open(&mut self, thread: &ThreadId) -> &mut Search {
        self.looks = self.looks.saturating_add(1);
        while self.of.len() >= KEPT && !self.of.contains_key(thread) {
            let still = self.of.iter().filter(|(_, s)| !s.finder.changing());
            let oldest = still.min_by_key(|(_, search)| search.looked);
            let Some(oldest) = oldest.map(|(thread, _)| thread.clone()) else {
                break;
            };
            self.of.remove(&oldest);
        }
        let app = match self.app.as_str() {
            "" => String::new(),
            app => format!("{app}-{}", thread.as_str()),
        };
        let fresh = || Search {
            finder: Finder::new(app),
            ..Search::default()
        };
        let search = self.of.entry(thread.clone()).or_insert_with(fresh);
        search.looked = self.looks;
        search
    }
}

impl Wire {
    pub(crate) fn search(&mut self, msg: SearchMsg, out: &mut Vec<Request>) {
        let (thread, act) = match msg {
            SearchMsg::Act(thread, act) => (thread, act),
            SearchMsg::Now(now) => {
                let now = self.clock(now);
                return self.send_searches(now, out);
            }
        };
        let up = matches!(self.link, Link::Up { .. });
        let search = self.searches.open(&thread);
        let changed = match act {
            SearchAct::Want(query) => {
                if search.finder.want(query) {
                    search.when = When::Typed;
                }
                return;
            }
            SearchAct::Again => {
                search.finder.again();
                search.when = When::Now;
                return;
            }
            SearchAct::Toggle(path, line) => return search.finder.toggle(&path, line),
            // Invariant: a change is sent now or not at all; none waits for a connection.
            SearchAct::Replace | SearchAct::Undo if !up => return,
            SearchAct::Replace => search.finder.replace(thread.as_str()),
            SearchAct::Undo => search.finder.undo(thread.as_str()),
        };
        if let Some(Ok(params)) = changed.map(serde_json::to_value) {
            self.call(EDITS_METHOD, params, self.seen, out);
        }
    }

    /// How long until [`SearchMsg::Now`] would send something: zero when it is due, none when
    /// nothing is or the server is not there.
    pub fn searches_due(&self, now: Millis) -> Option<Millis> {
        let up = matches!(self.link, Link::Up { .. });
        let owing = (self.searches.of.values()).filter(|search| up && search.finder.owes());
        let waits = owing.map(|search| match search.when {
            When::Now | When::Typed => 0,
            When::At(due) => due.0.saturating_sub(now.0),
        });
        waits.min().map(Millis)
    }

    pub(crate) fn send_searches(&mut self, now: Millis, out: &mut Vec<Request>) {
        if !matches!(self.link, Link::Up { .. }) {
            return;
        }
        let mut asks = Vec::new();
        for (thread, search) in &mut self.searches.of {
            if search.when == When::Typed {
                search.when = When::At(Millis(now.0.saturating_add(PAUSE.0)));
            }
            if matches!(search.when, When::At(due) if due > now) {
                continue;
            }
            search.when = When::Now;
            asks.extend(search.finder.ask(thread.as_str()));
        }
        for (ask, params) in asks {
            let Ok(params) = serde_json::to_value(params) else {
                continue;
            };
            let id = self.call(SEARCH_METHOD, params, now, out);
            let sent = self.pending.get_mut(&id).map(|pending| &mut pending.asked);
            if let Some(Asked::Search { ask: number, .. }) = sent {
                *number = ask;
            }
        }
    }

    pub(crate) fn searched(
        &mut self,
        thread: &ThreadId,
        ask: u64,
        answer: Result<Value, &Refusal>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let Some(search) = self.searches.of.get_mut(thread) else {
            return;
        };
        match self::answer(answer) {
            Some(answer) => search.finder.answered(ask, answer),
            None => {
                search.finder.unanswered();
                search.when = When::At(Millis(at.0.saturating_add(AGAIN.0)));
            }
        }
        // The next page goes at once; words typed meanwhile keep their pause.
        self.send_searches(at, out);
    }

    pub(crate) fn edited(
        &mut self,
        thread: &ThreadId,
        answer: Result<Value, &Refusal>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let Some(search) = self.searches.of.get_mut(thread) else {
            return;
        };
        // Refused before it was carried out, by a worker that was going away.
        let busy = matches!(answer, Err(Refusal::Server { code: BUSY, .. }));
        match self::answer(answer) {
            Some(answer) => {
                let made = answer.as_ref().ok();
                self.drafts
                    .mine(thread, made.map_or(&[], |made: &EditsResult| &made.undo));
                search.finder.changed(answer);
            }
            None if busy => (search.finder).changed(Err(RESTARTING.to_owned())),
            None => search.finder.unsure(),
        }
        search.when = When::Now;
        self.send_searches(at, out);
        self.send_drafts(at, out);
    }
}

/// The body of an answer or the refusal in plain words; none for one that never came.
fn answer<T: serde::de::DeserializeOwned>(
    answer: Result<Value, &Refusal>,
) -> Option<Result<T, String>> {
    Some(match answer {
        Ok(result) => serde_json::from_value(result)
            .map_err(|why| format!("Yi's answer could not be read: {why}")),
        Err(Refusal::Server { code, .. }) if *code == BUSY => return None,
        Err(Refusal::Server { code, message }) => Err(refusal(
            &serde_json::json!({"code": code, "message": message}),
        )),
        Err(Refusal::Lost | Refusal::Unsent | Refusal::TimedOut) => return None,
    })
}

pub mod stand_in;
#[cfg(test)]
mod tests;
