//! The list item the box offers under its last line: taken by a key, refused by one, and written
//! by neither until taken.

use super::{Composer, Group};

impl Composer {
    /// The next item's marker, offered as a dim row under the caret; nothing is written until a
    /// key takes it.
    pub(crate) fn marker(&self) -> Option<&str> {
        self.marker.as_deref()
    }

    /// Takes the offered marker as a new item, one undo step over both edits.
    pub(crate) fn take_marker(&mut self) -> bool {
        let Some(marker) = self.marker.take() else {
            return false;
        };
        let before = self.textarea.cursor();
        self.textarea.insert_newline();
        let typed = usize::from(self.textarea.insert_str(&marker));
        self.group = Some(Group {
            steps: typed.saturating_add(1),
            undo: true,
            lines: self.textarea.lines().to_vec(),
            cursor: before,
        });
        true
    }

    /// Refuses the offered marker until the draft changes; false when none was offered.
    pub(crate) fn refuse_marker(&mut self) -> bool {
        if self.marker.take().is_none() {
            return false;
        }
        self.marker_refused = Some(self.text());
        true
    }

    /// Invariant: the offer draws on a row [`Composer::layout`] grew for it, so it is made only
    /// where the caret ends the last line, where that row exists.
    pub(super) fn sync_marker(&mut self) {
        let text = self.text();
        if self.marker_refused.as_deref() == Some(text.as_str()) {
            self.marker = None;
            return;
        }
        self.marker_refused = None;
        let (row, col) = self.textarea.cursor();
        let lines: Vec<&str> = text.split('\n').collect();
        let line = lines.get(row).copied().unwrap_or_default();
        let offered = lines.len() == row.saturating_add(1)
            && col == line.chars().count()
            && !crate::list::fenced(&lines, row);
        self.marker = offered.then(|| crate::list::next(line)).flatten();
    }
}
