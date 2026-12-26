//! An editor's undo steps, moved through a change that was made elsewhere, so that undo takes
//! back only what was typed here.

use crate::draft::{Splice, changed_lines};

/// Changes told apart in one text; past it they are one, as each is held against every step.
const MOST: usize = 512;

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
        let all = Self::each_between(old, new);
        match all.len() {
            0..=MOST => all,
            _ => vec![Self::between(old, new)],
        }
    }

    fn each_between(old: &str, new: &str) -> Vec<Self> {
        let runs = changed_lines(old, new);
        let past = |at: usize, line: &str| at.saturating_add(line.len());
        let mut lines = old.split('\n');
        let mut all = Vec::new();
        let mut part = |from: (usize, usize), to: (usize, usize)| {
            let was = old.get(from.0..to.0).unwrap_or_default();
            let is = new.get(from.1..to.1).unwrap_or_default();
            // As many lines as before are the same lines, each with its own change.
            let lined = was.matches('\n').count() == is.matches('\n').count();
            let pairs: Vec<_> = match lined {
                true => was.split('\n').zip(is.split('\n')).collect(),
                false => vec![(was, is)],
            };
            let mut start = from.0;
            for (was, is) in pairs {
                let mut found = Self::between(was, is);
                found.at = found.at.saturating_add(start);
                start = past(start, was).saturating_add(1);
                all.extend(Some(found).filter(|one| one.cut > 0 || !one.put.is_empty()));
            }
        };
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
        all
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

    /// None when the step is not one of `text`.
    #[must_use]
    pub fn apply(&self, text: &str) -> Option<String> {
        let (mut out, mut from) = (String::with_capacity(text.len()), 0);
        for Swap { at, here, there } in &self.0 {
            out.push_str(text.get(from..*at)?);
            text.get(*at..)?.strip_prefix(here.as_str())?;
            out.push_str(there);
            from = at.saturating_add(here.len());
        }
        out.push_str(text.get(from..)?);
        Some(out)
    }

    /// The same step, holding only the words it changes: one press may change many lines, and the
    /// ones between them are not the person's.
    fn parted(self) -> Self {
        let parts = self.0.into_iter().flat_map(|Swap { at, here, there }| {
            let all = Splice::each_between(&here, &there).into_iter().rev();
            let all = all.map(move |one| Swap {
                at: at.saturating_add(one.at),
                here: here
                    .get(one.at..)
                    .and_then(|rest| rest.get(..one.cut))
                    .unwrap_or_default()
                    .to_owned(),
                there: one.put,
            });
            all.collect::<Vec<_>>()
        });
        Self(parts.collect())
    }

    /// The words it takes out and puts in, in bytes.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.0.iter().fold(0, |len, swap| {
            len.saturating_add(swap.here.len())
                .saturating_add(swap.there.len())
        })
    }

    /// Stands the words this step only puts in, and what one of `outs` does, at one place where
    /// `text` reads the same with them there: a line deleted beside one like it is either of the two.
    fn meet(&mut self, outs: &mut [Splice], text: &str) {
        let starts = |at: usize| {
            let head = text.get(..at);
            head.is_some_and(|head| head.is_empty() || head.ends_with('\n'))
        };
        for swap in self.0.iter_mut().filter(|swap| swap.here.is_empty()) {
            let mine = room(text, swap.at, &swap.there);
            for out in outs.iter_mut().filter(|out| !out.put.is_empty()) {
                let theirs = match out.cut {
                    0 => room(text, out.at, &out.put),
                    cut => (out.at, out.at.saturating_add(cut)),
                };
                // At the start of a line where one is, as whole lines are told by their words.
                let mut both = mine.0.max(theirs.0)..=mine.1.min(theirs.1);
                let line = both.clone().find(|at| starts(*at));
                let Some(at) = line.or_else(|| both.find(|at| text.is_char_boundary(*at))) else {
                    continue;
                };
                let (mut took, mut came) = (swap.clone(), out.clone());
                slide(&mut took.at, &mut took.there, at);
                if out.cut == 0 {
                    slide(&mut came.at, &mut came.put, at);
                }
                if is_back(&took.there, &came.put) {
                    (*swap, *out) = (took, came);
                    break;
                }
            }
        }
    }

    /// This step in the text `out` leaves, less the words `out` changed, and `out` in the text
    /// this step leaves.
    fn past(self, out: Splice) -> (Self, Splice) {
        let end = out.at.saturating_add(out.cut);
        let mut past = out.clone();
        let mut swaps: Vec<Swap> = Vec::with_capacity(self.0.len());
        for mut swap in self.0 {
            let Swap { at, here, there } = &swap;
            let to = at.saturating_add(here.len());
            // Invariant: a step is given up only for its own words; any others that came in at its
            // place leave it be, as words lost are worse than words that stand twice.
            let touch = out.at <= *at && end >= *at;
            let again = here.is_empty() && touch && is_back(there, &out.put);
            if end <= *at && !again {
                swap.at = out.moved(*at);
                swaps.push(swap);
                continue;
            }
            if out.at >= to && !again {
                past.at = past
                    .at
                    .saturating_add(there.len())
                    .saturating_sub(here.len());
                swaps.push(swap);
                continue;
            }
            let left = here.get(..out.at.saturating_sub(*at)).unwrap_or_default();
            let right = here
                .get(end.min(to).saturating_sub(*at)..)
                .unwrap_or_default();
            let gone = here
                .len()
                .saturating_sub(left.len())
                .saturating_sub(right.len());
            past.cut = past.cut.saturating_sub(gone);
            past.at = past.at.saturating_sub(left.len());
            if there.is_empty() {
                let right_at = out.at.saturating_add(out.put.len());
                for (at, here) in [(*at, left), (right_at, right)] {
                    let here = Some(here).filter(|here| !here.is_empty());
                    swaps.extend(here.into_iter().flat_map(|here| Self::one(at, here, "").0));
                }
            } else {
                // Which of its words the new ones stand for is not known: this one stays as it is.
                past.cut = past.cut.saturating_add(there.len());
                past.put = [left, &past.put, right].concat();
            }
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
        (Self(swaps), past)
    }
}

