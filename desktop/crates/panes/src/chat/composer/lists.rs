//! The `:` emoji list and the address list, read from the draft's last word as the terminal
//! reads its token (`crates/tui/src/assist/pick.rs`), and a closed `:name:` swapped for its emoji.

use rune::{Cursor, El, col, row, text};
use yd_core::ids::PaneId;
use yd_core::tokens::Tokens;
use yd_ui::theme::look::{META, colour};
use yd_ui::win::Win;

use crate::chat::messages::line;

/// The schemes the terminal lists, in its order.
const SCHEMES: [&str; 5] = ["history://", "yi://", "kernel://", "local://", "family://"];

/// One row: what it shows and what takes the word's place.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Row {
    label: String,
    insert: String,
}

/// The rows the draft's last word opens, and the byte its word starts at.
fn rows(draft: &str) -> Option<(usize, Vec<Row>)> {
    let start = word_start(draft);
    let word = draft.get(start..)?;
    let rows = match word.strip_prefix(':') {
        Some(query) if query.chars().count() >= 2 => emoji_rows(query),
        _ => scheme_rows(word),
    };
    (!rows.is_empty()).then_some((start, rows))
}

/// The byte the text's last whitespace-separated word starts at.
fn word_start(text: &str) -> usize {
    let last = text.char_indices().rev().find(|(_, c)| c.is_whitespace());
    last.map_or(0, |(at, c)| at.saturating_add(c.len_utf8()))
}

fn emoji_rows(query: &str) -> Vec<Row> {
    let hits = EMOJI.iter().filter(|(name, _)| name.starts_with(query));
    let hits = hits.filter(|_| !query.contains(':'));
    hits.map(|(name, emoji)| Row {
        label: format!(":{name}: {emoji}"),
        insert: (*emoji).to_owned(),
    })
    .collect()
}

/// Invariant: a scheme lists once its name is spelled up to a colon, so a prose word never opens one.
fn scheme_rows(word: &str) -> Vec<Row> {
    let Some((name, _)) = word.split_once(':') else {
        return Vec::new();
    };
    let spelled = |scheme: &&&str| {
        name.chars().count() >= 2
            && scheme.starts_with(name)
            && **scheme != word
            && (scheme.starts_with(word) || word == format!("{name}:"))
    };
    let hits = SCHEMES.iter().filter(spelled);
    hits.map(|scheme| Row {
        label: (*scheme).to_owned(),
        insert: (*scheme).to_owned(),
    })
    .collect()
}

/// Puts `insert` in place of the draft's last word, the caret after it.
fn take(win: &mut Win, pane: PaneId, start: usize, insert: &str) {
    let mut text = super::edit(win, pane)
        .text
        .get(..start)
        .unwrap_or_default()
        .to_owned();
    text.push_str(insert);
    super::put(win, pane, text);
}

/// Return with a list open takes its first row, as the `@` and `/` lists do.
pub(super) fn enter(win: &mut Win, pane: PaneId) -> bool {
    let draft = super::edit(win, pane).text.clone();
    let Some((start, rows)) = rows(&draft) else {
        return false;
    };
    let Some(first) = rows.first() else {
        return false;
    };
    take(win, pane, start, &first.insert);
    true
}

/// The emoji for a `:name:` just closed at the caret, as a byte range of the draft. Only a
/// whole word outside code is swapped, so `std::x::y`, `10:100:` and code keep their colons.
fn shortcode(draft: &str, caret: usize) -> Option<(usize, usize, &'static str)> {
    let before = draft.get(..caret)?;
    let after = draft.get(caret..)?;
    if after.chars().next().is_some_and(|c| !c.is_whitespace()) {
        return None;
    }
    let start = word_start(before);
    let word = before.get(start..)?;
    let name = word.strip_prefix(':')?.strip_suffix(':')?;
    if name.is_empty() || name.contains(':') || in_code(before.get(..start)?) {
        return None;
    }
    let emoji = EMOJI.iter().find(|(key, _)| *key == name)?.1;
    Some((start, caret, emoji))
}

/// Whether text that ends here sits in an open fence or an open inline span of code.
fn in_code(before: &str) -> bool {
    let fence = |l: &&str| l.trim_start().starts_with("```") || l.trim_start().starts_with("~~~");
    let fences = before.lines().filter(fence).count();
    let line = before.rsplit('\n').next().unwrap_or_default();
    fences % 2 == 1 || line.matches('`').count() % 2 == 1
}

