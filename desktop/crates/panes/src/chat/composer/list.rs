//! The item marker a list line continues with: the rule, the dim row it is offered on, and the
//! keys that take or refuse it.

use rune::{El, Key, KeyEvent, row, text};
use yd_core::ids::PaneId;
use yd_core::tokens::Tokens;
use yd_ui::theme::look::{META, colour};
use yd_ui::win::Win;

/// The marker the next line starts with, indentation kept, or `None` when the line is no item or
/// holds no text yet.
pub(super) fn next(line: &str) -> Option<String> {
    let (indent, rest) = split_indent(line);
    let (marker, text) = split(rest)?;
    if text.trim().is_empty() {
        return None;
    }
    Some(format!("{indent}{marker}"))
}

/// True when the line is an indent and a marker with nothing after it: the item a person leaves
/// to finish the list, which never ships.
pub(super) fn alone(line: &str) -> bool {
    let (_, rest) = split_indent(line);
    split(rest).is_some_and(|(_, text)| text.trim().is_empty())
}

/// The draft without the marker a finished list ends on, so no message ships a bare bullet.
pub(super) fn strip_end(text: &str) -> &str {
    match text.rsplit_once('\n') {
        Some((head, last)) if alone(last) => head,
        Some(_) => text,
        None if alone(text) => "",
        None => text,
    }
}

/// True when the row at `row` sits inside a fence, where a marker continues nothing.
fn fenced(lines: &[&str], row: usize) -> bool {
    let fences = lines
        .iter()
        .take(row)
        .filter(|line| {
            let line = line.trim_start();
            line.starts_with("```") || line.starts_with("~~~")
        })
        .count();
    fences % 2 == 1
}

/// The marker the draft offers, and only with the caret at the draft's end.
pub(super) fn offered(draft: &str, caret: usize) -> Option<String> {
    if caret != draft.len() {
        return None;
    }
    let lines: Vec<&str> = draft.split('\n').collect();
    let row = lines.len().saturating_sub(1);
    if fenced(&lines, row) {
        return None;
    }
    next(lines.last().copied().unwrap_or_default())
}

/// The draft text this pane last refused a marker over.
fn refused(win: &mut Win, pane: PaneId) -> Option<String> {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return None;
    };
    hub.panes
        .get_mut::<super::Marker>(Some(pane))
        .and_then(|kept| kept.0.clone())
}

/// Takes the offered marker as a new item; false when none was offered.
pub(super) fn take(win: &mut Win, pane: PaneId) -> bool {
    let draft = super::edit(win, pane);
    let (text, caret) = (draft.text.clone(), draft.focus);
    if refused(win, pane).as_deref() == Some(text.as_str()) {
        return false;
    }
    let Some(marker) = offered(&text, caret) else {
        return false;
    };
    let mut next = text;
    next.push('\n');
    next.push_str(&marker);
    super::put(win, pane, next);
    true
}

/// Refuses the marker over this draft; false when none was offered or it was refused already.
pub(super) fn refuse(win: &mut Win, pane: PaneId) -> bool {
    let draft = super::edit(win, pane);
    let (text, caret) = (draft.text.clone(), draft.focus);
    if refused(win, pane).as_deref() == Some(text.as_str()) || offered(&text, caret).is_none() {
        return false;
    }
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(kept) = hub.panes.get_mut::<super::Marker>(Some(pane))
    {
        kept.0 = Some(text);
    }
    true
}

/// Tab and the right arrow take an offered marker; Enter takes it in the composer, after the
/// completion lists.
pub(super) fn takes(event: &KeyEvent) -> bool {
    let mods = event.mods;
    let bare = !(mods.shift || mods.alt || mods.ctrl || mods.cmd || mods.logo);
    bare && matches!(event.key, Key::Tab | Key::Right)
}

/// The left side of the keyboard refuses it, and then does its own work.
pub(super) fn refuses(event: &KeyEvent) -> bool {
    let mods = event.mods;
    let bare = !(mods.shift || mods.alt || mods.ctrl || mods.cmd || mods.logo);
    bare && matches!(event.key, Key::Left | Key::Backspace | Key::Delete)
}

