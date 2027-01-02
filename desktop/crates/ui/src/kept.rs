//! What was made ready to draw and is found again on the next redraw, held to a size in bytes.

use std::cell::Cell;
use std::collections::VecDeque;

thread_local! {
    static TURN: Cell<u64> = const { Cell::new(0) };
}

/// A new redraw begins: what only the ones before it drew may make room from here on.
pub fn turn() {
    TURN.set(TURN.get().wrapping_add(1));
}

/// Values kept oldest first, `most` bytes of them at most, and whatever this redraw uses. A view
/// cannot keep one itself, so each cache is its thread's.
#[derive(Debug)]
pub struct Kept<T> {
    most: usize,
    /// What the smallest value counts as, so that a few bytes each are not kept by the million.
    least: usize,
    held: usize,
    /// Each value's bytes, and the redraw that last used it.
    of: VecDeque<(usize, u64, T)>,
}

impl<T> Kept<T> {
    pub const fn new(most: usize, least: usize) -> Self {
        Self {
            most,
            least,
            held: 0,
            of: VecDeque::new(),
        }
    }

    /// The value `same` is true of, used by this redraw from here on.
    pub fn find(&mut self, same: impl Fn(&T) -> bool) -> Option<&mut T> {
        let (_, used, value) = self.of.iter_mut().find(|(_, _, value)| same(value))?;
        *used = TURN.get();
        Some(value)
    }

    /// Keeps `value`, which takes `bytes`, in place of the oldest ones it needs the room of.
    /// Incident: two large pictures in one view put each other out at every redraw.
    pub fn push(&mut self, bytes: usize, value: T) {
        let (bytes, now) = (bytes.max(self.least), TURN.get());
        while self.held.saturating_add(bytes) > self.most
            && let Some(at) = self.of.iter().position(|(_, used, _)| *used != now)
            && let Some((freed, ..)) = self.of.remove(at)
        {
            self.held = self.held.saturating_sub(freed);
        }
        self.held = self.held.saturating_add(bytes);
        self.of.push_back((bytes, now, value));
    }
}

#[cfg(test)]
mod tests {
    use super::{Kept, turn};

    /// What is kept of the first two hundred, asked by a redraw of its own.
    fn held(kept: &mut Kept<usize>) -> Vec<usize> {
        turn();
        let all = (0..200).filter(|n| kept.find(|value| value == n).is_some());
        let all = all.collect();
        turn();
        all
    }

    /// Dies with a few large texts held for as long as the app runs because they are few, or with
    /// many small ones made again on every redraw because they are many.
    #[test]
    fn a_cache_is_held_to_its_bytes_and_not_to_a_count() {
        let mut kept = Kept::new(100, 1);
        (0..100).for_each(|n| kept.push(1, n));
        assert_eq!(held(&mut kept).len(), 100, "a hundred of one byte fit");
        kept.push(60, 100);
        assert_eq!(held(&mut kept).len(), 41, "the oldest sixty made room");
        kept.push(60, 101);
        assert_eq!(held(&mut kept), [101], "two of sixty do not fit");
        kept.push(500, 102);
        assert_eq!(held(&mut kept), [102], "the one being drawn is always kept");
        kept.push(0, 103);
        assert_eq!(held(&mut kept), [103]);
    }

    /// Dies with two large pictures in view each decoded again at every redraw, or with both held
    /// for good once neither is in view.
    #[test]
    fn what_one_redraw_uses_is_kept_together_and_makes_room_once_unused() {
        let mut kept = Kept::new(100, 1);
        kept.push(60, 1);
        kept.push(60, 2);
        assert_eq!(held(&mut kept), [1, 2], "one put the other out");
        assert!(kept.find(|value| *value == 1).is_some());
        kept.push(60, 3);
        assert_eq!(held(&mut kept), [1, 3], "the unused one makes room");
        kept.push(60, 4);
        assert_eq!(held(&mut kept), [4]);
    }
}
