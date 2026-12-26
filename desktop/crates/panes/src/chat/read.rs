//! An ask or a question is answered by a key only once it was read. The rule: the first line of
//! what is asked has been on screen since it came, and its answers are on screen now.

use std::collections::BTreeMap;

use rune::{El, IntersectionEntry, IntersectionSpec, Tx, el};
use yd_core::ids::PaneId;
use yd_ui::win::Win;

use crate::chat::pane::chat_mut;

/// The scroller over the box: [`crate::chat::composer::lists::above`].
pub(crate) const ABOVE: &str = "above-the-box";
/// The least of its answers that counts as seeing them, when the scroller is that short: a line.
const LEAST: f32 = 16.0;

/// What has been on screen of each ask or question a pane shows, by its key.
pub type All = BTreeMap<String, Seen>;

#[derive(Debug, Clone, Copy, Default)]
pub struct Seen {
    /// Its first line was on screen at some time, and is now.
    first: bool,
    top: bool,
    answers: bool,
    /// It came after the card that is open.
    late: bool,
}

/// Whether all of an element is on screen, or as much of it as the scroller has room for.
fn whole(entry: &IntersectionEntry) -> bool {
    let (tall, room, seen) = (
        entry.target_rect[3],
        entry.root_rect[3],
        entry.intersection_rect[3],
    );
    // Told of every fiftieth of it, so the last fiftieth may go untold.
    let most = tall.min(room) - tall / 50.0 - 1.0;
    entry.is_intersecting && seen >= most.max(tall.min(LEAST))
}

fn watched(part: El, pane: PaneId, of: &str, mark: fn(&mut Seen, bool)) -> El {
    let of = of.to_owned();
    let steps: Vec<f32> = (0..=50_u8).map(|n| f32::from(n) / 50.0).collect();
    let spec = IntersectionSpec::new().root(ABOVE).thresholds(&steps);
    part.on_intersection(
        spec,
        move |win: &mut Win, entry: IntersectionEntry, tx: &mut Tx| {
            chat_mut(win, pane, |chat| {
                if let Some(seen) = chat.seen.get_mut(&of) {
                    mark(seen, whole(&entry));
                }
            });
            tx.live_only();
        },
    )
}

/// Laid over the first line, `high` points of it, of what `of` asks.
pub(crate) fn first(pane: PaneId, of: &str, high: f32) -> El {
    let line = el().key(format!("{of}.first")).absolute(0.0, 0.0);
    let line = line.w_full().h(high);
    watched(line, pane, of, |seen, on| {
        seen.first |= on;
        seen.top = on;
    })
}

/// `answers` as the ones to `of`, which come into view once with what is asked: from its first
/// line, where the scroller is too short for all of it.
pub(crate) fn answers(answers: El, pane: PaneId, of: &str) -> El {
    let (first, came, gone) = (format!("{of}.first"), of.to_owned(), of.to_owned());
    let answers = answers
        .key(format!("{of}.answers"))
        .on_mount(move |win: &mut Win, tx: &mut Tx| {
            let new = Seen {
                late: true,
                ..Seen::default()
            };
            chat_mut(win, pane, |chat| _ = chat.seen.insert(came.clone(), new));
            tx.scroll_key_to(first.clone(), 0.0);
        })
        .on_unmount(move |win: &mut Win, _: &mut Tx| {
            chat_mut(win, pane, |chat| _ = chat.seen.remove(&gone));
        });
    watched(answers, pane, of, |seen, on| seen.answers = on)
}

/// Whether the card over the box, now at `stage`, leaves the view to what came after it opened.
/// That stays in view, if it was, as the card grows.
pub(crate) fn gives_way(win: &mut Win, tx: &mut Tx, pane: PaneId, stage: u8) -> bool {
    let mut late = Vec::new();
    chat_mut(win, pane, |chat| {
        for (of, seen) in &mut chat.seen {
            seen.late &= stage > 0;
            late.extend(seen.late.then(|| (of.clone(), seen.top || seen.answers)));
        }
    });
    for (of, _) in late.iter().filter(|(_, shown)| *shown) {
        tx.scroll_key_to(format!("{of}.first"), 0.0);
    }
    !late.is_empty()
}

/// Whether a key may answer the ask or question whose key ends in `id`: none when it is not
/// drawn. One drawn and not read yet is brought into view instead.
pub(crate) fn may_answer(win: &mut Win, tx: &mut Tx, pane: PaneId, id: &str) -> Option<bool> {
    let mut drawn = None;
    chat_mut(win, pane, |chat| {
        let all = chat.seen.iter();
        let mut own = all.filter(|(of, _)| of.ends_with(&format!(".{id}")));
        drawn = own.next().map(|(of, seen)| (of.clone(), *seen));
    });
    let (of, seen) = drawn?;
    let read = seen.first && seen.answers;
    if !read {
        // Where both do not fit, one key shows the first line and the next one the answers.
        let next = if seen.first { "answers" } else { "first" };
        tx.scroll_key_to(format!("{of}.{next}"), 0.0);
    }
    Some(read)
}
