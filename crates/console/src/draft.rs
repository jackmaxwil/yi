//! One open file's side of its draft on the host: when an ask is due, what is said of the typed
//! text, and the clash the person has yet to settle.

use std::ops::Range;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use tui_textarea::TextArea;
use yi_types::draft::{BACK, Buffer, Clash, DraftAsk, DraftResult, Splice, changed_text_lines};
use yi_types::lang::{SETTLE_FIRST, UNDER_TIMELINE};

use crate::editor_model::area;
use crate::model::{Editor, SessionId};
use crate::settle::Settling;

/// An edit goes out this long after the last key, and never later than [`LONGEST`] after the first.
const PAUSE: Duration = Duration::from_millis(150);
const LONGEST: Duration = Duration::from_millis(500);
const RETRY: Duration = Duration::from_secs(2);
/// Invariant: a clash reads no key as its answer until it has stood, and no key has come, for this
/// long, so an `r` meant as text never throws the text away.
const SETTLE: Duration = Duration::from_millis(700);
/// Replaced texts an undo reaches back through, each held whole.
const REPLACED: usize = 50;
const OLDER: &str = "this Yi server is older and cannot keep edits; restart it to edit";

pub struct Draft {
    pub(crate) id: u64,
    pub(crate) session: Option<SessionId>,
    pub(crate) tried: Vec<SessionId>,
    /// The path as the host spells it, which its notices carry.
    pub(crate) place: Option<String>,
    buffer: Buffer,
    /// The texts replaced whole and those an undo took back out, each with its own edits.
    replaced: [Vec<TextArea<'static>>; 2],
    /// Why nothing is asked of a host for this file.
    pub(crate) stopped: Option<String>,
    refusal: Option<String>,
    due: Option<Instant>,
    since: Option<Instant>,
    /// The last key, or the bar coming up after it.
    last_key: Option<Instant>,
    /// The session's agent wrote this file and the write is not read back yet.
    pub(crate) by_yi: bool,
    /// The clash whose bar the person put away, by the file's hash.
    hidden: Option<Option<String>>,
    saving: bool,
    /// The clashes are being settled in place of the text.
    pub(crate) settling: Option<Settling>,
    now: String,
    seen: Option<u64>,
    view_seen: Option<u64>,
    marks: Vec<Range<usize>>,
    base_lines: Vec<String>,
    window: Option<Range<usize>>,
    pub dirty: bool,
    kept: bool,
    kept_at: Option<Instant>,
    pub(crate) turn: u64,
    pub(crate) said: String,
}

impl Draft {
    pub(crate) fn new() -> Self {
        Self {
            id: 0,
            session: None,
            tried: Vec::new(),
            place: None,
            buffer: Buffer::new(),
            replaced: [Vec::new(), Vec::new()],
            stopped: None,
            refusal: None,
            due: None,
            since: None,
            last_key: None,
            by_yi: false,
            hidden: None,
            saving: false,
            settling: None,
            now: String::new(),
            seen: None,
            view_seen: None,
            marks: Vec::new(),
            base_lines: vec![String::new()],
            window: None,
            dirty: false,
            kept: false,
            kept_at: None,
            turn: 0,
            said: String::new(),
        }
    }

    /// Whether keys were pressed whose pause has not run out.
    pub(crate) fn typing(&self) -> bool {
        self.since.is_some() && self.stopped.is_none()
    }

    fn hurry(&mut self, at: Instant) {
        self.due = Some(at);
    }

    pub(crate) fn why_not(&self) -> Option<&str> {
        self.stopped.as_deref().or_else(|| self.buffer.read_only())
    }

    /// The host predates edits kept there, and language help with them.
    pub(crate) fn older(&self) -> bool {
        self.stopped.as_deref() == Some(OLDER)
    }

    pub(crate) fn typable(&self) -> bool {
        self.why_not().is_none() && self.buffer.ready()
    }

