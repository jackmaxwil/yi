//! Parse checkpoints for an editor pane: a seek resumes from the nearest one.

use yi_tui::highlight::Lang;

/// The rows between checkpoints: a seek replays at most this many past one.
pub(crate) const STRIDE: usize = 128;

/// Parse states kept at row boundaries, so a seek resumes from the nearest one below its row.
#[derive(Default)]
pub struct Primes {
    points: Vec<(usize, Lang)>,
    /// The state at the row last asked for, so a redraw at that row costs nothing.
    last: Option<(usize, Lang)>,
    #[cfg(test)]
    parsed: std::cell::Cell<usize>,
}

impl Primes {
    pub fn clear(&mut self) {
        self.points.clear();
        self.last = None;
    }

    /// An edit leaves every checkpoint above its row describing text that is gone.
    pub fn edited(&mut self, row: usize) {
        self.points.retain(|(at, _)| *at <= row);
        if self.last.as_ref().is_some_and(|(at, _)| *at > row) {
            self.last = None;
        }
    }

    /// The parse state before `row`, walked forward from the nearest checkpoint at or below it.
    pub fn seek(
        &mut self,
        rows: &[String],
        row: usize,
        fresh: impl FnOnce() -> Option<Lang>,
    ) -> Option<Lang> {
        if self.points.is_empty() {
            self.points.push((0, fresh()?));
        }
        let here = self.points.partition_point(|(at, _)| *at <= row);
        let (mut at, mut lang) = self.points.get(here.checked_sub(1)?)?.clone();
        if let Some((seen, state)) = &self.last
            && *seen <= row
            && *seen >= at
        {
            at = *seen;
            lang = state.clone();
        }
        while at < row {
            let ahead = self.points.partition_point(|(before, _)| *before <= at);
            if let Some((next, state)) = self.points.get(ahead).filter(|(next, _)| *next <= row) {
                at = *next;
                lang = state.clone();
                continue;
            }
            let Some(line) = rows.get(at) else {
                break;
            };
            yi_tui::highlight::tokens(line, &mut lang);
            at = at.saturating_add(1);
            #[cfg(test)]
            self.parsed.set(self.parsed.get().saturating_add(1));
            if at % STRIDE == 0 && self.points.last().is_some_and(|(last, _)| *last < at) {
                self.points.push((at, lang.clone()));
            }
        }
        self.last = Some((row, lang.clone()));
        Some(lang)
    }

    #[cfg(test)]
    pub(crate) fn parsed(&self) -> usize {
        self.parsed.get()
    }
}

#[cfg(test)]
mod primes_tests {
    use super::*;

    fn rows(count: usize) -> Vec<String> {
        (0..count)
            .map(|i| format!("let value_{i} = compute({i}); // a row of code"))
            .collect()
    }

    fn seek(primes: &mut Primes, rows: &[String], row: usize) -> Option<Lang> {
        primes.seek(rows, row, || yi_tui::highlight::lang_for("rs"))
    }

    /// Dies with a scrolled file paying for its whole prefix again: the single state this
    /// replaced replayed 1,978 ms of grammar above a 20,000-row view on every scroll up.
    #[test]
    fn a_seek_back_replays_at_most_one_stride() -> Result<(), Box<dyn std::error::Error>> {
        let all = rows(1000);
        let mut primes = Primes::default();
        seek(&mut primes, &all, 900).ok_or("a state at row 900")?;
        let before = primes.parsed();
        seek(&mut primes, &all, 500).ok_or("a state at row 500")?;
        let replayed = primes.parsed().saturating_sub(before);
        assert!(
            replayed <= STRIDE,
            "a seek back replayed {replayed} rows, over the {STRIDE} stride"
        );
        Ok(())
    }

    /// Dies with a comment or string opened higher up painting as code: the state resumed from a
    /// checkpoint must colour a row exactly as a parse from the first row does.
    #[test]
    fn a_row_coloured_from_a_checkpoint_matches_a_parse_from_the_first_row()
    -> Result<(), Box<dyn std::error::Error>> {
        let all = rows(600);
        let mut primes = Primes::default();
        let mut resumed = seek(&mut primes, &all, 500).ok_or("a state at row 500")?;
        let mut whole = yi_tui::highlight::lang_for("rs").ok_or("a rust lang")?;
        for line in all.iter().take(500) {
            yi_tui::highlight::tokens(line, &mut whole);
        }
        let probe = all.get(500).ok_or("a row at 500")?;
        assert_eq!(
            yi_tui::highlight::tokens(probe, &mut resumed),
            yi_tui::highlight::tokens(probe, &mut whole),
            "the resumed state coloured row 500 differently from a parse from row 0"
        );
        Ok(())
    }

    /// Dies with an edit above the view keeping a checkpoint that describes text no longer there.
    #[test]
    fn an_edit_keeps_the_checkpoints_above_it_and_drops_the_rest()
    -> Result<(), Box<dyn std::error::Error>> {
        let all = rows(1000);
        let mut primes = Primes::default();
        seek(&mut primes, &all, 500).ok_or("a state at row 500")?;
        primes.edited(300);
        let before = primes.parsed();
        seek(&mut primes, &all, 420).ok_or("a state at row 420")?;
        let replayed = primes.parsed().saturating_sub(before);
        let kept = 300 / STRIDE * STRIDE;
        assert_eq!(
            replayed,
            420 - kept,
            "an edit above the view kept a checkpoint it should have dropped"
        );
        Ok(())
    }

    /// Dies with undo leaving checkpoints for the text it reverted.
    #[test]
    fn clearing_replays_from_the_first_row() -> Result<(), Box<dyn std::error::Error>> {
        let all = rows(1000);
        let mut primes = Primes::default();
        seek(&mut primes, &all, 500).ok_or("a state at row 500")?;
        primes.clear();
        let before = primes.parsed();
        seek(&mut primes, &all, 420).ok_or("a state at row 420")?;
        assert_eq!(
            primes.parsed().saturating_sub(before),
            420,
            "a cleared stack resumed from a checkpoint it no longer had"
        );
        Ok(())
    }

    /// Dies with a redraw at an unchanged row re-parsing the stride above it.
    #[test]
    fn a_second_seek_to_the_same_row_replays_nothing() -> Result<(), Box<dyn std::error::Error>> {
        let all = rows(1000);
        let mut primes = Primes::default();
        seek(&mut primes, &all, 500).ok_or("a state at row 500")?;
        let before = primes.parsed();
        seek(&mut primes, &all, 500).ok_or("a state at row 500")?;
        assert_eq!(
            primes.parsed().saturating_sub(before),
            0,
            "a redraw at the row it just drew parsed rows again"
        );
        Ok(())
    }

    /// Dies with a one-row scroll paying for the stride above it.
    #[test]
    fn a_seek_one_row_further_replays_one_row() -> Result<(), Box<dyn std::error::Error>> {
        let all = rows(1000);
        let mut primes = Primes::default();
        seek(&mut primes, &all, 500).ok_or("a state at row 500")?;
        let before = primes.parsed();
        seek(&mut primes, &all, 520).ok_or("a state at row 520")?;
        assert_eq!(
            primes.parsed().saturating_sub(before),
            20,
            "a scroll of twenty rows replayed more than twenty"
        );
        Ok(())
    }
}
