//! The completions open at the caret, and where their words are once the text moved on.

use std::ops::Range;
use std::sync::Arc;

use super::text::{Lines, put, rank, shifted, word_start};
use super::{Ask, Help, MOVED};
use crate::acp_method::LspItem;
use crate::draft::Splice;

/// Completions at the caret. Invariant: nothing is chosen until the person chooses, so a key that
/// ends a line or indents it keeps doing that.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    /// The byte the word being typed starts at.
    pub from: usize,
    pub chosen: Option<usize>,
    pub(super) items: Vec<LspItem>,
    /// Which of `items` fit what is typed, the best first.
    pub(super) rows: Vec<usize>,
    pub(super) word: String,
    /// How many the server knows, when it sent fewer.
    pub(super) total: Option<u64>,
    /// The text the answer was about, and the byte in it that was asked about.
    pub(super) over: Arc<str>,
    pub(super) at: usize,
    /// What was done to that text since.
    pub(super) since: Vec<Splice>,
}

impl Offer {
    /// Where bytes of the text the answer was about are now; none once a change went through them.
    pub(super) fn now(&self, at: Range<usize>) -> Option<Range<usize>> {
        self.since
            .iter()
            .try_fold(at, |at, splice| shifted(&at, splice))
    }

    /// The bytes `main` replaces now, letters typed since too. Incident: an end counted from the
    /// end of the text ate what another app, or a second caret, had written after the word.
    pub(super) fn replaced(
        &self,
        main: Range<usize>,
        text: &str,
        caret: usize,
    ) -> Option<Range<usize>> {
        let word = word_start(self.over.get(..self.at)?);
        let start = self.now(main.start..main.start)?.start;
        let end = match main.end > self.at {
            true => {
                self.now(self.at..main.end)
                    .filter(|rest| rest.start == caret)?
                    .end
            }
            false => caret,
        };
        let same =
            main.start >= word || self.over.get(main.start..word) == text.get(start..self.from);
        (same && start <= caret).then_some(start..end)
    }

    pub fn rows(&self) -> impl Iterator<Item = &LspItem> {
        self.rows.iter().filter_map(|at| self.items.get(*at))
    }

    /// How many [`Offer::rows`] there are.
    pub fn count(&self) -> usize {
        self.rows.len()
    }

    /// What the server, the host or an app that draws `most` rows leaves out, in words.
    pub fn cut(&self, most: usize) -> Option<String> {
        let fit = self.count();
        let (kept, limit) = match fit > most {
            true => (most, most),
            false => (fit, self.items.len()),
        };
        let all = match self.total {
            Some(all) => all,
            None => u64::try_from(fit).ok().filter(|_| fit > most)?,
        };
        Some(format!(
            "[…] {kept} of {all} completions shown (limit {limit}); type more for the others"
        ))
    }

    pub(super) fn picked(&self) -> Option<&LspItem> {
        self.items.get(*self.rows.get(self.chosen?)?)
    }

    pub(super) fn fit(&mut self, word: &str) {
        word.clone_into(&mut self.word);
        let ranks = self.items.iter().enumerate().filter_map(|(at, item)| {
            let by = item.filter.as_deref().unwrap_or(&item.text);
            Some((rank(by, word)?, at))
        });
        let mut ranks: Vec<_> = ranks.collect();
        ranks.sort_unstable();
        self.rows = ranks.into_iter().map(|(_, at)| at).collect();
        self.chosen = None;
        // A list of one that is what stands there already offers nothing.
        if let [only] = self.rows.as_slice()
            && self.items.get(*only).is_some_and(|item| item.text == word)
        {
            self.rows.clear();
        }
    }
}

impl Help {
    /// Chooses the next completion or, with `back`, the one before; past either end, none.
    pub fn choose(&mut self, back: bool, now: u64) {
        let Some(offer) = &mut self.offer else {
            return;
        };
        let last = offer.rows.len().checked_sub(1);
        offer.chosen = match (offer.chosen, back) {
            (None, false) => last.map(|_| 0),
            (None, true) => last,
            (Some(at), false) => at.checked_add(1).filter(|at| Some(*at) <= last),
            (Some(at), true) => at.checked_sub(1),
        };
        self.ask_rest(now);
    }

    /// Chooses the completion on row `row`.
    pub fn choose_row(&mut self, row: usize, now: u64) {
        if let Some(offer) = &mut self.offer {
            offer.chosen = Some(row).filter(|row| *row < offer.rows.len());
        }
        self.ask_rest(now);
    }

    fn ask_rest(&mut self, now: u64) {
        let picked = self.offer.as_ref().and_then(Offer::picked);
        let Some(id) = picked.and_then(|item| item.id.clone()) else {
            return;
        };
        let taken = std::mem::take(&mut self.taken);
        self.drop_asks(
            |ask| matches!(ask, Ask::Rest(id) if taken.iter().all(|(taken, _)| taken != id)),
        );
        self.taken = taken;
        let from = self.offer.as_ref().map_or(0, |offer| offer.from);
        self.want(Ask::Rest(id), from, now);
    }

    /// Takes the chosen completion: the text with it in place, and the caret after it.
    pub fn accept(&mut self, now: u64) -> Option<(String, usize)> {
        let offer = self.offer.take()?;
        let item = offer.picked()?.clone();
        let (main, more) = item.edits.split_first()?;
        let lines = Lines::of(&offer.over);
        let Some(at) = offer.replaced(lines.bytes(main.at), &self.text, self.caret) else {
            self.refusal = Some(MOVED.to_owned());
            return None;
        };
        let caret = at.start.saturating_add(main.put.len());
        let mut edits = vec![(at, main.put.clone())];
        edits.extend(
            more.iter()
                .filter_map(|edit| Some((offer.now(lines.bytes(edit.at))?, edit.put.clone()))),
        );
        let put = put(&self.text, &edits, caret, true)?;
        self.let_go();
        let made = self.made(put, now);
        let mut asks =
            (self.out.iter().map(|out| &out.ask)).chain(self.wants.iter().map(|(_, ask, _)| ask));
        let rest = item
            .id
            .filter(|id| asks.any(|ask| matches!(ask, Ask::Rest(rest) if rest == id)));
        let from = made.1.saturating_sub(main.put.len());
        self.taken.extend(rest.map(|id| (id, from..made.1)));
        Some(made)
    }
}