    pub(crate) fn was(&self) -> &str {
        self.buffer.was()
    }

    pub(crate) fn marks(&self) -> &[Range<usize>] {
        &self.marks
    }

    /// The clash whose bar is up.
    pub(crate) fn clash(&self) -> Option<&Clash> {
        let hidden = self.hidden.as_ref();
        let clash = self.buffer.clash();
        clash.filter(|clash| hidden != Some(&clash.disk) && self.settling.is_none())
    }

    /// Whether the clashes stand where the text does.
    pub(crate) fn text_hidden(&self) -> bool {
        self.settling.as_ref().is_some_and(|s| !s.writing)
    }

    pub(crate) fn merging(&self) -> Option<&str> {
        self.buffer.merging()
    }

    pub(crate) fn told(&mut self, notice: &yi_types::draft::AcpDraftChanged, at: Instant) {
        if self.buffer.told(notice) {
            self.hurry(at);
        }
        self.settling.iter_mut().for_each(|s| s.clashes.look());
    }

    pub(crate) fn lost(&mut self, at: Instant) {
        self.buffer.lost();
        self.settling.iter_mut().for_each(|s| s.clashes.lost());
        self.hurry(at);
    }

    pub(crate) fn look(&mut self, at: Instant) {
        self.buffer.look();
        self.hurry(at);
    }

    /// What the pane's title says of the text.
    pub(crate) fn aside(&self, at: Instant) -> String {
        if let Some(settling) = self.settling.as_ref().filter(|s| !s.writing) {
            return settling.aside();
        }
        if self.why_not().is_some() {
            return "read-only".to_owned();
        }
        if !self.buffer.ready() {
            return "read-only · waiting for Yi".to_owned();
        }
        if !self.dirty {
            return String::new();
        }
        if !self.kept {
            return "unsaved · not kept yet".to_owned();
        }
        let ago = self
            .kept_at
            .map(|kept| match at.saturating_duration_since(kept).as_secs() {
                0 => " just now".to_owned(),
                s @ 1..60 => format!(" {s} s ago"),
                s @ 60..3600 => format!(" {} min ago", s / 60),
                s => format!(" {} h ago", s / 3600),
            });
        format!("unsaved · kept safe{}", ago.unwrap_or_default())
    }
}

impl Editor {
    pub(crate) fn sync_view(&mut self) {
        let draft = &mut self.draft;
        if draft.view_seen == Some(self.rev) {
            return;
        }
        let lines = self.text.lines();
        let whole = 0..draft.base_lines.len();
        let window = draft
            .window
            .as_ref()
            .filter(|_| draft.base_lines.len() == lines.len());
        let old = window
            .and_then(|range| draft.base_lines.get(range.clone()))
            .unwrap_or(&draft.base_lines);
        let new = window
            .and_then(|range| lines.get(range.clone()))
            .unwrap_or(lines);
        let start = window.map_or(0, |range| range.start);
        let (different, mut marks) = changed_text_lines(old, new);
        for run in &mut marks {
            run.start = run.start.saturating_add(start);
            run.end = run.end.saturating_add(start);
        }
        if window.is_none() && draft.base_lines.len() == lines.len() {
            let head = draft
                .base_lines
                .iter()
                .zip(lines)
                .take_while(|(a, b)| a == b)
                .count();
            let tail = draft
                .base_lines
                .iter()
                .rev()
                .zip(lines.iter().rev())
                .take(whole.end.saturating_sub(head))
                .take_while(|(a, b)| a == b)
                .count();
            draft.window = Some(head..whole.end.saturating_sub(tail));
        }
        draft.dirty = draft.buffer.ready() && draft.buffer.read_only().is_none() && different;
        draft.marks = if draft.dirty { marks } else { Vec::new() };
        if draft.seen != Some(self.rev) {
            draft.kept = false;
        }
        draft.view_seen = Some(self.rev);
        draft.turn = draft.turn.wrapping_add(1);
    }

