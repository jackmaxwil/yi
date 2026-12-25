//! An editor's undo steps, moved through a change that was made elsewhere, so that undo takes
//! back only what was typed here.

use crate::draft::{Splice, changed_lines};

/// Changes told apart in one text; past it they are one, as each costs a copy of every step.
const MOST: usize = 64;

/// `here`, found at byte `at` of the text at hand, becomes `there`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Swap {
    pub at: usize,
    pub here: String,
    pub there: String,
}

/// One undo or redo: its swaps in order, none touching the next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step(pub Vec<Swap>);

impl Splice {
    /// Where byte `at` of the text before is in the text after.
    #[must_use]
    pub fn moved(&self, at: usize) -> usize {
        if at < self.at.saturating_add(self.cut) {
            return at.min(self.at);
        }
        at.saturating_sub(self.cut).saturating_add(self.put.len())
    }

    /// The changes from `old` to `new`, the last in the text first, so each is at its place in the
    /// text the ones before it leave.
    #[must_use]
    pub fn all_between(old: &str, new: &str) -> Vec<Self> {
        let runs = changed_lines(old, new);
        let mut lines = old.split('\n');
        let mut all = Vec::new();
        let mut part = |from: (usize, usize), to: (usize, usize)| {
            let was = old.get(from.0..to.0).unwrap_or_default();
            let mut found = Self::between(was, new.get(from.1..to.1).unwrap_or_default());
            found.at = found.at.saturating_add(from.0);
            all.extend(Some(found).filter(|one| one.cut > 0 || !one.put.is_empty()));
        };
        let past = |at: usize, line: &str| at.saturating_add(line.len());
        // Where the last line both have ended, and where the next begins, in either text.
        let (mut from, mut at) = ((0, 0), (0_usize, 0_usize));
        let mut runs = runs.iter().peekable();
        for (n, line) in new.split('\n').enumerate() {
            while runs.next_if(|run| run.end <= n).is_some() {}
            if runs.peek().is_none_or(|run| !run.contains(&n)) {
                for gone in lines.by_ref().take_while(|gone| *gone != line) {
                    at.0 = past(at.0, gone).saturating_add(1);
                }
                part(from, at);
                from = (past(at.0, line), past(at.1, line));
                at.0 = from.0.saturating_add(1);
            }
            at.1 = past(at.1, line).saturating_add(1);
        }
        part(from, (old.len(), new.len()));
        all.reverse();
        match all.len() {
            0..=MOST => all,
            _ => vec![Self::between(old, new)],
        }
    }
}

impl Step {
    #[must_use]
    pub fn one(at: usize, here: &str, there: &str) -> Self {
        let (here, there) = (here.to_owned(), there.to_owned());
        Self(vec![Swap { at, here, there }])
    }

    /// The step that takes this one back.
    #[must_use]
    pub fn back(&self) -> Self {
        let (mut on, mut off) = (0_usize, 0_usize);
        let swaps = self.0.iter().map(|swap| {
            let at = swap.at.saturating_add(on).saturating_sub(off);
            on = on.saturating_add(swap.there.len());
            off = off.saturating_add(swap.here.len());
            let (here, there) = (swap.there.clone(), swap.here.clone());
            Swap { at, here, there }
        });
        Self(swaps.collect())
    }

    /// The step as changes, the last in the text first.
    fn splices(&self) -> impl Iterator<Item = Splice> {
        self.0.iter().rev().map(|swap| Splice {
            at: swap.at,
            cut: swap.here.len(),
            put: swap.there.clone(),
        })
    }

    /// None when the step is not one of `text`.
    #[must_use]
    pub fn apply(&self, text: &str) -> Option<String> {
        let text = text.to_owned();
        self.splices().try_fold(text, |text, one| one.apply(&text))
    }

    /// This step in the text `out` leaves, less what `out` took or put in, and `out` in the text
    /// this step leaves; none when `out` took the place this step puts words back in.
    fn past(&self, out: &Splice) -> Option<(Self, Splice)> {
        let end = out.at.saturating_add(out.cut);
        let mut past = out.clone();
        let mut swaps: Vec<Swap> = Vec::new();
        for Swap { at, here, there } in &self.0 {
            let to = at.saturating_add(here.len());
            if end <= *at {
                swaps.extend(Self::one(out.moved(*at), here, there).0);
                continue;
            }
            let (left, right) = if out.at >= to {
                (here.as_str(), "")
            } else if out.at > *at || there.is_empty() {
                let right = end.min(to).saturating_sub(*at);
                (here.get(..out.at.saturating_sub(*at))?, here.get(right..)?)
            } else {
                return None;
            };
            swaps.extend(Self::one(out.at.min(*at), left, there).0);
            if !right.is_empty() {
                swaps.extend(Self::one(out.at.saturating_add(out.put.len()), right, "").0);
            }
            let kept = left.len().saturating_add(right.len());
            past.cut = past.cut.saturating_sub(here.len().saturating_sub(kept));
            past.at = (past.at.saturating_add(there.len())).saturating_sub(left.len());
        }
        swaps.dedup_by(|next, last| {
            let touch = last.at.saturating_add(last.here.len()) == next.at;
            if touch {
                last.here.push_str(&next.here);
                last.there.push_str(&next.there);
            }
            touch
        });
        swaps.retain(|swap| swap.here != swap.there);
        Some((Self(swaps), past))
    }
}

/// Where the words from byte `from` to byte `to` are after `all`: nothing put in at either end of
/// them is among them.
#[must_use]
pub fn follow(all: &[Splice], from: usize, to: usize) -> (usize, usize) {
    let start = all.iter().fold(from, |at, one| one.moved(at));
    let end = all.iter().fold(to, |at, one| match one.at {
        begins if begins < at => one.moved(at),
        _ => at,
    });
    (start.min(end), end)
}

/// The row of `new` that the words row `row` of `old` starts with are in after `all`: what is put in
/// over the first row scrolled to stays over it, and the text's own first row is always the first.
#[must_use]
pub fn row_after(all: &[Splice], old: &str, new: &str, row: usize) -> usize {
    let Some(above) = row.checked_sub(1) else {
        return 0;
    };
    let mut starts = old.match_indices('\n').map(|(at, _)| at.saturating_add(1));
    let at = starts.nth(above).unwrap_or(old.len());
    let (at, _) = follow(all, at, at.saturating_add(1));
    let head = new.get(..at).unwrap_or(new);
    head.matches('\n').count()
}

/// Moves `steps`, each leading on from the one before and the first from `old`, to lead on from
/// `new`, which came from elsewhere. Says how many are left out: gone, or not to be moved.
pub fn carry(steps: &mut Vec<Step>, old: &str, new: &str) -> usize {
    let made = steps.len();
    let mut outs = Splice::all_between(old, new);
    for step in std::mem::take(steps) {
        let start = (step.clone(), Vec::new());
        let moved = outs.iter().try_fold(start, |(step, mut pasts), out| {
            let (step, past) = step.past(out)?;
            pasts.push(past);
            Some((step, pasts))
        });
        let Some((step, pasts)) = moved else {
            outs.splice(..0, step.back().splices());
            continue;
        };
        outs = pasts;
        steps.extend(Some(step).filter(|step| !step.0.is_empty()));
    }
    made.saturating_sub(steps.len())
}
