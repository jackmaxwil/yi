//! Files being edited: each keeps the text the person sees and Yi's own [`Buffer`], which says
//! what to ask the server so that text is kept there, shared with other apps and saved.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use yi_types::draft::{
    AcpDraftChanged, BACK, Buffer, DRAFT_METHOD, DraftAsk, DraftParams, DraftResult,
};
pub use yi_types::draft::{Clash, GONE, Splice, changed_lines};
use yi_types::edits::FileEdits;
use yi_types::event::AgentEvent;
use yi_types::lang::SETTLE_FIRST;
use yi_types::search::BUSY;
use yi_types::settle::BringAsk;
use yi_types::settle_screen::Clashes;
pub use yi_types::steps::{Step, Swap, carry, follow, row_after};

use crate::ids::{Millis, ThreadId};
use crate::reduce::state::{Link, Wire};
use crate::wire::frame::Refusal;
use crate::wire::request::Request;

/// An edit goes this long after the last key, and at least this often while typing goes on.
pub const PAUSE: Millis = Millis(150);
pub const LONGEST: Millis = Millis(500);
/// How long a refused ask waits before it is made again.
const AGAIN: Millis = Millis(2_000);
/// Bytes of files kept; past it the ones looked at longest ago go, never one with words of its own.
const KEPT: usize = 16 * 1024 * 1024;
/// JSON-RPC's "method not found", from a server that predates drafts.
pub(super) const UNKNOWN: i64 = -32601;
/// JSON-RPC's "invalid params", also from a server that predates the peek.
const INVALID: i64 = -32602;

/// A file by the thread it is edited through and its whole path on the thread's machine.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DraftId {
    pub thread: ThreadId,
    pub path: String,
}

/// What a person does to a file.
#[derive(Debug, Clone, PartialEq)]
pub enum DraftAct {
    /// The file shows: how it stands is asked, once.
    Open,
    /// The same for a passing look: a server watches only so many files, and this is not one.
    Peek,
    /// The text is now this.
    Type(String),
    Save,
    /// Their text stays, over the file as it was shown to them.
    Keep,
    /// The file's text in place of theirs.
    Take,
    Settle(SettleAct),
}

#[derive(Debug, Clone, PartialEq)]
pub enum DraftMsg {
    Act(DraftId, DraftAct),
    /// The branch a thread's checkout began from, brought into it.
    Bring(ThreadId, BringAsk),
    /// The work in a thread's checkout, merged into its project folder.
    Merge(ThreadId, MergeAsk),
    /// The time is now this: what is due is sent. A window's poll sends it, as
    /// [`Wire::drafts_due`] asks.
    Now(Millis),
    /// The app is leaving: what waits for a pause is sent.
    Leave,
}

/// When a file's next ask goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum When {
    /// With the next answer or notice, if there is anything to ask.
    #[default]
    Idle,
    /// Typed into since the clock was last read.
    Typed,
    At(Millis),
    Now,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Draft {
    pub text: String,
    /// Moves with every change of the text: an editor that has not made it takes it then.
    pub stamp: u64,
    /// That change was the person's own, made another way than by typing, which undo takes back.
    pub own: bool,
    /// When the server last said it holds what was typed.
    pub kept: Option<Millis>,
    /// Why the last ask was refused.
    pub refused: Option<String>,
    /// The thread's own agent wrote the file under words not saved, as its edit's result said.
    pub by_yi: bool,
    /// What came of the last answer to a clash, until the next.
    pub said: Option<String>,
    settling: Option<Clashes>,
    buffer: Buffer,
    /// Only looked at so far, so the server does not watch it.
    peeks: bool,
    /// The path the server names the file by in its notices.
    named: String,
    /// When the first words not yet sent were typed.
    since: Option<Millis>,
    when: When,
    looked: u64,
}

impl Draft {
    pub fn ready(&self) -> bool {
        self.buffer.ready()
    }

    pub fn read_only(&self) -> Option<&str> {
        self.buffer.read_only()
    }

