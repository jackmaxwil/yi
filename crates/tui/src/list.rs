//! The item marker a list line continues with, and whether a line is a marker alone.

/// The marker the next line starts with, indentation kept, or `None` when `line` is no item or
/// holds no text yet.
pub(crate) fn next(line: &str) -> Option<String> {
    let (indent, rest) = split_indent(line);
    let (marker, text) = split(rest)?;
    if text.trim().is_empty() {
        return None;
    }
    Some(format!("{indent}{marker}"))
}

/// True when the line is an indent and a marker with nothing after it: the item a person leaves
/// to finish the list, which never ships.
pub(crate) fn alone(line: &str) -> bool {
    let (_, rest) = split_indent(line);
    split(rest).is_some_and(|(_, text)| text.trim().is_empty())
}

/// True when the row at `row` sits inside a fence, where a marker continues nothing.
pub(crate) fn fenced(lines: &[&str], row: usize) -> bool {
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

/// The draft without the marker a finished list ends on, so no message ships a bare bullet.
pub(crate) fn strip_end(text: &str) -> &str {
    match text.rsplit_once('\n') {
        Some((head, last)) if alone(last) => head,
        Some(_) => text,
        None if alone(text) => "",
        None => text,
    }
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

/// A task box continues unchecked: a finished item is no statement about the next one.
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
    use super::{alone, next};

    fn continued(line: &str) -> Option<String> {
        next(line)
    }

    #[test]
    fn a_bullet_continues_itself_with_its_indent() {
        assert_eq!(continued("- gate is red").as_deref(), Some("- "));
        assert_eq!(continued("* gate is red").as_deref(), Some("* "));
        assert_eq!(continued("+ gate is red").as_deref(), Some("+ "));
        assert_eq!(continued("  - nested").as_deref(), Some("  - "));
        assert_eq!(continued("\t- nested").as_deref(), Some("\t- "));
    }

    #[test]
    fn an_ordered_item_counts_up_in_its_own_punctuation() {
        assert_eq!(continued("1. gate is red").as_deref(), Some("2. "));
        assert_eq!(continued("9) gate is red").as_deref(), Some("10) "));
        assert_eq!(continued(" 12. nested").as_deref(), Some(" 13. "));
        assert_eq!(continued("0. zero").as_deref(), Some("1. "));
    }

    #[test]
    fn a_quote_and_a_task_box_continue() {
        assert_eq!(continued("> quoted").as_deref(), Some("> "));
        assert_eq!(continued("- [ ] open").as_deref(), Some("- [ ] "));
        assert_eq!(continued("- [x] done").as_deref(), Some("- [ ] "));
        assert_eq!(continued("- [X] done").as_deref(), Some("- [ ] "));
    }

    #[test]
    fn prose_and_a_bare_marker_continue_nothing() {
        assert_eq!(continued("gate is red"), None);
        assert_eq!(continued(""), None);
        assert_eq!(continued("-"), None, "no space, no item");
        assert_eq!(continued("- "), None, "an empty item holds no next one");
        assert_eq!(continued("- [ ] "), None);
        assert_eq!(continued("1."), None);
        assert_eq!(continued("---"), None, "a rule is no item");
        assert_eq!(continued("-gate"), None);
        assert_eq!(continued("1.gate"), None);
        assert_eq!(
            continued("1234567890. wide"),
            None,
            "a number no list holds"
        );
    }

    #[test]
    fn a_marker_alone_is_the_end_of_the_list() {
        assert!(alone("- "));
        assert!(alone("  - [ ] "));
        assert!(alone("> "));
        assert!(alone("3) "));
        assert!(!alone("- a"));
        assert!(!alone("> quoted"));
        assert!(!alone(""));
        assert!(!alone("-"));
    }
}
