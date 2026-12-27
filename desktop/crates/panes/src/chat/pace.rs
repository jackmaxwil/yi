//! A reply's newest words come in bursts and are shown whole, a word at a time, at the terminal's
//! pace (`crates/tui/src/reveal.rs`): what waits, over the time between bursts.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::time::Duration;

use rune::Tx;
use yd_core::ids::{ThreadId, WindowId};
use yd_core::reduce::said::Block;
use yd_core::reduce::turns::{Freshness, Transcript};
use yd_ui::win::Win;

/// Characters a second the reveal never falls under, and never while it finishes.
const FLOOR: f64 = 40.0;
const DRAIN_FLOOR: f64 = 240.0;
/// Seconds between two bursts, as measured, within these; the first is a guess.
const GAP: (f64, f64) = (0.15, 1.2);
const FIRST_GAP: f64 = 0.4;
const WEIGHT: f64 = 0.3;
/// Incident: a late frame's whole gap, spent at once, showed a screenful. The most one may spend.
const STEP: f64 = 0.05;
/// Characters without a space that are shown together at most.
const RUN: usize = 24;

/// How much of one window's newest reply is on screen.
#[derive(Debug, Default)]
struct Pace {
    /// What `text` was read from, so words that did not grow are not read again.
    read: Option<(ThreadId, Freshness)>,
    text: String,
    /// The place of the message `text` is in.
    message: usize,
    /// The bytes of `text` on screen.
    shown: usize,
    /// The words are a thought's, which folds when anything follows it.
    thought: bool,
    /// The message ended or something follows: what is left is shown at the short horizon.
    ends: bool,
    arrived: Option<f64>,
    gap: Option<f64>,
    /// Characters earned and not yet spent on a word.
    earned: f64,
    at: Option<f64>,
}

thread_local! {
    // ponytail: a closed window's entry stays, a few words; its poll no longer runs.
    static PACES: RefCell<HashMap<WindowId, Pace>> = RefCell::default();
    static STILL: Cell<bool> = const { Cell::new(false) };
}

impl Pace {
    /// Takes in the newest words of the open message, none when it writes none.
    fn hear(&mut self, newest: Option<(String, bool)>, now: f64) {
        let Some((text, thought)) = newest else {
            self.ends = true;
            return;
        };
        if self.thought == thought && !self.text.is_empty() && text.starts_with(&self.text) {
            if text.len() > self.text.len() {
                let since = self.arrived.replace(now).map(|was| now - was);
                let gap = self.gap.unwrap_or(FIRST_GAP);
                let since = since.map_or(gap, |since| since.clamp(GAP.0, GAP.1));
                self.gap = Some(gap + WEIGHT * (since - gap));
                (self.text, self.ends) = (text, false);
            }
        } else if self.behind() && !self.thought {
            self.ends = true;
            // Read again once these are out: the words after them are not paced until then.
            self.read = None;
        } else {
            self.shown = text.len();
            (self.text, self.thought, self.ends) = (text, thought, false);
            self.arrived = Some(now);
        }
    }

    fn behind(&self) -> bool {
        self.shown < self.text.len()
    }

    /// The bytes of the next word and the space after it; none while its end has not arrived.
    fn word(&self) -> Option<(usize, f64)> {
        let rest = self.text.get(self.shown..)?;
        let (mut bytes, mut chars) = (0usize, 0.0);
        for (n, c) in rest.chars().enumerate() {
            bytes = bytes.saturating_add(c.len_utf8());
            chars += 1.0;
            // Chinese, Japanese and Korean put no space between words.
            let alone = matches!(c, '\u{2E80}'..='\u{D7FF}');
            if c.is_whitespace() || alone || n >= RUN {
                return Some((bytes, chars));
            }
        }
        (self.ends && bytes > 0).then_some((bytes, chars))
    }

    /// Shows the words the time since the last look earned; true when any was.
    fn step(&mut self, now: f64) -> bool {
        let since = self.at.replace(now).map_or(0.0, |was| now - was);
        let Some(rest) = self.text.get(self.shown..).filter(|rest| !rest.is_empty()) else {
            self.earned = 0.0;
            return false;
        };
        let waits = rest.chars().count() as f64;
        let rate = match self.ends {
            true => DRAIN_FLOOR,
            false => (waits / self.gap.unwrap_or(FIRST_GAP)).max(FLOOR),
        };
        self.earned += since.clamp(0.0, STEP) * rate;
        let was = self.shown;
        while let Some((bytes, chars)) = self.word() {
            if self.earned < chars {
                return self.shown > was;
            }
            self.earned -= chars;
            self.shown = self.shown.saturating_add(bytes);
        }
        // A wait banks no time, or the words after it would all land in one frame.
        self.earned = 0.0;
        self.shown > was
    }
}

/// What the newest message is writing: its answer, else its last block, with whether it thinks.
fn newest(transcript: &Transcript) -> Option<(String, bool)> {
    let last = transcript.messages.last().filter(|m| m.done.is_none())?;
    let said = last.said().filter(|said| !said.user)?;
    if let Some(answer) = said.answer {
        return Some((answer.words, false));
    }
    match said.blocks.into_iter().next_back()? {
        Block::Text(words) => Some((words, false)),
        Block::Thinking(words) => Some((words, true)),
        Block::Call(_) => None,
    }
}

