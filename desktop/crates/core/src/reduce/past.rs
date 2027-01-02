//! Files' timelines: each open one keeps Yi's own [`Past`], which says what to ask the server and
//! holds what it answered, and the last line of each file somebody asked "who wrote this" of.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use yi_types::acp_method::{AcpWhyAnswer, AcpWhyResult};
use yi_types::draft::AcpDraftChanged;
use yi_types::history::{HISTORY_METHOD, HistoryAsk, HistoryParams, HistoryResult};
pub use yi_types::history::{HistoryKind, HistoryRow};
pub use yi_types::past::{Against, Past};
use yi_types::past::{line_before, who_wrote};
use yi_types::search::BUSY;

use crate::ids::Millis;
use crate::reduce::drafts::DraftId;
use crate::reduce::state::{Link, Wire};
use crate::wire::frame::Refusal;
use crate::wire::request::Request;

pub(crate) const WHY: &str = "_yi/why";
/// How long an ask a busy worker turned away waits before it is made again.
const AGAIN: Millis = Millis(2_000);
/// JSON-RPC's "method not found", from a server that predates timelines.
const UNKNOWN: i64 = -32601;

/// What a person does to a file's timeline.
#[derive(Debug, Clone, PartialEq)]
pub enum PastAct {
    /// It shows, on the change that wrote the line last asked about when there is one.
    Open,
    Close,
    Pick(usize),
    /// The next page of changes.
    More,
    Compare(Against),
    /// The picked version goes into the file as words not yet saved.
    Restore,
    /// The one the picked change replaced does.
    Before,
    /// Who wrote this 0-based line of the text shown.
    Who(usize),
    /// What was said of a line goes.
    Forget,
}

/// One open timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct Timeline {
    pub past: Past,
    /// Why the last version asked for did not go back.
    pub said: Option<String>,
    again: Option<Millis>,
    /// The file on disk, as the server last said it is.
    disk: Option<Option<String>>,
}

/// Who wrote a line, or that the server has not said yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wrote {
    /// The line as the person sees it, from 1.
    pub line: usize,
    pub said: Option<String>,
    /// The timeline row that wrote it.
    pub row: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pasts {
    open: BTreeMap<DraftId, Timeline>,
    wrote: BTreeMap<DraftId, Wrote>,
}

impl Pasts {
    pub fn get(&self, id: &DraftId) -> Option<&Timeline> {
        self.open.get(id)
    }

    pub fn wrote(&self, id: &DraftId) -> Option<&Wrote> {
        self.wrote.get(id)
    }

    pub(crate) fn forget(&mut self, id: &DraftId) {
        self.wrote.remove(id);
    }

    /// When the first ask a busy worker turned away is made again.
    pub(crate) fn due(&self) -> impl Iterator<Item = Millis> + '_ {
        self.open.values().filter_map(|open| open.again)
    }
}

impl Wire {
    pub(crate) fn past(&mut self, id: DraftId, act: PastAct, out: &mut Vec<Request>) {
        match act {
            PastAct::Open => {
                self.drafts.watch(&id);
                let seek = self.pasts.wrote.remove(&id).and_then(|wrote| wrote.row);
                self.pasts
                    .open
                    .entry(id.clone())
                    .or_insert_with(|| Timeline {
                        past: Past::new(&id.path, seek),
                        said: None,
                        again: None,
                        disk: None,
                    });
            }
            PastAct::Close => _ = self.pasts.open.remove(&id),
            PastAct::Forget => self.pasts.forget(&id),
            PastAct::Who(line) => self.ask_who(&id, line, out),
            act => {
                if let Some(open) = self.pasts.open.get_mut(&id) {
                    open.said = None;
                    match act {
                        PastAct::Pick(row) => open.past.pick(row),
                        PastAct::More => open.past.more(),
                        PastAct::Compare(with) => open.past.compare(with),
                        PastAct::Before => open.past.restore_before(),
                        _ => open.past.restore(),
                    }
                }
            }
        }
        self.send_pasts(self.seen, out);
    }

    fn ask_who(&mut self, id: &DraftId, at: usize, out: &mut Vec<Request>) {
        let draft = self.drafts.get(id).filter(|draft| draft.ready());
        // The clash's own bar says what comes first.
        if draft.is_some_and(|draft| draft.clash().is_some()) {
            return;
        }
        let line = draft.map_or(Some(at), |draft| line_before(draft.was(), &draft.text, at));
        let said = match line {
            None => Some("You"),
            Some(_) if !matches!(self.link, Link::Up { .. }) => Some("No connection"),
            Some(_) => None,
        };
        let wrote = Wrote {
            line: at.saturating_add(1),
            said: said.map(str::to_owned),
            row: None,
        };
        self.pasts.wrote.insert(id.clone(), wrote);
        if let (None, Some(line)) = (said, line) {
            let lines = [line.saturating_add(1)];
            let params = json!({"sessionId": id.thread.as_str(), "path": id.path, "lines": lines});
            self.call(WHY, params, self.seen, out);
        }
    }

