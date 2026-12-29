//! A change that reaches other files than the open one: seen line by line, then made in all or,
//! where one moved on, in none. A write that fails ends it, and what was made is said.

use serde_json::Value;

use super::ask::UNCHANGED;
use super::{Ask, Found, Help, MOVED, word};
use crate::acp_method::LspItem;
use crate::draft::Splice;
use crate::edits::{EditsKind, EditsParams, EditsResult, FileEdits};
use crate::search::{BUSY, Finder, RESTARTING, SearchFile, SearchHit, refusal};
use crate::steps::follow;

const LOST: &str = "No answer came. Look at the files to see what was changed.";

/// What a file whose clashes or timeline stand where its text does is not changed for.
pub const SETTLE_FIRST: &str = "Settle this file first, then ask again.";
pub const UNDER_TIMELINE: &str = "Close the timeline first, then ask again.";

const UNNAMED: &str = "Put the cursor on a name to rename it.";

impl Help {
    /// Why the text may not be changed now, which the app says before each question it asks here:
    /// what would change it says so in place of doing it.
    pub fn shut(&mut self, why: Option<String>) {
        if self.shut != why {
            let shut = self.shut.as_ref();
            self.refusal.take_if(|said| Some(&*said) == shut);
        }
        self.shut = why;
    }

    /// Whether `ask` changes the text while it may not be; then the note says why.
    pub(super) fn refuses(&mut self, ask: &Ask) -> bool {
        let why = self.shut.clone().filter(|_| ask.changes());
        let refused = why.is_some();
        self.refusal = why.or_else(|| self.refusal.take());
        refused
    }

    /// The name at the byte `at`, which a person now types a new one for: kept in sight until
    /// [`Ask::Rename`] is answered. None where no name is, and one already asked about goes on.
    pub fn renames(&mut self, at: usize) -> Option<String> {
        let at = word(&self.text, at);
        let name = self.text.get(at.clone()).filter(|name| !name.is_empty());
        let Some(name) = name.map(str::to_owned) else {
            self.unnamed();
            self.refusal = Some(UNNAMED.to_owned());
            return None;
        };
        // The new name given for the one before is for that one.
        self.drop_asks(|ask| matches!(ask, Ask::Rename(_)));
        self.renaming = Some((Some(at.start), name.clone()));
        Some(name)
    }

    /// Where the name to change is; none when none was picked, or another word stands there now.
    pub(super) fn rename_at(&self) -> Option<usize> {
        let (at, name) = self.renaming.as_ref()?;
        at.filter(|at| self.text.get(word(&self.text, *at)) == Some(name))
    }

    /// Lets go of a name nobody gave a new one for; one that is asked about is kept for its answer.
    pub(super) fn unnamed(&mut self) {
        let mut asked =
            (self.out.iter().map(|out| &out.ask)).chain(self.wants.iter().map(|w| &w.1));
        let asked = asked.any(|ask| matches!(ask, Ask::Rename(_)));
        self.renaming.take_if(|_| !asked);
    }

    /// Lets the old name go once `ask`, answered, was its rename and is not to be asked again.
    pub(super) fn renamed(&mut self, ask: &Ask) {
        let renames = |ask: &Ask| matches!(ask, Ask::Rename(_));
        let again = self.wants.iter().any(|(_, ask, _)| renames(ask));
        self.renaming.take_if(|_| renames(ask) && !again);
    }

    /// What `ask` was about is gone from the text, which only one who waits for it hears.
    pub(super) fn lost(&mut self, ask: &Ask) {
        if ask.by_hand() {
            self.refusal = Some(MOVED.to_owned());
        }
        self.renamed(ask);
    }

    /// Moves the questions a person waits for with the words they are about.
    pub(super) fn waiting_after(&mut self, splice: &Splice) {
        for (due, ask, at) in std::mem::take(&mut self.wants) {
            if !ask.by_hand() {
                self.wants.push((due, ask, at));
                continue;
            }
            match ask.after(at, splice) {
                (ask, Some(at)) => self.wants.push((due, ask, at)),
                (ask, None) => self.lost(&ask),
            }
        }
    }

    /// Once the person types or moves on, forgets a refusal and what they still waited for: its
    /// answer would take the caret or the keys from what they do now.
    pub(super) fn acted(&mut self, text: &str, caret: usize) {
        if (self.refusal.is_some() || self.waiting()) && self.acts(text, caret) {
            self.refusal = None;
            self.let_go();
        }
    }