    /// The typed text whole, as the host is told it.
    pub(crate) fn words(&mut self) -> &str {
        self.sync();
        &self.draft.now
    }

    /// Reads the typed text once per change, as nothing else here may join it.
    pub(crate) fn sync(&mut self) {
        let draft = &mut self.draft;
        if draft.seen == Some(self.rev) {
            return;
        }
        let now = self.text.lines().join("\n");
        draft.kept = draft.buffer.settled(&now) || (draft.kept && now == draft.now);
        draft.dirty = draft.buffer.dirty(&now);
        draft.now = now;
        draft.seen = Some(self.rev);
        draft.turn = draft.turn.wrapping_add(1);
    }

    pub(crate) fn touched(&mut self, row: usize, at: Instant) {
        self.rev = self.rev.saturating_add(1);
        self.widest = None;
        self.primes.edited(row);
        self.signs.moved(row, self.text.lines().len());
        self.draft.window = None;
        (self.found, self.wrote, self.wrote_row) = (None, None, None);
        let latest = *self.draft.since.get_or_insert(at) + LONGEST;
        self.draft.due = Some(latest.min(at + PAUSE));
    }

    pub(crate) fn touched_line(&mut self, row: usize, at: Instant) {
        let window = self.draft.window.take();
        self.touched(row, at);
        self.draft.window = window.map(|range| {
            if range.is_empty() {
                row..row.saturating_add(1)
            } else {
                range.start.min(row)..range.end.max(row.saturating_add(1))
            }
        });
    }

    pub(crate) fn next_ask(&mut self, at: Instant) -> Option<DraftAsk> {
        if self.draft.stopped.is_some() || self.draft.due.is_none_or(|due| due > at) {
            return None;
        }
        self.sync();
        self.save_settled();
        (self.draft.due, self.draft.since) = (None, None);
        self.draft.buffer.next(&self.draft.now)
    }

    /// Reads the host's answer; what comes back is said to the person.
    pub(crate) fn answered(
        &mut self,
        result: Result<DraftResult, String>,
        at: Instant,
    ) -> Option<String> {
        self.sync();
        let draft = &mut self.draft;
        if let Ok(result) = &result {
            draft.place = Some(result.path.clone());
        }
        let ready = draft.buffer.ready();
        let bar = draft.buffer.clash().map(|clash| clash.disk.clone());
        let answered = draft.buffer.answered(result, &draft.now);
        draft.seen = None;
        draft.view_seen = None;
        draft.base_lines = draft.buffer.was().split('\n').map(str::to_owned).collect();
        draft.window = None;
        draft.saving &= !answered.saved && answered.refused.is_none();
        draft.saving &= draft.buffer.clash().is_none();
        if let Some(why) = answered.refused {
            if !ready {
                let older = why.contains("unknown method");
                draft.stopped = Some(if older { OLDER.to_owned() } else { why });
                draft.buffer = Buffer::new();
                return None;
            }
            draft.due = Some(at + RETRY);
            let news = draft.refusal.as_ref() != Some(&why);
            draft.refusal = Some(why.clone());
            return news.then(|| format!("{}: {why}", crate::render::short_path(&self.path)));
        }
        draft.refusal = None;
        // Words typed while the ask was out have waited long enough.
        draft.due = Some(at);
        if answered.kept {
            draft.kept_at = Some(at);
        }
        if let Some(text) = answered.replace {
            self.show(&text);
        }
        let draft = &mut self.draft;
        if draft.buffer.clash().is_none() {
            (draft.hidden, draft.by_yi) = (None, false);
        }
        if answered.saved {
            draft.settling = None;
        }
        let now = draft.buffer.clash().map(|clash| clash.disk.clone());
        if now.is_some() && now != bar {
            draft.last_key = Some(at);
            draft.settling.iter_mut().for_each(|s| s.clashes.look());
        }
        self.sync();
        answered
            .saved
            .then(|| format!("saved {}", crate::render::short_path(&self.path)))
    }

