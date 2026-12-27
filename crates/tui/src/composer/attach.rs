//! A thing attached to a prompt: one mark in the draft that the send replaces with its words, and
//! the rule every mark keeps: it is whole or it is gone.

use std::ops::Range;

use tui_textarea::TextArea;

use super::Composer;

/// The most things one draft carries, as the desktop's tray.
pub const MAX_ATTACHED: usize = 12;
/// The most of one thing's words a prompt carries, in bytes.
pub const MAX_THING: usize = 8 * 1024;

fn held(words: &str) -> String {
    let kept = words
        .get(..words.floor_char_boundary(MAX_THING))
        .unwrap_or(words);
    if kept.len() == words.len() {
        return format!("\n{words}\n");
    }
    format!(
        "\n{kept}\n[…] kept {} of {} bytes of this thing (cap 8 KiB a thing) · read it where its first line says it is\n",
        kept.len(),
        words.len()
    )
}

impl Composer {
    /// Sets a named thing in the draft as one mark the send replaces with `words`; none once the
    /// draft holds [`MAX_ATTACHED`].
    pub fn attach(&mut self, label: &str, words: &str) -> Option<String> {
        if self.attached() >= MAX_ATTACHED {
            return None;
        }
        self.recalled = true;
        self.paste_counter += 1;
        let shown = |c: &char| !c.is_control() && !yi_types::encoding::invisible(*c);
        let label: String = label.chars().filter(shown).collect();
        let mark = format!("[{label} #{}]", self.paste_counter);
        let marks = self.marks();
        let text = self.text();
        let at = offset(self.textarea.lines(), self.textarea.cursor());
        let inside = marks.iter().any(|mark| mark.start < at && at < mark.end);
        let before = at.checked_sub(1).and_then(|at| text.chars().nth(at));
        let gap = if inside || before.is_some_and(|c| !c.is_whitespace()) {
            " "
        } else {
            ""
        };
        self.insert(&format!("{gap}{mark} "));
        self.things.insert(mark.clone(), held(words));
        Some(mark)
    }

    /// How many attached things the draft still names.
    pub(super) fn attached(&self) -> usize {
        let text = self.text();
        let named = |mark: &&String| text.contains(mark.as_str());
        self.things.keys().filter(named).count()
    }

    /// Where each mark of the draft is, in characters of its whole text.
    pub(super) fn marks(&self) -> Vec<Range<usize>> {
        let text = self.text();
        let named = (self.things.keys())
            .flat_map(|mark| text.match_indices(mark.as_str()))
            .map(|(at, mark)| (at, mark.len()));
        let numbered = ["[Paste #", "[Image #"].into_iter().flat_map(|open| {
            text.match_indices(open).filter_map(|(at, _)| {
                let (id, _) = text.get(at.checked_add(open.len())?..)?.split_once(']')?;
                let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, ',' | '+' | ' ');
                let is_mark = id.starts_with(|c: char| c.is_ascii_digit()) && id.chars().all(plain);
                is_mark.then(|| (at, open.len().saturating_add(id.len()).saturating_add(1)))
            })
        });
        let chars = |bytes: usize| text.get(..bytes).map_or(0, |head| head.chars().count());
        (named.chain(numbered))
            .map(|(at, len)| chars(at)..chars(at.saturating_add(len)))
            .collect()
    }

    pub(super) fn insert(&mut self, text: &str) {
        self.edit(|textarea| {
            textarea.insert_str(text);
        });
    }

    /// Invariant: every change of the draft but an undo goes through here, so a mark never loses
    /// its words to half an edit: one that cuts into a mark takes all of it, one inside goes after.
    pub(super) fn edit(&mut self, change: impl FnOnce(&mut TextArea<'static>)) {
        let marks = self.marks();
        if marks.is_empty() {
            return change(&mut self.textarea);
        }
        let mut tried = self.textarea.clone();
        change(&mut tried);
        match whole(&marks, self.textarea.lines(), &tried) {
            Some((at, cut, text)) => self.swap(at, cut, &text),
            None => self.textarea = tried,
        }
    }
}

/// The characters before a cursor's place, a line's end counted as one.
fn offset(lines: &[String], (row, col): (usize, usize)) -> usize {
    let above = lines.iter().take(row).map(|line| line.chars().count());
    above.fold(col, |all, line| all.saturating_add(line).saturating_add(1))
}

/// The place, the characters to cut there and the text to put in, for an edit that would have left
/// part of a mark; none when `tried` breaks no mark.
fn whole(
    marks: &[Range<usize>],
    lines: &[String],
    tried: &TextArea<'_>,
) -> Option<((usize, usize), usize, String)> {
    let before: Vec<char> = lines.join("\n").chars().collect();
    let after: Vec<char> = tried.lines().join("\n").chars().collect();
    // Invariant: an edit leaves the cursor at its end, so what follows the cursor was not touched.
    let end = offset(tried.lines(), tried.cursor());
    let rest = after.get(end..)?;
    if !before.ends_with(rest) {
        return None;
    }
    let to = before.len().saturating_sub(rest.len());
    let same = before
        .iter()
        .zip(&after)
        .take_while(|(one, other)| one == other);
    let from = same.count().min(to).min(end);
    let hit = |mark: &&Range<usize>| match from == to {
        true => from != end && mark.start < from && from < mark.end,
        false => mark.start < to && from < mark.end,
    };
    let hits = || marks.iter().filter(hit);
    let last = hits().map(|mark| mark.end).max()?.max(to);
    let first = match from == to {
        true => last,
        false => hits().map(|mark| mark.start).min()?.min(from),
    };
    if (first, last) == (from, to) {
        return None;
    }
    let head = before.get(..first)?;
    let row = head.iter().filter(|c| **c == '\n').count();
    let col = head.iter().rev().take_while(|c| **c != '\n').count();
    Some((
        (row, col),
        last.saturating_sub(first),
        after.get(from..end)?.iter().collect(),
    ))
}

