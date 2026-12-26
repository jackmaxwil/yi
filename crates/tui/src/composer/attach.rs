//! A thing attached to a prompt: one mark in the draft that the send replaces with its words.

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
        let label: String = label.chars().filter(|c| !c.is_control()).collect();
        let mark = format!("[{label} #{}]", self.paste_counter);
        let (row, col) = self.textarea.cursor();
        let line = self.textarea.lines().get(row);
        let before = col.checked_sub(1).and_then(|at| line?.chars().nth(at));
        let gap = if before.is_some_and(|c| !c.is_whitespace()) {
            " "
        } else {
            ""
        };
        self.textarea.insert_str(format!("{gap}{mark} "));
        self.things.insert(mark.clone(), held(words));
        Some(mark)
    }

    /// How many attached things the draft still names.
    pub(super) fn attached(&self) -> usize {
        let text = self.text();
        let named = |mark: &&String| text.contains(mark.as_str());
        self.things.keys().filter(named).count()
    }

    /// Deletes the mark the draft ends its `before` with, whole; false when it ends in none.
    pub(super) fn detach(&mut self, before: &str) -> bool {
        let mark = self.things.keys().find(|mark| before.ends_with(*mark));
        for _ in mark.into_iter().flat_map(|mark| mark.chars()) {
            self.textarea.delete_char();
        }
        mark.is_some()
    }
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
