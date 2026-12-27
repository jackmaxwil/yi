//! An ask or a question is answered by a key only once it was read. The rule: all the words of
//! what is asked have been on screen since it came, and the button the key stands for is now.

use std::collections::{BTreeMap, BTreeSet};

use rune::{El, IntersectionEntry, IntersectionSpec, Tx, col, el};
use yd_core::ids::PaneId;
use yd_ui::win::Win;

use crate::chat::pane::chat_mut;

/// The scroller over the box: [`crate::chat::composer::lists::above`].
pub(crate) const ABOVE: &str = "above-the-box";
/// How much of a strip or a button shows all of it, less what drawing on whole pixels cuts.
const WHOLE: f32 = 0.99;

/// What has been on screen of each ask or question a pane shows, by its id.
pub type All = BTreeMap<String, Seen>;

#[derive(Debug, Clone, Default)]
pub struct Seen {
    /// The key its buttons' keys start with.
    card: String,
    /// The strips of its words, first to last, that were on screen since it came, and are now.
    read: u128,
    now: u128,
    /// The buttons on screen now, by the end of their keys.
    buttons: BTreeSet<String>,
    /// How tall its words are, how much of that their own scroller shows, and a line of them.
    tall: f32,
    most: f32,
    line: f32,
    /// It came after the card that is open.
    late: bool,
}

fn watched(part: El, pane: PaneId, id: &str, mark: impl Fn(&mut Seen, bool) + 'static) -> El {
    let (id, spec) = (id.to_owned(), IntersectionSpec::new().root(ABOVE));
    part.on_intersection(
        spec.threshold(WHOLE),
        move |win: &mut Win, entry: IntersectionEntry, tx: &mut Tx| {
            chat_mut(win, pane, |chat| {
                if let Some(seen) = chat.seen.get_mut(&id) {
                    mark(seen, entry.intersection_ratio >= WHOLE);
                }
            });
            tx.live_only();
        },
    )
}

/// Laid where the words of ask `id` begin, on the card keyed `card`: it comes into view once,
/// from there. The words' own scroller shows `most` of them, whose lines are `line` high.
pub(crate) fn first(pane: PaneId, card: &str, id: &str, (line, most): (f32, f32)) -> El {
    let key = format!("{card}.{id}.first");
    let (top, card) = (key.clone(), card.to_owned());
    let (came, gone) = (id.to_owned(), id.to_owned());
    let first = el().key(key).absolute(0.0, 0.0).w_full().h(line);
    first
        .on_mount(move |win: &mut Win, tx: &mut Tx| {
            let new = Seen {
                card: card.clone(),
                most,
                line,
                late: true,
                ..Seen::default()
            };
            chat_mut(win, pane, |chat| _ = chat.seen.insert(came.clone(), new));
            tx.scroll_key_to(top.clone(), 0.0);
        })
        .on_unmount(move |win: &mut Win, _: &mut Tx| {
            chat_mut(win, pane, |chat| _ = chat.seen.remove(&gone));
        })
}

/// `words` as what ask `id` on the card keyed `card` asks, watched a strip at a time.
/// ponytail: words over 128 rooms tall never count as read; their buttons still answer.
pub(crate) fn words(words: El, pane: PaneId, card: &str, id: &str) -> El {
    let strips = (0..u128::BITS).map(|nth| {
        let bit = 1_u128.wrapping_shl(nth);
        let strip = el().w_full().grow(1.0);
        watched(strip, pane, id, move |seen, on| {
            seen.now = if on { seen.now | bit } else { seen.now & !bit };
            seen.read |= seen.now;
        })
    });
    let of = id.to_owned();
    let over = col()
        .key(format!("{card}.{id}.words"))
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .py(1.0)
        .on_layout_tx(move |win: &mut Win, [.., tall], tx: &mut Tx| {
            chat_mut(win, pane, |chat| {
                let seen = chat.seen.get_mut(&of);
                // Words that wrap anew stand elsewhere, so what was read is read again.
                if let Some(seen) = seen.filter(|seen| (seen.tall - tall).abs() > 0.5) {
                    (seen.tall, seen.read) = (tall, 0);
                }
            });
            tx.live_only();
        });
    col().w_full().child(words).child(over.children(strips))
}

/// `button` as the one of ask `id` whose key ends in `name`.
pub(crate) fn button(button: El, pane: PaneId, id: &str, name: &str) -> El {
    let name = name.to_owned();
    watched(button, pane, id, move |seen, on| {
        _ = match on {
            true => seen.buttons.insert(name.clone()),
            false => seen.buttons.remove(&name),
        };
    })
}

/// Whether the card over the box, now at `stage`, leaves the view to what came after it opened.
/// That stays in view, if it was, as the card grows.
pub(crate) fn gives_way(win: &mut Win, tx: &mut Tx, pane: PaneId, stage: u8) -> bool {
    let mut late = false;
    chat_mut(win, pane, |chat| {
        for (id, seen) in &mut chat.seen {
            seen.late &= stage > 0;
            late |= seen.late;
            if seen.late && (seen.now != 0 || !seen.buttons.is_empty()) {
                tx.scroll_key_to(format!("{}.{id}.first", seen.card), 0.0);
            }
        }
    });
    late
}

/// Whether a key that stands for `button` may answer ask `id`: none when it is not drawn. One
/// drawn and not read yet moves on by what the scroller has room for instead.
pub(crate) fn may_answer(
    win: &mut Win,
    tx: &mut Tx,
    pane: PaneId,
    id: &str,
    button: &str,
) -> Option<bool> {
    // Incident: one Return held down answered every ask that waited.
    if tx.key_repeat() {
        return Some(false);
    }
    let mut drawn = None;
    chat_mut(win, pane, |chat| {
        drawn = chat.seen.get_mut(id).map(|seen| {
            seen.read |= seen.now;
            seen.clone()
        });
    });
    let seen = drawn?;
    let (card, strips) = (&seen.card, seen.read.trailing_ones());
    if strips < u128::BITS {
        // From the line before, which the view may have cut.
        let read = seen.tall * strips as f32 / u128::BITS as f32;
        let from = (read - seen.line).max(0.0);
        let own = from.min((seen.tall - seen.most).max(0.0));
        if seen.tall > seen.most {
            tx.scroll_key_to(format!("{card}.{id}.words"), -own);
        }
        tx.scroll_key_to(format!("{card}.{id}.first"), own - from);
        return Some(false);
    }
    let shown = seen.buttons.contains(button);
    if !shown {
        tx.scroll_into_view(format!("{card}.{button}"));
    }
    Some(shown)
}