    pub(crate) fn refused(&self) -> bool {
        self.draft.refusal.is_some()
    }

    /// Whether the host has yet to confirm the text on screen or a save of it.
    pub(crate) fn owed(&mut self) -> bool {
        self.sync();
        self.draft.typable() && (self.draft.saving || !self.draft.kept)
    }

    /// Whether the host has the text on screen, or this file has none to give it.
    pub(crate) fn host_holds(&mut self) -> bool {
        self.sync();
        !self.draft.typable() || self.draft.buffer.settled(&self.draft.now)
    }

    pub(crate) fn hurry(&mut self, at: Instant) {
        self.draft.hurry(at);
    }

    /// Asks the host to write the file; an unsettled clash is shown again and nothing is written.
    pub(crate) fn save(&mut self, at: Instant) {
        if let Some(settling) = &mut self.draft.settling {
            // The answers may still be on their way; what is open then is not saved.
            settling.clashes.save();
            self.draft.look(at);
        } else if self.draft.typable() && self.draft.buffer.clash().is_none() {
            self.draft.buffer.save();
            self.draft.saving = true;
            self.draft.hurry(at);
        } else {
            (self.draft.hidden, self.draft.last_key) = (None, Some(at));
        }
    }

    /// A save asked for among the clashes goes out once the host holds every answer.
    fn save_settled(&mut self) {
        let settling = self.draft.settling.as_mut();
        if settling.is_some_and(|settling| settling.clashes.saves())
            && self.draft.buffer.clash().is_none()
        {
            self.draft.buffer.save();
            self.draft.saving = true;
        }
    }

    /// Whether the clash bar took the key.
    pub(crate) fn settle_key(&mut self, key: KeyEvent, at: Instant) -> bool {
        if let Some(settling) = &self.draft.settling {
            let back = settling.writing && key.code == KeyCode::Esc;
            if back {
                self.wrote();
            }
            return back;
        }
        let merging = self.draft.merging().is_some();
        let draft = &mut self.draft;
        let Some(disk) = draft.clash().map(|clash| clash.disk.clone()) else {
            draft.last_key = Some(at);
            return false;
        };
        let mid_word = |last: Instant| at.saturating_duration_since(last) < SETTLE;
        if draft.last_key.is_some_and(mid_word) && key.code != KeyCode::Esc {
            draft.last_key = Some(at);
            return false;
        }
        match key.code {
            KeyCode::Enter => self.open_settling(),
            KeyCode::Char(answer @ ('k' | 'r')) if key.modifiers.is_empty() && !merging => {
                match answer {
                    'k' => draft.buffer.keep_mine(),
                    _ => draft.buffer.take_theirs(&self.text.lines().join("\n")),
                }
                draft.hurry(at);
            }
            KeyCode::Esc => draft.hidden = Some(disk),
            KeyCode::Char(_) | KeyCode::Backspace | KeyCode::Delete | KeyCode::Tab => {}
            _ => return false,
        }
        true
    }

    /// An older text of the file goes into the editor as one more edit, saved by nobody yet; says
    /// what came of it.
    pub(crate) fn put_back(&mut self, text: &str, at: Instant) -> String {
        let (lines, cap) = (text.split('\n').count(), crate::app::MAX_EDITOR_LINES);
        if lines > cap {
            return format!(
                "that version is {lines} lines; one past {cap} lines is not edited here"
            );
        }
        if let Some(why) = self.draft.buffer.settles_first(BACK) {
            return why;
        }
        let back = self.draft.buffer.bring_back();
        if !self.draft.typable() {
            let why = self.draft.why_not().unwrap_or("it has not opened yet");
            return format!("this file only shows here: {why}");
        }
        // Clashes all answered give way to the text that is there now.
        (self.past, self.draft.settling) = (None, None);
        if !back && self.text.lines().join("\n") == text {
            return "the editor already holds that version".to_owned();
        }
        self.show(text);
        self.touched(0, at);
        "that version is in the editor, not saved yet · undo takes it back out".to_owned()
    }