/// After each change: a `:name:` the person just closed becomes its emoji.
pub(super) fn swap(win: &mut Win, pane: PaneId) {
    let draft = super::edit(win, pane);
    let caret = draft.focus;
    let Some((start, end, emoji)) = shortcode(&draft.text, caret) else {
        return;
    };
    let mut text = draft.text.clone();
    text.replace_range(start..end, emoji);
    draft.replace_text(text);
    draft.set_caret(start.saturating_add(emoji.len()));
}

/// The list over the composer: each row a press that takes it; Return takes the first.
pub(super) fn menu(tokens: &Tokens, key: &str, pane: PaneId, draft: &str) -> Option<El> {
    let (start, found) = rows(draft)?;
    let key = format!("{key}.composer.picks");
    let list = col().key(key.clone()).w_full().py(3.0).radius(6.0);
    let rows = found
        .into_iter()
        .enumerate()
        .map(|(n, Row { label, insert })| {
            row()
                .key(format!("{key}.{n}"))
                .w_full()
                .h(18.0)
                .px(8.0)
                .center_y()
                .cursor(Cursor::Pointer)
                .label(format!("Insert {label}"))
                .child(text(line(&label, 120)).font(META).color(colour(tokens.fg)))
                .on_press(move |win: &mut Win| take(win, pane, start, &insert))
        });
    Some(list.fill(colour(tokens.raised)).children(rows))
}

/// The terminal's table, in its order.
const EMOJI: &[(&str, &str)] = &[
    ("joy", "😂"),
    ("smile", "😄"),
    ("grin", "😁"),
    ("wink", "😉"),
    ("sob", "😭"),
    ("heart", "❤️"),
    ("thumbsup", "👍"),
    ("thumbsdown", "👎"),
    ("fire", "🔥"),
    ("rocket", "🚀"),
    ("eyes", "👀"),
    ("tada", "🎉"),
    ("check", "✅"),
    ("x", "❌"),
    ("warning", "⚠️"),
    ("star", "⭐"),
    ("wave", "👋"),
    ("clap", "👏"),
    ("ok_hand", "👌"),
    ("100", "💯"),
    ("thinking", "🤔"),
    ("sparkles", "✨"),
    ("zap", "⚡"),
    ("bug", "🐛"),
    ("memo", "📝"),
    ("bulb", "💡"),
];

#[cfg(test)]
mod tests {
    use super::{rows, shortcode};

    fn labels(draft: &str) -> Vec<String> {
        rows(draft).map_or_else(Vec::new, |(_, rows)| {
            rows.into_iter().map(|r| r.label).collect()
        })
    }

    #[test]
    fn two_letters_after_a_colon_list_the_emoji_they_start() {
        assert_eq!(
            labels("ship it :th"),
            [":thumbsup: 👍", ":thumbsdown: 👎", ":thinking: 🤔"]
        );
        assert_eq!(
            labels("ship it :t"),
            Vec::<String>::new(),
            "one letter lists nothing"
        );
        assert_eq!(
            labels("ship it :th "),
            Vec::<String>::new(),
            "a space closes the word"
        );
        assert_eq!(
            rows("é :fi").map(|(at, _)| at),
            Some(3),
            "a byte, past a two-byte char"
        );
    }

    #[test]
    fn a_scheme_lists_once_its_name_is_spelled_to_a_colon() {
        assert_eq!(labels("read yi:"), ["yi://"]);
        assert_eq!(
            labels("read ker:"),
            ["kernel://"],
            "a name and a colon list its scheme"
        );
        assert_eq!(
            labels("read k:"),
            Vec::<String>::new(),
            "one letter names none"
        );
        assert_eq!(labels("read kernel:/"), ["kernel://"]);
        assert_eq!(
            labels("read yi://"),
            Vec::<String>::new(),
            "spelled out lists nothing"
        );
        assert_eq!(labels("note: the plan"), Vec::<String>::new());
    }

    #[test]
    fn a_closed_shortcode_becomes_its_emoji_outside_code() {
        let at = |draft: &str| shortcode(draft, draft.len());
        assert_eq!(at("nice :tada:"), Some((5, 11, "🎉")));
        assert_eq!(at("std::x::y:"), None);
        assert_eq!(at("10:100:"), None);
        assert_eq!(at("see `:tada:"), None, "inside inline code");
        assert_eq!(at("```\n:tada:"), None, "inside a fence");
        assert_eq!(at(":nosuch:"), None);
        assert_eq!(shortcode(":tada:x", 6), None, "half a word");
    }
}