    /// Whether an answer is still to come that would come between the person and the text.
    pub fn awaited(&self) -> bool {
        let out = self.out.iter().any(|out| out.ask.interrupts());
        !self.apart && (out || self.wants.iter().any(|(_, ask, _)| ask.interrupts()))
    }

    /// Ends those questions, as when a person leaves the file. One a starting server put off is
    /// asked again for the file, or "still checking" would stay with nobody waiting.
    pub fn let_go(&mut self) {
        if self.awaited() {
            self.drop_asks(Ask::interrupts);
            if self.state == "starting" {
                self.want(Ask::Problems, 0, 0);
            }
        }
    }

    /// Invariant: an app moves its caret through others' words by [`follow`], so one that stands
    /// elsewhere was moved by the person, as were words taken away beside it.
    fn acts(&self, text: &str, caret: usize) -> bool {
        if *text == *self.text {
            return caret != self.caret;
        }
        let all = Splice::all_between(&self.text, text);
        let beside = |one: &Splice| {
            let end = one.at.saturating_add(one.cut);
            one.cut > 0 && (end == self.caret || (one.at == self.caret && one.put.is_empty()))
        };
        follow(&all, self.caret, self.caret).1 != caret || all.iter().any(beside)
    }

    /// Whether what is asked from now on is shown `apart` from the text, in a list of its own:
    /// then typing goes on and ends nothing.
    pub fn apart(&mut self, apart: bool) {
        self.apart = apart;
    }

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
        if self.offline && (change.changing() || change.said().is_some_and(|said| said.failed)) {
            return None;
        }
        let sent = match back {
            true => change.undo(session),
            false => change.replace(session),
        };
        if self.offline {
            change.changed(Err(UNCHANGED.to_owned()));
            return None;
        }
        sent
    }

    /// Lets go of what a person waits for and tells them: they look elsewhere by the time it could
    /// be sent again.
    pub(super) fn lose_asked(&mut self) {
        let asked = (self.out.iter().map(|out| &out.ask)).chain(self.wants.iter().map(|w| &w.1));
        let asked: Vec<Ask> = asked.filter(|ask| ask.by_hand()).cloned().collect();
        self.out.retain(|out| !out.ask.by_hand());
        self.wants.retain(|(_, ask, _)| !ask.by_hand());
        for ask in &asked {
            self.refusal = Some("The connection was lost. Ask again.".to_owned());
            self.renamed(ask);
        }
    }

    /// What came of [`Help::make`]: the host's result, its JSON-RPC error, or none when no
    /// answer came. Says what puts the files back: in one that is open it is an edit of theirs.
    pub fn change_done(&mut self, answer: Option<Result<Value, Value>>) -> Vec<FileEdits> {
        let Some(change) = &mut self.change else {
            return Vec::new();
        };
        let unread = |why| format!("Yi's answer could not be read: {why}");
        let made: Result<EditsResult, String> = match answer {
            Some(Ok(result)) => serde_json::from_value(result).map_err(unread),
            Some(Err(error)) if error["code"] == BUSY => Err(RESTARTING.to_owned()),
            Some(Err(error)) => Err(refusal(&error)),
            None => Err(LOST.to_owned()),
        };
        let undo = made.as_ref().map(|made| made.undo.clone());
        let undo = undo.unwrap_or_default();
        change.changed(made);
        undo
    }

    /// The text with the fix `item` made, and the caret in it. A fix whose edits are still to come
    /// asks for them first, and one that reaches other files waits in [`Help::change`].
    pub fn fix(&mut self, item: &LspItem, now: u64) -> Option<(String, usize)> {
        if let Some(rest) = item.id.as_ref().filter(|_| item.edits.is_empty()) {
            self.ask(Ask::Fix(rest.clone()), 0, now);
            return None;
        }
        if self.refuses(&Ask::Fixes) || self.propose(item, EditsKind::Fix) {
            return None;
        }
        self.with(&item.edits, self.caret)
    }

    pub(super) fn proposes(&mut self, found: &Found) -> bool {
        let what = match found.ask {
            Ask::Rename(_) => EditsKind::Rename,
            Ask::Fix(_) => EditsKind::Fix,
            Ask::Format(_) => EditsKind::Format,
            _ => return false,
        };
        let item = found.items.first();
        item.is_some_and(|item| self.propose(item, what))
    }

    fn propose(&mut self, item: &LspItem, what: EditsKind) -> bool {
        if item.files.is_empty() {
            return false;
        }
        self.change = Some(Finder::proposing(what, item.files.clone()));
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