    /// Whether the file may be typed into now.
    pub fn writable(&self) -> bool {
        self.ready() && self.read_only().is_none()
    }

    pub fn dirty(&self) -> bool {
        self.buffer.dirty(&self.text)
    }

    /// Whether the server holds the text as it is now.
    pub fn safe(&self) -> bool {
        self.buffer.settled(&self.text)
    }

    pub fn clash(&self) -> Option<&Clash> {
        self.buffer.clash()
    }

    pub fn was(&self) -> &str {
        self.buffer.was()
    }

    pub fn base(&self) -> Option<&str> {
        self.buffer.base()
    }

    /// Why nothing changes the text all over at once: it clashes, or its clashes cover it.
    pub(crate) fn shut(&self) -> Option<String> {
        let first = self.buffer.settles_first("ask again");
        first.or_else(|| self.settling.is_some().then(|| SETTLE_FIRST.to_owned()))
    }

    /// Whether leaving now would lose words, or a save the person asked for.
    fn owes(&self) -> bool {
        self.writable() && !self.safe()
    }

    fn put(&mut self, text: String) {
        self.text = text;
        self.own = false;
        self.stamp = self.stamp.saturating_add(1);
    }

    fn typed(&mut self, text: String) {
        if !self.writable() || text == self.text {
            return;
        }
        if self.when != When::Now {
            self.when = When::Typed;
        }
        self.put(text);
    }

    /// Whether it may ask at `now`; words typed since the clock was last read start their pause.
    fn due(&mut self, now: Millis) -> bool {
        let later = |from: Millis, wait: Millis| Millis(from.0.saturating_add(wait.0));
        if self.when == When::Typed {
            let since = *self.since.get_or_insert(now);
            self.when = When::At(later(now, PAUSE).min(later(since, LONGEST)));
        }
        if matches!(self.when, When::At(due) if due > now) {
            return false;
        }
        (self.when, self.since) = (When::Idle, None);
        true
    }

    fn lost(&mut self, retry: Option<Millis>) {
        self.buffer.lost();
        self.settling.iter_mut().for_each(Clashes::look);
        self.when = retry.map_or(When::Idle, When::At);
    }
}

/// Every file being edited.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Drafts {
    files: BTreeMap<DraftId, Draft>,
    looks: u64,
}

impl Drafts {
    pub fn get(&self, id: &DraftId) -> Option<&Draft> {
        self.files.get(id)
    }

    /// The files of `thread` whose text on disk moved away from the person's.
    pub fn clashing<'a>(&'a self, thread: &'a ThreadId) -> impl Iterator<Item = &'a DraftId> {
        let files = self.files.iter();
        files.filter_map(move |(id, d)| (id.thread == *thread && d.clash().is_some()).then_some(id))
    }

    /// The files with words no server has yet, or a save it has not made.
    pub fn owed(&self) -> impl Iterator<Item = (&DraftId, &Draft)> {
        self.files.iter().filter(|(_, draft)| draft.owes())
    }

    /// Makes an older text of a file its words, as if they were typed: saved by nobody yet. A
    /// file that is gone is typed back; why not, for one that only shows.
    pub(crate) fn put_back(&mut self, id: &DraftId, text: String) -> Result<(), String> {
        let draft = self.files.get_mut(id).ok_or("The file is not open")?;
        if let Some(why) = draft.buffer.settles_first(BACK) {
            return Err(why);
        }
        if draft.buffer.bring_back() {
            draft.text.clear();
        }
        if draft.writable() {
            // Clashes all answered give way to the text that is there now.
            draft.settling = None;
            draft.typed(text);
            draft.own = true;
            return Ok(());
        }
        let why = draft.read_only().unwrap_or("it has not opened yet");
        Err(format!("Read only: {why}"))
    }

    /// A file whose timeline shows is no passing look: its next change must be heard of.
    pub(crate) fn watch(&mut self, id: &DraftId) {
        if let Some(draft) = self.files.get_mut(id).filter(|draft| draft.peeks) {
            draft.peeks = false;
            draft.buffer.look();
            draft.when = When::Now;
        }
    }