impl crate::app::App {
    /// Attaches a thing to this chat's next prompt: its mark in the draft, or why not.
    pub fn attach(&mut self, label: &str, words: &str) -> Result<String, String> {
        let mark = self.composer.attach(label, words);
        self.scheduler.request();
        mark.ok_or_else(|| {
            format!("{MAX_ATTACHED} things are attached already (cap {MAX_ATTACHED} a prompt); send it, or take one out")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with a thirteenth thing taken in silence, or with a deleted one still counted.
    #[test]
    fn a_draft_holds_twelve_things_and_a_deleted_one_makes_room() {
        let mut composer = Composer::default();
        for n in 0..MAX_ATTACHED {
            assert!(composer.attach("notes.md", "words").is_some(), "{n}");
        }
        assert_eq!(composer.attach("notes.md", "words"), None);
        composer.backspace();
        composer.backspace();
        assert!(!composer.text().contains("#12]"), "{}", composer.text());
        assert!(composer.attach("naïve.md", "wörds").is_some());
        let sent = composer.expand_markers(&composer.text());
        assert!(sent.ends_with("\nwörds\n "), "{sent:?}");
    }

    /// Dies with a comment or a long paste lost without a word: its mark split by an insert, or
    /// half of it cut away by a word, a line or a selection, or not whole again after one undo.
    #[test]
    fn a_mark_is_whole_or_gone_whatever_edits_the_draft() {
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        let key = |code, held| KeyEvent::new(code, held);
        let (none, ctrl) = (KeyModifiers::NONE, KeyModifiers::CONTROL);
        let long = "naïve line\n".repeat(12);
        type Put = fn(&mut Composer, &str);
        let drafts: [(&str, Put); 3] = [
            ("[lib.rs:2 #1]", |draft, _| {
                draft.attach("lib.rs:2", "wörds");
            }),
            ("[Paste #1, +13 lines]", |draft, long| {
                draft.handle_paste(long);
                draft.insert(" ");
            }),
            ("[Image #1]", |draft, _| {
                draft.attach_image(crate::clipboard::ClipImage {
                    mime_type: "image/png".to_owned(),
                    data: String::new(),
                });
                draft.insert(" ");
            }),
        ];
        for (mark, put) in drafts {
            let len = mark.chars().count();
            // Each edit, how far left of the draft's end it is made, and what is left.
            let edits = [
                (
                    "a letter",
                    KeyCode::Char('é'),
                    none,
                    8,
                    format!("ü ok\n{mark}é tail"),
                ),
                (
                    "a newline",
                    KeyCode::Char('j'),
                    ctrl,
                    8,
                    format!("ü ok\n{mark}\n tail"),
                ),
                (
                    "ctrl+w after",
                    KeyCode::Char('w'),
                    ctrl,
                    5,
                    "ü ok\n tail".to_owned(),
                ),
                (
                    "ctrl+w inside",
                    KeyCode::Char('w'),
                    ctrl,
                    8,
                    "ü ok\n tail".to_owned(),
                ),
                (
                    "backspace inside",
                    KeyCode::Backspace,
                    none,
                    8,
                    "ü ok\n tail".to_owned(),
                ),
                (
                    "delete before",
                    KeyCode::Delete,
                    none,
                    5 + len,
                    "ü ok\n tail".to_owned(),
                ),
                (
                    "ctrl+k inside",
                    KeyCode::Char('k'),
                    ctrl,
                    8,
                    "ü ok\n".to_owned(),
                ),
                (
                    "ctrl+w past it",
                    KeyCode::Char('w'),
                    ctrl,
                    0,
                    format!("ü ok\n{mark} "),
                ),
            ];
            for (name, code, held, back, want) in edits {
                let mut draft = Composer::default();
                draft.insert("ü ok\n");
                put(&mut draft, &long);
                draft.insert("tail");
                let typed = draft.text();
                for _ in 0..back {
                    draft.input(key(KeyCode::Left, none));
                }
                match code {
                    KeyCode::Backspace => draft.backspace(),
                    _ => draft.input(key(code, held)),
                }
                assert_eq!(draft.text(), want, "{mark}: {name}");
                draft.input(key(KeyCode::Char('z'), ctrl));
                assert_eq!(draft.text(), typed, "{mark}: {name}, undone");
            }
        }
    }

    /// Dies with a second comment landing in the middle of the first one's mark.
    #[test]
    fn a_thing_attached_inside_a_mark_goes_after_it() {
        let mut draft = Composer::default();
        draft.attach("one", "first");
        for _ in 0..4 {
            draft.textarea.move_cursor(tui_textarea::CursorMove::Back);
        }
        draft.attach("two", "second");
        assert_eq!(draft.text(), "[one #1] [two #2]  ");
    }

    /// Dies with a cut nothing names, at the cap and one byte past it inside a character.
    #[test]
    fn a_things_words_past_the_cap_say_what_was_kept() {
        let whole = "x".repeat(MAX_THING);
        assert_eq!(held(&whole), format!("\n{whole}\n"));
        let over = format!("{}é", "x".repeat(MAX_THING - 1));
        let said = held(&over);
        assert!(
            said.contains("\n[…] kept 8191 of 8193 bytes of this thing (cap 8 KiB a thing)"),
            "{said}"
        );
    }
}