/// The row the marker is offered on, dim under the box.
pub(super) fn marker(tokens: &Tokens, key: &str, draft: &str, caret: usize) -> Option<El> {
    let marker = offered(draft, caret)?;
    let dim = text(marker).font(META).color(colour(tokens.faint));
    Some(
        row()
            .key(format!("{key}.composer.list"))
            .w_full()
            .px(8.0)
            .h(17.0)
            .center_y()
            .child(dim),
    )
}

fn split_indent(line: &str) -> (&str, &str) {
    let at = line
        .char_indices()
        .find(|(_, ch)| *ch != ' ' && *ch != '\t')
        .map_or(line.len(), |(at, _)| at);
    line.split_at(at)
}

fn split(rest: &str) -> Option<(String, &str)> {
    if let Some(text) = rest.strip_prefix("> ") {
        return Some(("> ".to_owned(), text));
    }
    for bullet in ['-', '*', '+'] {
        let open = format!("{bullet} ");
        let Some(text) = rest.strip_prefix(open.as_str()) else {
            continue;
        };
        if let Some(boxed) = task(text) {
            return Some(("- [ ] ".to_owned(), boxed));
        }
        return Some((open, text));
    }
    numbered(rest)
}

fn task(text: &str) -> Option<&str> {
    ["[ ] ", "[x] ", "[X] "]
        .iter()
        .find_map(|open| text.strip_prefix(open))
}

fn numbered(rest: &str) -> Option<(String, &str)> {
    let digits = rest
        .char_indices()
        .take_while(|(_, ch)| ch.is_ascii_digit())
        .count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let (digits, rest) = rest.split_at(digits);
    let mark = rest
        .chars()
        .next()
        .filter(|mark| matches!(mark, '.' | ')'))?;
    let text = rest.strip_prefix(mark)?.strip_prefix(' ')?;
    let number = digits.parse::<u64>().ok()?.saturating_add(1);
    Some((format!("{number}{mark} "), text))
}

#[cfg(test)]
mod tests {
    use super::{alone, next, offered, strip_end};

    #[test]
    fn an_item_counts_up_in_its_own_marker_and_indent() {
        assert_eq!(next("1. gate").as_deref(), Some("2. "));
        assert_eq!(next("9) gate").as_deref(), Some("10) "));
        assert_eq!(next("  - nested").as_deref(), Some("  - "));
        assert_eq!(next("* a").as_deref(), Some("* "));
        assert_eq!(next("> quoted").as_deref(), Some("> "));
        assert_eq!(next("- [x] done").as_deref(), Some("- [ ] "));
        assert_eq!(next("prose"), None);
        assert_eq!(next("- "), None);
    }

    #[test]
    fn the_offer_stands_only_at_the_drafts_end_and_outside_a_fence() {
        assert_eq!(offered("- a", 3).as_deref(), Some("- "));
        assert_eq!(
            offered("- a\n", 4),
            None,
            "a line with nothing after it offers none"
        );
        assert_eq!(offered("- a b", 2), None, "the caret is not at the end");
        assert_eq!(offered("```\n- code", 11), None, "a fence holds code");
        let after = "```\n- code\n```\n- off";
        assert_eq!(offered(after, after.len()).as_deref(), Some("- "));
    }

    #[test]
    fn the_marker_a_finished_list_ends_on_never_ships() {
        assert_eq!(strip_end("1. a\n2. b"), "1. a\n2. b");
        assert_eq!(strip_end("1. a\n2. "), "1. a");
        assert_eq!(strip_end("2. "), "");
        assert_eq!(strip_end("- a\n"), "- a\n");
    }

    #[test]
    fn a_marker_alone_is_the_end_of_the_list() {
        assert!(alone("- "));
        assert!(!alone("- a"));
        assert!(!alone(""));
    }
}