    /// The words just put into `id` are the person's own, though no key typed them.
    pub(crate) fn owned(&mut self, id: &DraftId) {
        if let Some(draft) = self.files.get_mut(id) {
            draft.own = true;
        }
    }

    /// The person changed files of `thread` another way in this app, and `undo` puts them back.
    pub(crate) fn mine(&mut self, thread: &ThreadId, undo: &[FileEdits]) {
        for (id, draft) in &mut self.files {
            let undo = undo.iter().filter(|_| id.thread == *thread);
            if let Some(undo) = undo.into_iter().find(|undo| undo.path == draft.named) {
                draft.buffer.mine(undo);
            }
        }
    }

    /// Lets go of the files of `gone` threads whose every word a server has.
    pub(super) fn forget(&mut self, gone: &BTreeSet<ThreadId>) {
        let owes = |draft: &Draft| !draft.safe() || draft.dirty();
        self.files
            .retain(|id, draft| !gone.contains(&id.thread) || owes(draft));
    }

    fn open(&mut self, id: &DraftId) -> &mut Draft {
        self.looks = self.looks.saturating_add(1);
        let held = |files: &BTreeMap<DraftId, Draft>| -> usize {
            // A file not yet read, or a short one, still counts for what is kept around it.
            files.values().map(|d| d.text.len().max(64 * 1024)).sum()
        };
        while held(&self.files) >= KEPT && !self.files.contains_key(id) {
            let idle = self.files.iter().filter(|(_, d)| d.safe() && !d.dirty());
            let oldest = idle.min_by_key(|(_, draft)| draft.looked);
            let Some(oldest) = oldest.map(|(id, _)| id.clone()) else {
                break;
            };
            self.files.remove(&oldest);
        }
        let fresh = || Draft {
            buffer: Buffer::new(),
            named: id.path.clone(),
            ..Draft::default()
        };
        let draft = self.files.entry(id.clone()).or_insert_with(fresh);
        draft.looked = self.looks;
        draft
    }
}

impl Wire {
    /// What a person does about a host that predates an ask.
    pub fn older(&self) -> String {
        let host = self.host.as_deref().unwrap_or("this computer");
        format!("Update Yi on {host}")
    }

    pub(crate) fn draft(&mut self, msg: DraftMsg, out: &mut Vec<Request>) {
        let (id, act) = match msg {
            DraftMsg::Act(id, act) => (id, act),
            DraftMsg::Bring(thread, ask) => {
                self.bring(thread, ask);
                return self.send_settles(self.seen, out);
            }
            DraftMsg::Merge(thread, ask) => {
                return self.merge_home(&thread, ask, self.seen, out);
            }
            DraftMsg::Now(now) => {
                let now = self.clock(now);
                return self.send_drafts(now, out);
            }
            DraftMsg::Leave => {
                for draft in self.drafts.files.values_mut().filter(|d| d.owes()) {
                    draft.when = When::Now;
                }
                return self.send_drafts(self.seen, out);
            }
        };
        let waits = self.threads.get(&id.thread);
        let waits = waits.is_some_and(|thread| thread.prefill.is_some() || thread.unsent.is_some());
        let act = match act {
            DraftAct::Settle(SettleAct::Ask { full }) => DraftAct::Settle(SettleAct::Ask {
                full: full || waits,
            }),
            act => act,
        };
        let fresh = self.drafts.get(&id).is_none();
        let draft = self.drafts.open(&id);
        draft.by_yi &= !matches!(act, DraftAct::Keep | DraftAct::Take);
        if act != DraftAct::Open {
            draft.said = None;
        }
        let watched = matches!(act, DraftAct::Open | DraftAct::Settle(_));
        if watched && std::mem::take(&mut draft.peeks) {
            draft.buffer.look();
        }
        let mut asked = None;
        match act {
            DraftAct::Type(text) => {
                draft.typed(text);
                // Said of a line that may stand elsewhere now.
                return self.pasts.forget(&id);
            }
            DraftAct::Open => {}
            DraftAct::Settle(act) => asked = draft.settle(act),
            // An answer may still be on its way; what is open then is not saved.
            DraftAct::Save => match &mut draft.settling {
                Some(clashes) => clashes.save(),
                None => draft.buffer.save(),
            },
            DraftAct::Peek => draft.peeks |= fresh,
            DraftAct::Keep => draft.buffer.keep_mine(),
            DraftAct::Take => draft.buffer.take_theirs(&draft.text),
        }
        draft.when = When::Now;
        if let Some(asked) = asked
            && let Some(thread) = self.threads.get_mut(&id.thread)
        {
            thread.prefill = Some(asked);
        }
    }