    /// Whether a timeline or the clashes stand where the text does.
    pub(crate) fn covered(&self) -> bool {
        self.past.is_some() || self.draft.text_hidden()
    }

    /// Why nothing changes the text all over at once just now: it is covered, or clashes.
    pub(crate) fn shut(&self) -> Option<String> {
        let first = self.draft.buffer.settles_first("ask again");
        match self.past {
            Some(_) => Some(UNDER_TIMELINE.to_owned()),
            None if self.draft.text_hidden() => first.or(Some(SETTLE_FIRST.to_owned())),
            None => first,
        }
    }

    /// One undo or redo. Past a text's own edits it is the replacement before or after them, so
    /// no number of edits leaves half of one.
    pub(crate) fn step_history(&mut self, undo: bool) -> bool {
        let moved = match undo {
            true => self.text.undo(),
            false => self.text.redo(),
        };
        let [from, to] = &mut self.draft.replaced;
        let (from, to) = if undo { (from, to) } else { (to, from) };
        if let Some(text) = (!moved).then(|| from.pop()).flatten() {
            to.push(std::mem::replace(&mut *self.text, text));
            return true;
        }
        moved
    }

    pub(crate) fn edited(&mut self) {
        let [_, undone] = &mut self.draft.replaced;
        undone.clear();
    }