/// Whether `put` brings back `took`, or some of it: all of it but a blank line, a line with a word
/// in it, or, of words within one line, more than a letter.
fn is_back(took: &str, put: &str) -> bool {
    let letters = |words: &str| words.chars().filter(|c| c.is_alphanumeric()).count();
    let mut lines = took.lines().filter(|line| letters(line) > 0);
    let within = !took.contains('\n');
    let all = (within || !took.trim().is_empty()) && put.contains(took);
    let part = within && letters(put) > 1 && took.contains(put);
    all || part || lines.any(|line| put.lines().any(|one| one == line))
}

/// The first and the last place where `words`, put in to `text` at `at`, could as well be put in,
/// turned round, to the same text.
fn room(text: &str, at: usize, words: &str) -> (usize, usize) {
    let (before, after) = text.as_bytes().split_at_checked(at).unwrap_or_default();
    let same = |(a, b): &(&u8, &u8)| a == b;
    let back = words
        .as_bytes()
        .iter()
        .rev()
        .cycle()
        .zip(before.iter().rev());
    let on = words.as_bytes().iter().cycle().zip(after);
    let back = back.take_while(same).count();
    let on = on.take_while(same).count();
    (at.saturating_sub(back), at.saturating_add(on))
}

/// Puts `words` in at `to` in place of `at`, turned round as [`room`] has them.
fn slide(at: &mut usize, words: &mut String, to: usize) {
    let mut put = words.clone().into_bytes();
    let len = put.len().max(1);
    put.rotate_right(at.saturating_sub(to) % len);
    put.rotate_left(to.saturating_sub(*at) % len);
    if let Ok(put) = String::from_utf8(put) {
        (*at, *words) = (to, put);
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
/// `new`, which came from elsewhere. Says how many no longer take back all they did.
pub fn carry(steps: &mut Vec<Step>, old: &str, new: &str) -> usize {
    let mut outs = Splice::all_between(old, new);
    let mut less = 0_usize;
    let mut text = old.to_owned();
    for step in std::mem::take(steps) {
        let mut step = step.parted();
        step.meet(&mut outs, &text);
        for Swap { at, here, there } in step.0.iter().rev() {
            let to = at.saturating_add(here.len());
            if text.get(*at..to).is_some() {
                text.replace_range(*at..to, there);
            }
        }
        let bytes = step.bytes();
        for out in &mut outs {
            (step, *out) = step.past(out.clone());
        }
        less = less.saturating_add(usize::from(step.bytes() < bytes));
        steps.extend(Some(step).filter(|step| !step.0.is_empty()));
    }
    less
}
