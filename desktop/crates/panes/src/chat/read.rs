//! An ask or a question comes into view once, as it arrives, and a key answers the one that
//! stands there: not one that is not drawn yet, and one alone however long it is held.

use std::collections::BTreeMap;

use rune::{El, IntersectionEntry, IntersectionSpec, Tx, el};
use yd_core::ids::PaneId;
use yd_ui::win::Win;

use crate::chat::pane::chat_mut;

/// The scroller over the box: [`crate::chat::composer::lists::above`].
pub(crate) const ABOVE: &str = "above-the-box";
/// How much of a line shows all of it, less what drawing on whole pixels cuts.
const WHOLE: f32 = 0.99;

/// The asks and questions a pane draws, by id.
pub type All = BTreeMap<String, Seen>;

#[derive(Debug, Clone, Default)]
pub struct Seen {
    /// The key of its first line, whether that is on screen, and whether it came after the card
    /// that is open.
    first: String,
    near: bool,
    late: bool,
}

/// Laid where the words of ask `id` begin, `line` high, on the card keyed `card`: it comes into
/// view once, from there.
pub(crate) fn first(pane: PaneId, card: &str, id: &str, line: f32) -> El {
    let key = format!("{card}.{id}.first");
    let [came, gone, moved] = [(); 3].map(|()| id.to_owned());
    let spec = IntersectionSpec::new().root(ABOVE).threshold(WHOLE);
    let first = el().key(key.clone()).absolute(0.0, 0.0).w_full().h(line);
    first
        .on_mount(move |win: &mut Win, tx: &mut Tx| {
            chat_mut(win, pane, |chat| {
                let seen = chat.seen.entry(came.clone()).or_default();
                (seen.first, seen.late) = (key.clone(), true);
            });
            tx.scroll_key_to(key.clone(), 0.0);
        })
        .on_unmount(move |win: &mut Win, _: &mut Tx| {
            chat_mut(win, pane, |chat| _ = chat.seen.remove(&gone));
        })
        .on_intersection(
            spec,
            move |win: &mut Win, entry: IntersectionEntry, tx: &mut Tx| {
                chat_mut(win, pane, |chat| {
                    if let Some(seen) = chat.seen.get_mut(&moved) {
                        seen.near = entry.intersection_ratio >= WHOLE;
                    }
                });
                tx.live_only();
            },
        )
}

/// Whether the card over the box, now at `stage`, leaves the view to what came after it opened.
/// That stays in view, if it was, as the card grows.
pub(crate) fn gives_way(win: &mut Win, tx: &mut Tx, pane: PaneId, stage: u8) -> bool {
    let mut late = false;
    chat_mut(win, pane, |chat| {
        for seen in chat.seen.values_mut() {
            seen.late &= stage > 0;
            late |= seen.late;
            if seen.late && seen.near {
                tx.scroll_key_to(seen.first.clone(), 0.0);
            }
        }
    });
    late
}

/// Whether a key may answer ask `id`: none when it is not drawn.
pub(crate) fn may_answer(win: &mut Win, tx: &Tx, pane: PaneId, id: &str) -> Option<bool> {
    let mut drawn = false;
    chat_mut(win, pane, |chat| drawn = chat.seen.contains_key(id));
    // Incident: one Return held down answered every ask that waited.
    drawn.then(|| !tx.key_repeat())
}
