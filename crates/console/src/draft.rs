//! One open file's side of its draft on the host: when an ask is due, what is said of the typed
//! text, and the clash the person has yet to settle.

use std::ops::Range;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use yi_types::draft::{
    Buffer, Clash, DraftAsk, DraftResult, Splice, changed_lines, changed_text_lines,
};
use yi_types::steps::{follow, row_after};

use crate::model::{Drawn, Editor, SessionId};
use crate::steps;

/// An edit goes out this long after the last key, and never later than [`LONGEST`] after the first.
const PAUSE: Duration = Duration::from_millis(150);
const LONGEST: Duration = Duration::from_millis(500);
const RETRY: Duration = Duration::from_secs(2);
/// Invariant: a clash reads no key as its answer until it has stood, and no key has come, for this
/// long, so an `r` meant as text never throws the text away.
const SETTLE: Duration = Duration::from_millis(700);
const OLDER: &str = "this Yi server is older and cannot keep edits; restart it to edit";
const LOST: &str = "undo skips some of your edits";

/// The two texts of a clash, shown in place of the file.
#[derive(Default)]
pub(crate) struct Compare {
    pub top: usize,
    pub drawn: Drawn<(u64, u16)>,
}

pub struct Draft {
    pub(crate) id: u64,
    pub(crate) session: Option<SessionId>,
    pub(crate) tried: Vec<SessionId>,
    /// The path as the host spells it, which its notices carry.
    pub(crate) place: Option<String>,
    buffer: Buffer,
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
    pub(crate) compare: Option<Compare>,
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
            stopped: None,
            refusal: None,
            due: None,
            since: None,
            last_key: None,
            by_yi: false,
            hidden: None,
            saving: false,
            compare: None,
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

    fn hurry(&mut self, at: Instant) {
        self.due = Some(at);
    }

    pub(crate) fn why_not(&self) -> Option<&str> {
        self.stopped.as_deref().or_else(|| self.buffer.read_only())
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
        self.buffer
            .clash()
            .filter(|clash| hidden != Some(&clash.disk))
    }

    pub(crate) fn told(&mut self, notice: &yi_types::draft::AcpDraftChanged, at: Instant) {
        if self.buffer.told(notice) {
            self.hurry(at);
        }
    }

    pub(crate) fn lost(&mut self, at: Instant) {
        self.buffer.lost();
        self.hurry(at);
    }

    pub(crate) fn mine(&mut self, undo: &yi_types::edits::FileEdits, at: Instant) {
        self.buffer.mine(undo);
        self.hurry(at);
    }

    pub(crate) fn look(&mut self, at: Instant) {
        self.buffer.look();
        self.hurry(at);
    }

