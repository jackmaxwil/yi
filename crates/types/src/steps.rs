//! An editor's undo steps, moved through a change that was made elsewhere, so that undo takes
//! back only what was typed here.

use crate::draft::{Splice, changed_lines};

/// Changes told apart in one text; past it they are one, as each is held against every step.
const MOST: usize = 512;

/// Bytes one change may bring and still be looked through for words deleted here; past it they are
/// put back whether they came or not.
const SEEN: usize = 65_536;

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
        let parts = self.0.into_iter().flat_map(|swap| {
            if swap.here.is_empty() || swap.there.is_empty() {
                return vec![swap];
            }
            let Swap { at, here, there } = swap;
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
            all.collect()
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

    /// Takes `next` into this step where both only put words back and in one place, as a word
    /// deleted letter by letter is one word.
    fn joins(&mut self, next: &Self) -> bool {
        let ([one], [next]) = (self.0.as_mut_slice(), next.0.as_slice()) else {
            return false;
        };
        let within = next.at.checked_sub(one.at);
        let within = within.filter(|at| one.there.is_char_boundary(*at));
        let both = one.here.is_empty() && next.here.is_empty();
        let Some(at) = within.filter(|_| both) else {
            return false;
        };
        one.there.insert_str(at, &next.there);
        true
    }

    /// Finds the deletions whose words are all back and names them in the one of `outs` that has
    /// them, each at one place with it: a line deleted beside one like it is either of the two.
    fn give_up(&mut self, outs: &mut [Out], text: &str) {
        let starts = |at: usize| {
            let head = text.get(..at);
            head.is_some_and(|head| head.is_empty() || head.ends_with('\n'))
        };
        let alone = self.0.len() == 1;
        for swap in self.0.iter_mut().filter(|swap| swap.here.is_empty()) {
            let sizes = swap.there.len()..=SEEN;
            let mut mine = None;
            for n in 0..outs.len() {
                // Invariant: a change turned round to another place does not pass or touch the next.
                let above = n.checked_sub(1).and_then(|n| outs.get(n));
                let above = above.map_or(text.len(), |out| out.one.at.saturating_sub(1));
                let below = outs.get(n.saturating_add(1)).map(|out| &out.one);
                let below = below.map_or(0, |one| one.at.saturating_add(one.cut).saturating_add(1));
                let sized = |out: &&mut Out| sizes.contains(&out.came.len());
                let Some(out) = outs.get_mut(n).filter(sized) else {
                    continue;
                };
                let one = &out.one;
                let mine = *mine.get_or_insert_with(|| match alone {
                    true => room(text, swap.at, &swap.there),
                    false => (swap.at, swap.at),
                });
                let theirs = match one.cut {
                    0 if out.up.is_empty() => {
                        let (from, to) = room(text, one.at, &one.put);
                        (from.max(below), to.min(above))
                    }
                    cut => (one.at, one.at.saturating_add(cut)),
                };
                // At the start of a line where one is, so that whole lines are whole.
                let mut both = mine.0.max(theirs.0)..=mine.1.min(theirs.1);
                let line = both.clone().find(|at| starts(*at));
                let Some(at) = line.or_else(|| both.find(|at| text.is_char_boundary(*at))) else {
                    continue;
                };
                let (mut took, mut put) = (swap.clone(), out.clone());
                slide(&mut took.at, &mut took.there, at);
                if one.cut == 0 && out.up.is_empty() {
                    slide(&mut put.one.at, &mut put.one.put, at);
                    put.came.clone_from(&put.one.put);
                }
                if let Some(at) = put.find(&took, text) {
                    let end = at.saturating_add(took.there.len());
                    put.came.replace_range(at..end, "\0");
                    put.up.push(took.clone());
                    (*swap, *out) = (took, put);
                    break;
                }
            }
        }
    }

    /// Parts each of `outs` that took words on both sides of a deletion which is not given up, so
    /// that what it puts back stands between the parts.
    fn part(&self, outs: &mut Vec<Out>) {
        for swap in self.0.iter().filter(|swap| swap.here.is_empty()) {
            let over = |out: &Out| {
                let end = out.one.at.saturating_add(out.one.cut);
                out.one.at < swap.at && swap.at < end && !out.up.contains(swap)
            };
            let Some(n) = outs.iter().position(over) else {
                continue;
            };
            if let Some(out) = outs.get_mut(n) {
                let left = swap.at.saturating_sub(out.one.at);
                let after = Splice {
                    at: swap.at,
                    cut: out.one.cut.saturating_sub(left),
                    put: String::new(),
                };
                out.one.cut = left;
                outs.insert(n, Out::new(after, ""));
            }
        }
    }

    /// This step in the text `out` leaves, less the words `out` changed and the deletions given up
    /// for it, and `out` in the text this step leaves.
    fn past(self, out: Splice, up: &[Swap]) -> (Self, Splice) {
        let end = out.at.saturating_add(out.cut);
        let mut past = out.clone();
        let mut swaps: Vec<Swap> = Vec::with_capacity(self.0.len());
        for mut swap in self.0 {
            let Swap { at, here, there } = &swap;
            let to = at.saturating_add(here.len());
            let again = up.contains(&swap);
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

/// A change made elsewhere, as the steps are moved through it.
#[derive(Debug, Clone)]
struct Out {
    one: Splice,
    /// What it took the place of, whose words it did not bring.
    had: String,
    /// What it brought that no deletion has been given up for yet.
    came: String,
    /// The deletions of the step at hand that are given up for it.
    up: Vec<Swap>,
}

impl Out {
    fn new(one: Splice, text: &str) -> Self {
        let had = text.get(one.at..).and_then(|rest| rest.get(..one.cut));
        Self {
            had: had.unwrap_or_default().to_owned(),
            came: one.put.clone(),
            up: Vec::new(),
            one,
        }
    }

    /// Where in what it brought to `text` all that `took` puts back is.
    fn find(&self, took: &Swap, text: &str) -> Option<usize> {
        // Words that stood in what it took the place of are not told from ones it brought.
        let words = took.there.trim();
        if !words.is_empty() && self.had.contains(words) {
            return None;
        }
        let end = self.one.at.saturating_add(self.one.cut);
        let (before, after) = (text.get(..self.one.at)?, text.get(end..)?);
        let word = |one: Option<char>| {
            one.is_some_and(|c| c == '_' || !c.is_ascii() || c.is_ascii_alphanumeric())
        };
        // Invariant: words lost are worse than words that stand twice, so `is` in `this` is not
        // `is`. At the deletion's own place, though, its neighbour is the one it had.
        let whole = |at: &usize| {
            let (head, rest) = self.came.split_at_checked(*at).unwrap_or_default();
            let tail = rest.strip_prefix(took.there.as_str()).unwrap_or_default();
            let first = head.chars().next_back().or(before.chars().next_back());
            let next = tail.chars().next().or(after.chars().next());
            let starts = head.is_empty() && self.one.at == took.at;
            let ends = tail.is_empty() && end == took.at;
            (starts || !word(first) || !word(took.there.chars().next()))
                && (ends || !word(next) || !word(took.there.chars().next_back()))
        };
        let all = self.came.match_indices(took.there.as_str());
        all.map(|(at, _)| at).find(whole)
    }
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
    // Two that touch, with an empty line between them, are one change of the words there.
    outs.dedup_by(|one, last| {
        let touch = one.at.saturating_add(one.cut) == last.at;
        if touch {
            (last.at, last.cut) = (one.at, one.cut.saturating_add(last.cut));
            last.put.insert_str(0, &one.put);
        }
        touch
    });
    let outs = outs.into_iter().map(|one| Out::new(one, old));
    let mut outs: Vec<_> = outs.collect();
    let mut less = 0_usize;
    let mut text = old.to_owned();
    let all = std::mem::take(steps).into_iter().map(Step::parted);
    let mut all = all.peekable();
    while let Some(first) = all.next() {
        let (mut whole, mut run) = (first.clone(), vec![first]);
        while let Some(next) = all.next_if(|next| whole.joins(next)) {
            run.push(next);
        }
        whole.give_up(&mut outs, &text);
        let mut each = 1;
        if outs.iter().any(|out| !out.up.is_empty()) {
            each = run.len();
            run = vec![whole];
        }
        for mut step in run {
            for Swap { at, here, there } in step.0.iter().rev() {
                let to = at.saturating_add(here.len());
                if text.get(*at..to).is_some() {
                    text.replace_range(*at..to, there);
                }
            }
            step.part(&mut outs);
            let bytes = step.bytes();
            for out in &mut outs {
                (step, out.one) = step.past(out.one.clone(), &std::mem::take(&mut out.up));
            }
            if step.bytes() < bytes {
                less = less.saturating_add(each);
            }
            steps.extend(Some(step).filter(|step| !step.0.is_empty()));
        }
    }
    less
}
