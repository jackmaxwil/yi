//! A large paste folded to one marker in the box, `[Paste #n, +N lines]`, and put back whole
//! when the draft is sent, as the terminal's composer does.

use std::collections::BTreeMap;

use rune::ClipboardContent;
use yd_core::ids::PaneId;
use yd_ui::win::Win;

/// A paste longer than this many lines, or [`MARKER_CHARS`] characters, is folded.
const MARKER_LINES: usize = 10;
const MARKER_CHARS: usize = 1000;

/// The pane's folded pastes, by number; numbers count up for the pane's life.
#[derive(Default)]
pub struct Pastes {
    counter: u32,
    held: BTreeMap<u32, String>,
}

/// The marker for paste `id` of `text`: its lines past [`MARKER_LINES`], else its characters.
fn marker(id: u32, text: &str) -> String {
    let lines = text.split('\n').count();
    match lines > MARKER_LINES {
        true => format!("[Paste #{id}, +{lines} lines]"),
        false => format!("[Paste #{id}, {} chars]", text.chars().count()),
    }
}

/// Folds a large paste into a marker at the caret; false leaves a short one to the editor.
pub(super) fn take(win: &mut Win, pane: PaneId, pasted: &ClipboardContent) -> bool {
    let text = pasted.text().replace("\r\n", "\n").replace('\r', "\n");
    let long = text.split('\n').count() > MARKER_LINES || text.chars().count() > MARKER_CHARS;
    if !long {
        return false;
    }
    let label = {
        let Ok(mut hub) = win.hub.try_borrow_mut() else {
            return false;
        };
        let Some(pastes) = hub.panes.get_mut::<Pastes>(Some(pane)) else {
            return false;
        };
        pastes.counter = pastes.counter.saturating_add(1);
        let label = marker(pastes.counter, &text);
        pastes.held.insert(pastes.counter, text);
        label
    };
    super::edit(win, pane).insert(&label);
    super::sync(win, pane);
    true
}

/// `words` with every marker the pane holds replaced by its paste.
pub(super) fn expand(win: &Win, pane: PaneId, words: &str) -> String {
    let hub = win.hub.try_borrow().ok();
    let pastes = hub
        .as_ref()
        .and_then(|hub| hub.panes.get::<Pastes>(Some(pane)));
    pastes.map_or_else(|| words.to_owned(), |p| expanded(&p.held, words))
}

/// Invariant: one pass, so a paste is never rescanned and a pasted body may hold a marker's
/// words; longer labels first, so `#1` never shadows `#10`.
fn expanded(held: &BTreeMap<u32, String>, words: &str) -> String {
    let mut labels: Vec<(String, &str)> = held
        .iter()
        .map(|(id, text)| (marker(*id, text), text.as_str()))
        .collect();
    if labels.is_empty() {
        return words.to_owned();
    }
    labels.sort_by_key(|(label, _)| std::cmp::Reverse(label.len()));
    let mut out = String::with_capacity(words.len());
    let mut rest = words;
    'outer: while !rest.is_empty() {
        for (label, text) in &labels {
            if let Some(after) = rest.strip_prefix(label.as_str()) {
                out.push_str(text);
                rest = after;
                continue 'outer;
            }
        }
        let mut chars = rest.chars();
        out.extend(chars.next());
        rest = chars.as_str();
    }
    out
}

/// Drops the pane's pastes: the box that named them was sent or cleared.
pub(super) fn forget(win: &mut Win, pane: PaneId) {
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(pastes) = hub.panes.get_mut::<Pastes>(Some(pane))
    {
        pastes.held.clear();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{expanded, marker};

    #[test]
    fn markers_expand_in_one_pass_and_ten_never_shadows_one() {
        let one = "a\n".repeat(11);
        let ten = "x".repeat(1001);
        let held = BTreeMap::from([(1, one.clone()), (10, ten.clone())]);
        assert_eq!(marker(1, &one), "[Paste #1, +12 lines]");
        assert_eq!(marker(10, &ten), "[Paste #10, 1001 chars]");
        let words = "see [Paste #10, 1001 chars] and [Paste #1, +12 lines] [Paste #2]";
        let want = format!("see {ten} and {one} [Paste #2]");
        assert_eq!(expanded(&held, words), want);
        let inner = BTreeMap::from([(1, "[Paste #1, +12 lines]".to_owned())]);
        assert_eq!(
            expanded(&inner, "é"),
            "é",
            "a non-ASCII draft walks by character"
        );
    }
}