    /// Sends the words typed in `id` with the next ask, whatever is left of their pause.
    pub(crate) fn hurry(&mut self, id: &DraftId) {
        if let Some(draft) = self.drafts.files.get_mut(id)
            && matches!(draft.when, When::Typed | When::At(_))
            && draft.refused.is_none()
        {
            draft.when = When::Now;
        }
    }

    /// How long until [`DraftMsg::Now`] would send something: zero when it is due, none when
    /// nothing is or the server is not there.
    pub fn drafts_due(&self, now: Millis) -> Option<Millis> {
        let up = matches!(self.link, Link::Up { .. });
        let waits = self.drafts.files.values().filter(|_| up);
        let pasts = self.pasts.due().filter(|_| up);
        let pasts = pasts.map(|due| due.0.saturating_sub(now.0));
        let waits = waits.filter_map(|draft| match draft.when {
            When::Idle => None,
            When::Typed | When::Now => Some(0),
            When::At(due) => Some(due.0.saturating_sub(now.0)),
        });
        waits.chain(pasts).min().map(Millis)
    }

    /// Asks what each file has to ask, one at a time a file.
    pub(crate) fn send_drafts(&mut self, now: Millis, out: &mut Vec<Request>) {
        if !matches!(self.link, Link::Up { .. }) {
            return;
        }
        self.send_pasts(now, out);
        let mut asks = Vec::new();
        for (id, draft) in &mut self.drafts.files {
            if !draft.due(now) {
                continue;
            }
            draft.save_settled();
            if let Some(ask) = draft.buffer.next(&draft.text) {
                let ask = match ask {
                    DraftAsk::Open if draft.peeks => DraftAsk::Peek,
                    ask => ask,
                };
                // The server watches a file from the first thing done to it.
                draft.peeks &= ask == DraftAsk::Peek;
                asks.push(DraftParams {
                    session_id: id.thread.as_str().to_owned(),
                    path: id.path.clone(),
                    ask,
                });
            }
        }
        for ask in asks {
            if let Ok(params) = serde_json::to_value(ask) {
                self.call(DRAFT_METHOD, params, now, out);
            }
        }
        self.send_settles(now, out);
    }

    pub(crate) fn drafted(
        &mut self,
        id: &DraftId,
        answer: Result<Value, &Refusal>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let older = self.older();
        let Some(draft) = self.drafts.files.get_mut(id) else {
            return;
        };
        let again = Some(Millis(at.0.saturating_add(AGAIN.0)));
        let answer = match answer {
            Ok(result) => serde_json::from_value::<DraftResult>(result)
                .map_err(|why| format!("Bad answer: {why}")),
            Err(Refusal::Server { code: BUSY, .. } | Refusal::TimedOut) => {
                return draft.lost(again);
            }
            Err(Refusal::Lost | Refusal::Unsent) => return draft.lost(None),
            // A project that restarts ends its worker with the ask still out.
            Err(why) if why.unknown() => return draft.lost(again),
            Err(Refusal::Server { code: INVALID, .. }) if draft.peeks => {
                draft.peeks = false;
                return draft.lost(Some(at));
            }
            Err(Refusal::Server { code: UNKNOWN, .. }) => Err(older),
            Err(Refusal::Server { message, .. }) => Err(message.clone()),
        };
        if let Ok(result) = &answer {
            draft.named.clone_from(&result.path);
        }
        let clashed = draft.clash().is_some();
        let told = draft.buffer.answered(answer, &draft.text);
        draft.by_yi &= !clashed || draft.clash().is_some();
        if let Some(text) = told.replace {
            draft.put(text);
            draft.own = told.own;
        }
        if told.kept {
            draft.kept = Some(at);
        }
        if told.saved {
            draft.settling = None;
        }
        // Words typed while the ask was out have waited long enough.
        if draft.when != When::Idle {
            draft.when = When::Now;
        }
        if told.refused.is_some() {
            draft.when = again.map_or(When::Idle, When::At);
        }
        draft.refused = told.refused;
        self.send_drafts(at, out);
    }