    /// What the pane's title says of the text.
    pub(crate) fn aside(&self, at: Instant) -> String {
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

    /// One undo or redo; whether there was one.
    pub(crate) fn step_history(&mut self, undo: bool) -> bool {
        self.steps.step(&mut self.text, undo)
    }

    pub(crate) fn touched(&mut self, row: usize, at: Instant) {
        self.steps.read(&mut self.text);
        self.rev = self.rev.saturating_add(1);
        self.widest = None;
        self.primes.edited(row);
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
        let disk = |draft: &Draft| draft.clash().map(|clash| clash.disk.clone());
        let bar = disk(draft);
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
        let shown = answered.replace;
        let lost = shown.map_or(0, |text| self.show(&text, answered.own));
        let draft = &mut self.draft;
        if draft.buffer.clash().is_none() {
            (draft.hidden, draft.compare, draft.by_yi) = (None, None, false);
        }
        let now = disk(draft);
        if now.is_some() && now != bar {
            draft.last_key = Some(at);
        }
        self.sync();
        if lost > 0 {
            return Some(LOST.to_owned());
        }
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

    pub(crate) fn hurry(&mut self, at: Instant) {
        self.draft.hurry(at);
    }

    /// Asks the host to write the file; an unsettled clash is shown again and nothing is written.
    pub(crate) fn save(&mut self, at: Instant) {
        if self.draft.typable() && self.draft.buffer.clash().is_none() {
            self.draft.buffer.save();
            self.draft.saving = true;
            self.draft.hurry(at);
        } else {
            (self.draft.hidden, self.draft.last_key) = (None, Some(at));
        }
    }

    /// Whether the clash bar took the key.
    pub(crate) fn settle_key(&mut self, key: KeyEvent, at: Instant) -> bool {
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
        let page = usize::from(self.room.height).saturating_sub(1).max(1);
        let slide = match key.code {
            KeyCode::Up => -1,
            KeyCode::Down => 1,
            KeyCode::PageUp => 0_isize.saturating_sub_unsigned(page),
            KeyCode::PageDown => 0_isize.saturating_add_unsigned(page),
            _ => 0,
        };
        match (key.code, &mut draft.compare) {
            (KeyCode::Enter, Some(_)) => draft.compare = None,
            (KeyCode::Enter, None) => draft.compare = Some(Compare::default()),
            (KeyCode::Char(answer @ ('k' | 'r')), _) if key.modifiers.is_empty() => {
                match answer {
                    'k' => draft.buffer.keep_mine(),
                    _ => draft.buffer.take_theirs(&self.text.lines().join("\n")),
                }
                draft.compare = None;
                draft.hurry(at);
            }
            (KeyCode::Esc, _) => (draft.hidden, draft.compare) = (Some(disk), None),
            (_, Some(compare)) => compare.top = compare.top.saturating_add_signed(slide),
            (KeyCode::Char(_) | KeyCode::Backspace | KeyCode::Delete | KeyCode::Tab, None) => {}
            (_, None) => return false,
        }
        true
    }

    /// The clash as a patch from the file to the typed text; `None` while the file is being read.
    pub(crate) fn clash_patch(&self) -> Option<String> {
        let clash = self.draft.buffer.clash()?;
        let theirs = match (&clash.text, &clash.disk) {
            (Some(text), _) => text.as_str(),
            (None, None) => "",
            (None, Some(_)) => return None,
        };
        Some(patch(&self.path, theirs, &self.text.lines().join("\n")))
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
        let back = self.draft.buffer.bring_back();
        if !self.draft.typable() {
            let why = self.draft.why_not().unwrap_or("it has not opened yet");
            return format!("this file only shows here: {why}");
        }
        self.past = None;
        if !back && self.text.lines().join("\n") == text {
            return "the editor already holds that version".to_owned();
        }
        self.show(text, true);
        self.touched(0, at);
        "that version is in the editor, not saved yet · undo takes it back out".to_owned()
    }

    /// Puts `text` in place of what is shown: as one more edit when it is the person's `own`, else
    /// as none, saying how many of theirs undo can no longer take back.
    fn show(&mut self, text: &str, own: bool) -> usize {
        let now = self.text.lines().join("\n");
        let all = Splice::all_between(&now, text);
        let lines = self.text.lines();
        let cursor = steps::byte(lines, self.text.cursor());
        let picked = self.text.selection_range();
        let (from, to) = picked.unwrap_or((self.text.cursor(), self.text.cursor()));
        let (from, to) = (steps::byte(lines, from), steps::byte(lines, to));
        let (start, end) = follow(&all, from, to);
        self.scroll_top = row_after(&all, &now, text, self.scroll_top);
        self.text.cancel_selection();
        let lost = if own {
            self.steps.put(&mut self.text, text);
            0
        } else {
            self.steps.take_in(&mut self.text, text)
        };
        let ends = if cursor < to {
            [end, start]
        } else {
            [start, end]
        };
        for (at, picks) in ends.into_iter().zip([picked.is_some(), false]) {
            let (row, col) = steps::place(self.text.lines(), at);
            self.jump(row, col);
            if picks {
                self.text.start_selection();
            }
        }
        self.found = None;
        self.last_cursor = self.text.cursor();
        self.rev = self.rev.saturating_add(1);
        self.widest = None;
        let first = all.last().map_or(0, |one| {
            now.get(..one.at).unwrap_or_default().matches('\n').count()
        });
        self.primes.edited(first);
        lost
    }
}

/// A unified patch from `old` to `new`, three lines of each side's own around a change.
fn patch(path: &str, old: &str, new: &str) -> String {
    const AROUND: usize = 3;
    let (old, new) = match (old.strip_suffix('\n'), new.strip_suffix('\n')) {
        (Some(old), Some(new)) => (old, new),
        _ => (old, new),
    };
    let runs = changed_lines(old, new);
    let mut runs = runs.iter().peekable();
    let (mut rows, mut added) = (Vec::new(), Vec::new());
    let mut left = old.split('\n');
    for (at, line) in new.split('\n').enumerate() {
        while runs.next_if(|run| run.end <= at).is_some() {}
        if runs.peek().is_some_and(|run| run.contains(&at)) {
            added.push(('+', line));
            continue;
        }
        rows.extend(
            left.by_ref()
                .take_while(|gone| *gone != line)
                .map(|gone| ('-', gone)),
        );
        rows.append(&mut added);
        rows.push((' ', line));
    }
    rows.extend(left.map(|gone| ('-', gone)));
    rows.append(&mut added);
    let mut near = vec![false; rows.len()];
    for (at, _) in rows
        .iter()
        .enumerate()
        .filter(|(_, (mark, _))| *mark != ' ')
    {
        let around = at.saturating_sub(AROUND)..=at.saturating_add(AROUND);
        around.for_each(|at| near.get_mut(at).into_iter().for_each(|near| *near = true));
    }
    let mut out = format!("--- a/{path}\n+++ b/{path}\n");
    let (mut before, mut after) = (1_usize, 1_usize);
    let paired: Vec<_> = rows.iter().zip(near).collect();
    for hunk in paired.chunk_by(|a, b| a.1 == b.1) {
        let count = |skip: char| hunk.iter().filter(|((mark, _), _)| *mark != skip).count();
        let (olds, news) = (count('+'), count('-'));
        if hunk.first().is_some_and(|(_, near)| *near) {
            out.push_str(&format!("@@ -{before},{olds} +{after},{news} @@\n"));
            for ((mark, line), _) in hunk {
                out.push(*mark);
                out.push_str(line);
                out.push('\n');
            }
        }
        before = before.saturating_add(olds);
        after = after.saturating_add(news);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_view::Tabs;
    use ratatui::layout::Rect;
    use yi_tui::colors::{ColorTier, Theme};

    fn opened() -> Tabs {
        let now = Instant::now();
        let mut editor = Editor::new("a.txt", "before\nline", "/repo".to_owned());
        editor.hurry(now);
        editor.next_ask(now);
        editor.answered(
            Ok(DraftResult {
                text: Some("before\nline".to_owned()),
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

    /// Dies with the lines read, the cursor or the words selected moving off their letters as
    /// another app writes above, beside or between them.
    #[test]
    fn a_change_made_elsewhere_moves_no_letter_on_screen() {
        use tui_textarea::CursorMove;
        let long: String = (0..300).map(|n| format!("line {n} 日本\n")).collect();
        for back in [false, true] {
            let mut file = Editor::new("a.rs", &long, String::new());
            file.text.move_cursor(CursorMove::Jump(120, 5));
            file.text.insert_char('Q');
            let ends = [(120, 5), (122, 9)];
            let [from, to] = if back { [ends[1], ends[0]] } else { ends };
            file.jump(from.0, from.1);
            file.text.start_selection();
            file.jump(to.0, to.1);
            file.scroll_top = 110;
            let marked = |file: &Editor| {
                let picked = file.text.selection_range().map(|(from, to)| {
                    let at = |place| steps::byte(file.text.lines(), place);
                    let text = file.text.lines().join("\n");
                    text.get(at(from)..at(to)).unwrap_or("?").to_owned()
                });
                let top = file.text.lines().get(file.scroll_top).cloned();
                let starts = file.text.selection_range().map(|(from, _)| from);
                (picked, top, starts == Some(file.text.cursor()))
            };
            let was = marked(&file);
            assert_eq!(
                was.0.as_deref(),
                Some("Q120 日本\nline 121 日本\nline 122 ")
            );
            for (old, new) in [
                ("line 0 ", "// one\n// 🦀\nline 0 "),
                ("line 110 ", "over the first row\nline 110 "),
                ("line 3 日本\nline 4 日本\n", ""),
                ("line Q120", "line éQ120"),
                ("line 122 日本", "line 122 é日本"),
                ("line 200 ", ""),
            ] {
                let theirs = file.text.lines().join("\n").replacen(old, new, 1);
                assert_eq!(file.show(&theirs, false), 0);
                assert_eq!(file.text.lines().join("\n"), theirs);
                assert_eq!(marked(&file), was, "{new:?}");
            }
            file.step_history(true);
            assert!(!file.text.lines().join("\n").contains('Q'));
        }
    }
}
