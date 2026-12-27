//! A key answers an ask or a question only once all its words were on screen since it came and
//! the key's button is now. To one whose words are cut no key says yes.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

use rune::{El, IntersectionEntry, IntersectionSpec, Tx, col, el, text};
use yd_core::ids::PaneId;
use yd_core::tokens::Tokens;
use yd_ui::theme::look::{META, colour};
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
    /// None of its words is cut.
    whole: bool,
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
            chat_mut(win, pane, |chat| {
                let seen = chat.seen.entry(came.clone()).or_default();
                (seen.card, seen.late) = (card.clone(), true);
                (seen.most, seen.line) = (most, line);
            });
            tx.scroll_key_to(top.clone(), 0.0);
        })
        .on_unmount(move |win: &mut Win, _: &mut Tx| {
            chat_mut(win, pane, |chat| _ = chat.seen.remove(&gone));
        })
}

/// `words` as what ask `id` on `card` asks, watched in strips: `said`, or its start when `cut`.
/// ponytail: words over 128 rooms tall never count as read; their buttons still answer.
pub(crate) fn words(
    words: El,
    pane: PaneId,
    card: &str,
    id: &str,
    (said, cut): (impl Hash, bool),
) -> El {
    let mut hasher = DefaultHasher::new();
    said.hash(&mut hasher);
    // Another element for other words, which are read anew even where they stand as tall.
    let these = format!("{card}.{id}.{:x}", hasher.finish());
    let of = id.to_owned();
    let these = el().key(these).absolute(0.0, 0.0);
    let these = these.on_mount(move |win: &mut Win, _: &mut Tx| {
        chat_mut(win, pane, |chat| {
            let seen = chat.seen.entry(of.clone()).or_default();
            (seen.read, seen.whole) = (0, !cut);
        });
    });
    let strips = (0..u128::BITS).map(|nth| {
        let bit = 1_u128.wrapping_shl(nth);
        let strip = el().w_full().grow(1.0);
        watched(strip, pane, id, move |seen, on| {
            // One that leaves marks itself alone: the others may stand elsewhere by now.
            match on {
                true => (seen.now, seen.read) = (seen.now | bit, seen.read | bit),
                false => seen.now &= !bit,
            }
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
    let over = over.children(strips);
    col().w_full().child(words).child(over).child(these)
}

/// Says under the words on the card keyed `card` that they are cut: `shown` of `total`.
pub(crate) fn notice(tokens: &Tokens, card: &str, (shown, total): (usize, usize)) -> El {
    let said = "characters shown; only a button says yes";
    text(format!("[…] {shown} of {total} {said}"))
        .key(format!("{card}.cut"))
        .font(META)
        .color(colour(tokens.faint))
        .wrap_anywhere()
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

/// Whether a key that stands for `button` may answer ask `id`: none when it is not drawn. One not
/// read yet moves on by a roomful, at last to the button; one that is cut takes only a `no`.
pub(crate) fn may_answer(
    win: &mut Win,
    tx: &mut Tx,
    pane: PaneId,
    id: &str,
    button: &str,
    no: bool,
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
    Some(shown && (seen.whole || no))
}