    /// The server's word that a file or its draft moved.
    pub(crate) fn draft_told(
        &mut self,
        thread: &ThreadId,
        notice: &AcpDraftChanged,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        let mut moved = None;
        for (id, draft) in &mut self.drafts.files {
            if id.thread == *thread && draft.named == notice.path {
                draft.buffer.told(notice);
                draft.settling.iter_mut().for_each(Clashes::look);
                moved = Some(id.clone());
            }
        }
        self.look_bring(thread);
        if let Some(id) = moved {
            self.past_moved(&id, notice);
        }
        self.send_drafts(at, out);
    }

    /// The agent of `thread` ended a step that wrote a file: one with unsaved words says so.
    pub(crate) fn yi_wrote(&mut self, thread: &ThreadId, event: &AgentEvent) {
        let AgentEvent::ToolExecutionEnd { result, .. } = event else {
            return;
        };
        let patch = result.details.get("patch").and_then(Value::as_str);
        let written = patch.unwrap_or_default().lines();
        let written: Vec<_> = written.filter_map(|l| l.strip_prefix("+++ b/")).collect();
        for (id, draft) in &mut self.drafts.files {
            if id.thread == *thread && draft.dirty() {
                draft.by_yi |= written.contains(&draft.named.as_str());
            }
        }
    }

    /// A connection or a worker started over: what each file of `thread`, or of every thread,
    /// stands at is asked again.
    pub(crate) fn look_drafts(
        &mut self,
        thread: Option<&ThreadId>,
        at: Millis,
        out: &mut Vec<Request>,
    ) {
        for (id, draft) in &mut self.drafts.files {
            if thread.is_none_or(|thread| *thread == id.thread) {
                draft.buffer.look();
                draft.settling.iter_mut().for_each(Clashes::lost);
            }
        }
        let threads: Vec<ThreadId> = self.brings.keys().cloned().collect();
        for id in threads
            .iter()
            .filter(|id| thread.is_none_or(|thread| thread == *id))
        {
            self.look_bring(id);
        }
        let asks = |(id, merge): (&ThreadId, &Merge)| {
            let asks = merge.lost && merge.out.is_none() && merge.stands.is_none();
            (asks && thread.is_none_or(|thread| thread == id)).then(|| id.clone())
        };
        let lost: Vec<ThreadId> = self.merges.iter().filter_map(asks).collect();
        for id in lost {
            self.merge_home(&id, MergeAsk::Look, at, out);
        }
        self.look_pasts(thread, at, out);
        self.send_drafts(at, out);
    }
}

mod settle;
pub use settle::{Bring, Brings, Merge, MergeAsk, Merges, SettleAct};

/// The clashes of a file as every app draws them.
pub mod clashes {
    pub use yi_types::settle::{
        BringAsk, BringFile, BringResult, Side, Spot, Whole, spots, text_of,
    };
    pub use yi_types::settle_screen::{
        Row, STOP, Screen, Tint, ago, clashing, flush, held_text, lines_of,
    };
}

pub mod stand_in;
#[cfg(test)]
mod tests;