/// Steps the window's reply one frame and asks for the next while words wait; true when more of
/// them show. Under reduced motion the words are shown as they come.
pub fn tick(win: &mut Win, tx: &mut Tx) -> bool {
    let Ok(hub) = win.hub.try_borrow() else {
        return false;
    };
    let thread = yd_ui::shown::thread(&hub, win.window);
    PACES.with(|paces| {
        let Ok(mut paces) = paces.try_borrow_mut() else {
            return false;
        };
        let pace = paces.entry(win.window).or_default();
        let Some(thread) = thread.filter(|_| !STILL.get()) else {
            let was = std::mem::take(pace);
            return was.behind();
        };
        let now = tx.t();
        let fresh = &thread.transcript.fresh;
        let same = pace.read.as_ref();
        if !same.is_some_and(|(id, read)| *id == thread.id && read == fresh) {
            if pace.read.as_ref().is_some_and(|(id, _)| *id != thread.id) {
                *pace = Pace::default();
            }
            pace.read = Some((thread.id.clone(), *fresh));
            pace.hear(newest(&thread.transcript), now);
            if !pace.ends {
                pace.message = thread.transcript.messages.len().saturating_sub(1);
            }
        }
        let moved = pace.step(now);
        if pace.word().is_some() {
            tx.wake_after(Duration::ZERO);
        }
        moved
    })
}

/// Whether the system asks for reduced motion, which only a view is told.
pub(crate) fn still(still: bool) {
    STILL.set(still);
}

/// Whether a message of `range` has words that wait.
pub(crate) fn waits(range: &Range<usize>) -> bool {
    PACES.with(|paces| {
        let paces = paces.try_borrow();
        let mut paces = paces.iter().flat_map(|paces| paces.values());
        paces.any(|pace| pace.behind() && range.contains(&pace.message))
    })
}

/// The part of message `at`'s `words` to draw, and whether more of it waits.
/// Incident: older answers that begin as the newest does were cut to what it had shown.
pub(crate) fn shown(at: usize, words: &str) -> (&str, bool) {
    let of = |pace: &Pace| {
        // The entry stored for a reply may stand after the call that wrote it.
        let same = pace.behind() && at >= pace.message && words.starts_with(&pace.text);
        same.then_some(pace.shown)
    };
    let least = PACES.with(|paces| {
        let paces = paces.try_borrow().ok()?;
        paces.values().filter_map(of).min()
    });
    match least.and_then(|shown| words.get(..shown)) {
        Some(part) => (part, true),
        None => (words, false),
    }
}

/// How much is shown, for a view kept between frames.
pub(crate) fn hash(hasher: &mut impl Hasher) {
    PACES.with(|paces| {
        let waits = paces.try_borrow();
        let waits = waits.iter().flat_map(|paces| paces.values());
        for pace in waits.filter(|pace| pace.behind()) {
            pace.shown.hash(hasher);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A provider's stream: sixty characters every 400 ms, drawn 60 times a second.
    #[test]
    fn a_burst_is_shown_word_by_word_until_the_next_one() {
        let words = "Rust keeps a value and its owner together until it is moved. ";
        let mut pace = Pace::default();
        let (mut text, mut steps) = (words.to_owned(), Vec::new());
        pace.hear(Some((text.clone(), false)), 0.0);
        assert!(
            !pace.behind(),
            "what was there when it was first seen is shown"
        );
        for frame in 0..240_u32 {
            let now = f64::from(frame) / 60.0;
            if frame % 24 == 0 {
                text.push_str(words);
                pace.hear(Some((text.clone(), false)), now);
            }
            let was = pace.shown;
            pace.step(now);
            steps.push(pace.shown - was);
            let part = text.get(..pace.shown).unwrap_or_default();
            assert!(part.ends_with(' '), "a word is shown whole: {part:?}");
        }
        // The first two bursts teach it the pace.
        let steady = steps.get(48..).unwrap_or_default();
        let most = steady.iter().max().copied().unwrap_or(usize::MAX);
        assert!(most <= 16, "no frame shows a burst at once: {most} bytes");
        let moved = steady.iter().filter(|n| **n > 0).count();
        assert!(moved * 6 > steady.len(), "it moves between bursts: {moved}");
        assert!(text.len() - pace.shown < words.len() * 2, "it keeps up");
        pace.hear(None, 4.0);
        let frames = (1..60).find(|n| {
            pace.step(4.0 + f64::from(*n) / 60.0);
            !pace.behind()
        });
        assert!(
            frames.is_some_and(|n| n < 40),
            "an end comes out: {frames:?}"
        );
    }

    #[test]
    fn a_word_still_arriving_waits_and_words_without_spaces_do_not() {
        let mut pace = Pace::default();
        pace.hear(Some(("So ".to_owned(), false)), 0.0);
        pace.hear(Some(("So the unfin".to_owned(), false)), 0.1);
        for n in 0..60 {
            pace.step(0.1 + f64::from(n) / 60.0);
        }
        assert_eq!(pace.text.get(..pace.shown), Some("So the "));
        pace.hear(Some(("So the unfinished 日本語".to_owned(), false)), 1.2);
        for n in 0..90 {
            pace.step(1.2 + f64::from(n) / 60.0);
        }
        assert_eq!(pace.shown, pace.text.len(), "each stands alone");
    }

    #[test]
    fn a_finished_reply_drains_at_the_short_horizon_not_in_bursts() {
        let words = "Rust keeps a value and its owner together. ".repeat(20);
        let mut pace = Pace::default();
        pace.hear(Some(("Rust ".to_owned(), false)), 0.0);
        pace.hear(Some((words, false)), 0.1);
        pace.hear(None, 0.2);
        let most = (1..=600)
            .map(|n| {
                let was = pace.shown;
                pace.step(0.2 + f64::from(n) / 60.0);
                pace.shown - was
            })
            .max()
            .unwrap_or_default();
        assert!(
            most <= 16,
            "a finished reply drains word by word: {most} bytes"
        );
    }
}