    /// Puts `text` in place of what is shown as one more edit, so undo still reaches past it.
    pub(crate) fn show(&mut self, text: &str) {
        let now = self.text.lines().join("\n");
        let Splice { at, cut, put } = Splice::between(&now, text);
        let end = at.saturating_add(cut);
        let (from, to) = (place(&now, at), place(&now, end));
        let grown = to.0.saturating_sub(from.0);
        let added = put.matches('\n').count();
        let shifted = |row: usize| row.saturating_sub(grown).saturating_add(added);
        let (row, col) = self.text.cursor();
        let cursor = if (row, col) <= from {
            (row, col)
        } else if row > to.0 {
            (shifted(row), col)
        } else if (row, col) >= to {
            let tail = place(text, at.saturating_add(put.len()));
            (tail.0, tail.1.saturating_add(col.saturating_sub(to.1)))
        } else {
            from
        };
        if now != text {
            self.edited();
            let mut shown = area(text);
            shown.set_yank_text(self.text.yank_text());
            self.text.cancel_selection();
            let [replaced, _] = &mut self.draft.replaced;
            replaced.push(std::mem::replace(&mut *self.text, shown));
            let over = replaced.len().saturating_sub(REPLACED);
            replaced.drain(..over);
        }
        self.jump(cursor.0, cursor.1);
        self.found = None;
        self.last_cursor = self.text.cursor();
        if to.0 < self.scroll_top {
            self.scroll_top = shifted(self.scroll_top);
        }
        self.rev = self.rev.saturating_add(1);
        self.widest = None;
        self.primes.edited(from.0);
        self.signs.moved(from.0, self.text.lines().len());
    }
}

/// The row and column, in characters, of byte `at` of `text`.
pub(crate) fn place(text: &str, at: usize) -> (usize, usize) {
    let head = text.get(..at).unwrap_or(text);
    let col = head.chars().rev().take_while(|c| *c != '\n').count();
    (head.matches('\n').count(), col)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_view::Tabs;
    use ratatui::layout::Rect;
    use yi_tui::colors::{ColorTier, Theme};

    fn opened() -> Tabs {
        opened_as("a.txt", "before\nline")
    }

    fn opened_as(path: &str, text: &str) -> Tabs {
        let now = Instant::now();
        let mut editor = Editor::new(path, text, "/repo".to_owned());
        editor.hurry(now);
        editor.next_ask(now);
        editor.answered(
            Ok(DraftResult {
                text: Some(text.to_owned()),
                ..DraftResult::default()
            }),
            now,
        );
        Tabs::new(editor)
    }

    #[test]
    fn review_marks_are_reused_until_text_changes() {
        let mut tabs = opened();
        tabs.text.insert_str("x");
        tabs.touched(0, Instant::now());
        let theme = Theme::new(ColorTier::TrueColor, true);
        crate::editor_view::view(&mut tabs, Rect::new(0, 0, 80, 20), &theme, false);
        let first = tabs.draft.marks();
        let second = tabs.draft.marks();
        assert_eq!(first, std::slice::from_ref(&(0..1)));
        assert_eq!(
            first.as_ptr(),
            second.as_ptr(),
            "redraw rebuilt unchanged marks"
        );
    }

    #[test]
    fn review_typing_does_not_rebuild_the_host_snapshot() {
        let mut tabs = opened();
        tabs.text.insert_str("x");
        tabs.touched(0, Instant::now());
        let theme = Theme::new(ColorTier::TrueColor, true);
        let (_, rows, _) =
            crate::editor_view::view(&mut tabs, Rect::new(0, 0, 80, 20), &theme, false);
        assert!(rows.iter().any(|row| row.to_string().contains("1▎xbefore")));
        assert_eq!(
            tabs.draft.now, "before\nline",
            "drawing copied the whole edited file"
        );
    }

    /// Dies with a breakpoint drawn over the bar of a line not saved, or the cursor and a press a
    /// column off in a file that has one.
    #[test]
    fn a_breakpoint_and_an_unsaved_line_stand_side_by_side() {
        let mut tabs = opened();
        let plain = tabs.gutter();
        tabs.text.insert_str("é");
        tabs.touched(0, Instant::now());
        tabs.debug = crate::app::FileMarks {
            breakpoints: vec![yi_types::debug::Breakpoint {
                line: 1,
                ..Default::default()
            }],
            stopped: Some(2),
        };
        assert_eq!(tabs.gutter(), plain + 1);
        let theme = Theme::new(ColorTier::TrueColor, true);
        let area = Rect::new(0, 0, 80, 20);
        let (_, rows, _) = crate::editor_view::view(&mut tabs, area, &theme, false);
        let rows: Vec<String> = rows.iter().map(ToString::to_string).collect();
        for row in ["1●▎ébefore", "2▸ line"] {
            assert!(
                rows.iter().any(|drawn| drawn.trim_end() == row),
                "{rows:#?}"
            );
        }
    }

    /// Dies with a margin that loses a test's sign, a breakpoint or the bar to another of them, or
    /// that slides off with a long line.
    #[test]
    fn a_test_a_breakpoint_and_an_unsaved_line_share_the_margin_of_a_long_line() {
        let text = "fn 長い() { let long = 1; }\n";
        let mut tabs = opened_as("src/a.rs", text);
        tabs.draft.place = Some("src/a.rs".to_owned());
        tabs.text.insert_str("#[test] ");
        tabs.touched(0, Instant::now());
        tabs.debug.breakpoints = vec![yi_types::debug::Breakpoint {
            line: 1,
            ..Default::default()
        }];
        tabs.sign(None);
        assert_eq!(tabs.gutter(), "▷ 1●▎".chars().count());
        let theme = Theme::new(ColorTier::TrueColor, true);
        for (slid, wanted) in [(0, "▷ 1●▎#[test] fn 長い()"), (8, "▷ 1●▎fn 長い()")]
        {
            tabs.scroll_left = slid;
            let area = Rect::new(0, 0, 80, 20);
            let (_, rows, _) = crate::editor_view::view(&mut tabs, area, &theme, false);
            let rows: Vec<String> = rows.iter().map(ToString::to_string).collect();
            assert!(rows.iter().any(|row| row.starts_with(wanted)), "{rows:#?}");
        }
    }
}