    /// The words for a refusal; none for an ask that is made again by itself.
    fn past_refused(&self, why: &Refusal) -> Option<String> {
        Some(match why {
            Refusal::Server { code: UNKNOWN, .. } => self.older(),
            Refusal::Server { code: BUSY, .. }
            | Refusal::TimedOut
            | Refusal::Lost
            | Refusal::Unsent => {
                return None;
            }
            Refusal::Server { message, .. } => message.clone(),
        })
    }

    pub(crate) fn who_told(&mut self, id: &DraftId, answer: Result<Value, &Refusal>) {
        let told = match answer {
            Ok(result) => serde_json::from_value::<AcpWhyResult>(result)
                .map_err(|why| format!("Bad answer: {why}")),
            Err(why) => Err(self.past_refused(why).unwrap_or_else(|| why.to_string())),
        };
        // The chat's own change by who and the turn: its title is the line's file again.
        let named = |answer: &AcpWhyAnswer| match answer {
            AcpWhyAnswer::Uncommitted { by: Some(by), .. } => (by.under(), Some(by.id.clone())),
            answer => who_wrote(answer),
        };
        let (said, row) = match told.map(|told| told.answers.first().map(named)) {
            Ok(Some(told)) => told,
            Ok(None) => ("Unknown".to_owned(), None),
            Err(why) => (why, None),
        };
        if let Some(wrote) = self.pasts.wrote.get_mut(id) {
            (wrote.said, wrote.row) = (Some(said), row);
        }
    }

    pub(crate) fn past_told(
        &mut self,
        id: &DraftId,
        answer: Result<Value, &Refusal>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let answer = match answer {
            Ok(result) => serde_json::from_value::<HistoryResult>(result)
                .map_err(|why| Some(format!("Bad answer: {why}"))),
            Err(why) => Err(self.past_refused(why)),
        };
        let Some(open) = self.pasts.open.get_mut(id) else {
            return;
        };
        let answer = match answer {
            Err(None) => {
                open.past.lost();
                open.again = Some(Millis(at.0.saturating_add(AGAIN.0)));
                return;
            }
            Err(Some(why)) => Err(why),
            Ok(told) => Ok(told),
        };
        match open.past.answered(answer) {
            Ok(Some(text)) => match self.drafts.put_back(id, text) {
                Ok(()) => _ = self.pasts.open.remove(id),
                Err(why) => open.said = Some(why),
            },
            Ok(None) => {}
            Err(why) => open.said = Some(why),
        }
        self.send_pasts(at, out);
    }

    /// Asks what each open timeline has to ask, one at a time each.
    pub(crate) fn send_pasts(&mut self, now: Millis, out: &mut Vec<Request>) {
        if !matches!(self.link, Link::Up { .. }) {
            return;
        }
        let mut asks: Vec<(DraftId, HistoryAsk)> = Vec::new();
        for (id, open) in &mut self.pasts.open {
            if open.again.is_some_and(|again| again > now) {
                continue;
            }
            open.again = None;
            asks.extend(open.past.ask().map(|ask| (id.clone(), ask)));
        }
        for (id, ask) in asks {
            let session_id = id.thread.as_str().to_owned();
            let path = id.path;
            if let Ok(params) = serde_json::to_value(HistoryParams {
                session_id,
                path,
                ask,
            }) {
                self.call(HISTORY_METHOD, params, now, out);
            }
        }
    }

    /// The server's word that a file moved: a timeline of it is read again.
    pub(crate) fn past_moved(&mut self, id: &DraftId, notice: &AcpDraftChanged) {
        if let Some(open) = self.pasts.open.get_mut(id)
            && open.disk.replace(notice.disk.clone()).as_ref() != Some(&notice.disk)
        {
            open.past.moved();
        }
    }

    /// A turn or a commit of `thread` ended, or its worker or the link started over: its timelines,
    /// or every one, are read again.
    pub(crate) fn look_pasts(
        &mut self,
        thread: Option<&crate::ids::ThreadId>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        for (id, open) in &mut self.pasts.open {
            if thread.is_none_or(|thread| *thread == id.thread) {
                open.again = None;
                open.past.moved();
            }
        }
        self.send_pasts(at, out);
    }
}

pub mod stand_in;
#[cfg(test)]
mod tests;
