use std::io::Write;
use std::path::Path;
use std::time::{Instant, SystemTime};

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use tui_textarea::{CursorMove, TextArea};
use yi_tui::colors::leaf_name;

use crate::client::Outbound;
use crate::editor_view::Tabs;
use crate::keys::Action;
use crate::layout::PaneId;
use crate::model::{Editor, PaneContent, Primes};

use super::App;

const MAX_EDITOR_BYTES: u64 = 8 * 1024 * 1024;
/// Invariant: the text area's cursor jump takes a u16 row index, so a longer file is refused.
const MAX_EDITOR_LINES: usize = 65_536;
const DISK_POLL: std::time::Duration = std::time::Duration::from_secs(1);

fn mtime_of(path: &str) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

pub(super) fn load(path: &str, workdir: String) -> Result<Editor, String> {
    let size = std::fs::metadata(path)
        .map_err(|error| format!("{path}: {error}"))?
        .len();
    if size > MAX_EDITOR_BYTES {
        return Err(format!(
            "{path}: {} MB is over the 8 MB editor limit",
            size / 1_048_576
        ));
    }
    let source = std::fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))?;
    let lines = source.lines().count();
    if lines > MAX_EDITOR_LINES {
        return Err(format!(
            "{path}: {lines} lines is over the 65,536-line editor limit"
        ));
    }
    let mut text = TextArea::from(source.lines().map(str::to_owned).collect::<Vec<_>>());
    text.set_cursor_line_style(ratatui::style::Style::default());
    Ok(Editor {
        path: path.to_owned(),
        text: Box::new(text),
        dirty: false,
        mtime: mtime_of(path),
        stale: false,
        scroll_top: 0,
        widest: None,
        scroll_left: 0,
        primes: Primes::default(),
        rev: 0,
        drawn: None,
        last_cursor: (0, 0),
        lang: Path::new(path)
            .extension()
            .map(|ext| ext.to_string_lossy().into_owned()),
        // Invariant: a file mixing endings saves with the one most of its lines use.
        crlf: source.matches("\r\n").count().saturating_mul(2) > source.matches('\n').count(),
        final_newline: source.ends_with('\n'),
        workdir,
    })
}

impl Editor {
    fn contents(&self) -> String {
        let eol = if self.crlf { "\r\n" } else { "\n" };
        let mut out = self.text.lines().join(eol);
        if self.final_newline {
            out.push_str(eol);
        }
        out
    }

    fn save(&mut self) -> Result<String, String> {
        const STALE: &str = "file changed on disk · r reloads · k keeps yours";
        if self.stale {
            return Err(STALE.to_owned());
        }
        if mtime_of(&self.path) != self.mtime {
            self.stale = true;
            return Err(STALE.to_owned());
        }
        let fail = |error: std::io::Error| format!("save {}: {error}", leaf_name(&self.path));
        let target = std::fs::canonicalize(&self.path).map_err(fail)?;
        let mut tmp = target.clone().into_os_string();
        tmp.push(".yi-tmp");
        let meta = std::fs::metadata(&target).map_err(fail)?;
        // An empty file has no ending to keep; once typed into, it ends on a newline.
        self.final_newline |= meta.len() == 0 && self.text.lines() != [""];
        let body = self.contents();
        let written = std::fs::File::create(&tmp).and_then(|mut file| {
            file.write_all(body.as_bytes())?;
            file.set_permissions(meta.permissions())?;
            file.sync_all()?;
            std::fs::rename(&tmp, &target)
        });
        if let Err(error) = written {
            let _leftover = std::fs::remove_file(&tmp);
            return Err(fail(error));
        }
        self.dirty = false;
        self.mtime = mtime_of(&self.path);
        Ok(format!("saved {}", leaf_name(&self.path)))
    }

    fn reload(&mut self) -> Result<(), String> {
        let fresh = load(&self.path, self.workdir.clone())?;
        let (row, col) = self.text.cursor();
        self.text = fresh.text;
        self.widest = None;
        self.crlf = fresh.crlf;
        self.final_newline = fresh.final_newline;
        self.text.move_cursor(CursorMove::Jump(
            u16::try_from(row).unwrap_or(u16::MAX),
            u16::try_from(col).unwrap_or(u16::MAX),
        ));
        self.mtime = fresh.mtime;
        self.dirty = false;
        self.stale = false;
        self.primes.clear();
        self.rev = self.rev.saturating_add(1);
        Ok(())
    }

    /// Whether what the panel draws moved: a reload, or a first sight of the file changing.
    fn check_disk(&mut self) -> Result<bool, String> {
        if mtime_of(&self.path) == self.mtime {
            return Ok(false);
        }
        if self.dirty {
            let stale = self.stale;
            self.stale = true;
            return Ok(!stale);
        }
        self.reload()?;
        Ok(true)
    }

    fn key(&mut self, key: KeyEvent) -> Option<String> {
        if self.stale {
            match key.code {
                KeyCode::Char('r') => return self.reload().err().or(Some("reloaded".to_owned())),
                KeyCode::Char('k') => {
                    self.stale = false;
                    self.mtime = mtime_of(&self.path);
                }
                _ => {}
            }
            return None;
        }
        let before = self.text.cursor().0;
        if yi_tui::composer::edit_key(&mut self.text, key) {
            self.dirty = true;
            self.rev = self.rev.saturating_add(1);
            self.widest = None;
            let touched = before.min(self.text.cursor().0);
            self.primes.edited(touched);
        }
        None
    }

    pub(super) fn jump(&mut self, row: usize, col: usize) {
        self.text.move_cursor(CursorMove::Jump(
            u16::try_from(row).unwrap_or(u16::MAX),
            u16::try_from(col).unwrap_or(u16::MAX),
        ));
    }

    pub(super) fn click(&mut self, row: usize, col: usize) {
        if self.text.is_selecting() {
            self.text.cancel_selection();
        }
        self.jump(row, col);
        self.text.start_selection();
    }

    pub(super) fn drag_to(&mut self, row: usize, col: usize) {
        self.jump(row, col);
    }

    /// The drag ends: an empty one leaves no selection, a real one is the copy, and the
    /// selection stays live so a following keystroke still replaces it.
    pub(super) fn release(&mut self) -> Option<String> {
        let ((start_row, start_col), (end_row, end_col)) = self.text.selection_range()?;
        if (start_row, start_col) == (end_row, end_col) {
            self.text.cancel_selection();
            return None;
        }
        let lines = self.text.lines();
        let width = end_col.saturating_sub(start_col);
        if start_row == end_row {
            let line = lines.get(start_row)?;
            return Some(line.chars().skip(start_col).take(width).collect());
        }
        let mut text: String = lines.get(start_row)?.chars().skip(start_col).collect();
        for row in start_row.saturating_add(1)..end_row {
            text.push('\n');
            text.push_str(lines.get(row)?);
        }
        text.push('\n');
        text.extend(lines.get(end_row)?.chars().take(end_col));
        Some(text)
    }
}

impl App {
    /// The showing tab's editor panel: the focused pane when it is one, else the first.
    fn editor_panel(&self) -> Option<PaneId> {
        let tab = self.state.tabs.get(self.state.active_tab)?;
        let is_editor = |id: &PaneId| {
            matches!(
                self.state.panes.get(id).map(|pane| &pane.content),
                Some(PaneContent::Editor(_))
            )
        };
        let focused = tab.layout.focused();
        if is_editor(&focused) {
            return Some(focused);
        }
        tab.layout.pane_ids().into_iter().find(is_editor)
    }

    /// The editor panel a file joins as a tab, which takes the keys.
    fn editor_group(&mut self) -> Option<PaneId> {
        let found = self.editor_panel()?;
        let tab = self.state.tabs.get_mut(self.state.active_tab)?;
        tab.layout.focus_pane(found);
        tab.zoomed = false;
        Some(found)
    }

    pub(super) fn open_editor(&mut self, path: &str, workdir: String) {
        if let Err(error) = self.show_file(path, workdir, None, false) {
            self.dirty = true;
            self.note(&error);
        }
    }

    /// A file the agent points at, its cursor on `line`: in front with the keys, or `quiet`,
    /// a tab that waits, in a split of its own where no editor is open, the keys left alone.
    pub(super) fn show_file(
        &mut self,
        path: &str,
        workdir: String,
        line: Option<usize>,
        quiet: bool,
    ) -> Result<(), String> {
        let row = line.map(|line| line.saturating_sub(1));
        let home = self.state.focused_pane_id();
        let group = if quiet {
            self.editor_panel()
        } else {
            self.editor_group()
        };
        if let Some(tabs) = group.and_then(|id| self.tabs_of(id))
            && let Some(index) = tabs.find(path)
        {
            if !quiet {
                tabs.show(index);
            }
            if let (Some(row), Some(open)) = (row, tabs.files_mut().find(|file| file.path == path))
            {
                open.jump(row, 0);
            }
            self.dirty = true;
            return Ok(());
        }
        let mut file = load(path, workdir)?;
        if let Some(row) = row {
            file.jump(row, 0);
        }
        match group.and_then(|id| self.tabs_of(id)) {
            Some(tabs) if quiet => tabs.open_behind(file),
            Some(tabs) => tabs.open(file),
            None => {
                self.state
                    .split_focused(ratatui::layout::Direction::Horizontal);
                if let Some(pane) = self.state.focused_pane_mut() {
                    pane.content = PaneContent::Editor(Box::new(Tabs::new(file)));
                    pane.scroll_from_bottom = 0;
                }
                let tab = self.state.tabs.get_mut(self.state.active_tab);
                if let (true, Some(home), Some(tab)) = (quiet, home, tab) {
                    tab.layout.focus_pane(home);
                }
            }
        }
        self.dirty = true;
        Ok(())
    }

    pub(super) fn tabs_of(&mut self, pane: PaneId) -> Option<&mut Tabs> {
        match &mut self.state.panes.get_mut(&pane)?.content {
            PaneContent::Editor(tabs) => Some(tabs),
            _ => None,
        }
    }

    pub(super) fn show_tab(&mut self, pane: PaneId, index: usize) {
        self.focus_pane(pane);
        if let Some(tabs) = self.tabs_of(pane) {
            tabs.show(index);
        }
        self.dirty = true;
    }

    /// A tab goes; the last one of a panel takes the panel with it.
    pub(super) fn close_tab(&mut self, outbound: &Outbound, pane: PaneId, index: usize) {
        self.focus_pane(pane);
        if self
            .tabs_of(pane)
            .and_then(|tabs| tabs.take(index))
            .is_none()
        {
            self.apply_action(outbound, Action::ClosePane);
        }
        self.dirty = true;
    }

    pub(super) fn file_tab(&mut self, delta: isize) {
        if let Some(PaneContent::Editor(tabs)) =
            self.state.focused_pane_mut().map(|pane| &mut pane.content)
        {
            tabs.step(delta);
        }
    }

    /// ⌥x on an editor with other tabs closes the showing tab; the pane goes with the last one.
    pub(super) fn close_tab_or_pane(&mut self) -> Option<crate::model::Pane> {
        self.note_closed_side();
        if let Some(PaneContent::Editor(tabs)) =
            self.state.focused_pane_mut().map(|pane| &mut pane.content)
            && tabs.take(tabs.shown_index()).is_some()
        {
            return Some(crate::model::Pane::empty_session());
        }
        self.state.close_focused_pane()
    }

    pub(super) fn editor_mut(&mut self) -> Option<&mut Editor> {
        match &mut self.state.focused_pane_mut()?.content {
            PaneContent::Editor(editor) => Some(editor),
            _ => None,
        }
    }

    pub(super) fn on_editor(&self) -> bool {
        self.state
            .focused_pane_id()
            .and_then(|id| self.state.panes.get(&id))
            .is_some_and(|pane| matches!(pane.content, PaneContent::Editor(_)))
    }

    pub(super) fn editor_key(&mut self, key: KeyEvent) {
        if let Some(note) = self.editor_mut().and_then(|editor| editor.key(key)) {
            self.note(&note);
        }
        self.dirty = true;
    }

    pub(super) fn editor_action(&mut self, action: Action) -> bool {
        let Some(editor) = self.editor_mut() else {
            return false;
        };
        let note = match action {
            Action::Save => Some(editor.save().unwrap_or_else(|error| error)),
            Action::Undo => (!editor.text.undo()).then(|| "nothing to undo".to_owned()),
            Action::Redo => (!editor.text.redo()).then(|| "nothing to redo".to_owned()),
            _ => return false,
        };
        if matches!(action, Action::Undo | Action::Redo) {
            editor.widest = None;
            editor.primes.clear();
            if note.is_none() {
                editor.rev = editor.rev.saturating_add(1);
                editor.dirty = true;
            }
        }
        if let Some(note) = note {
            self.note(&note);
        }
        self.dirty = true;
        true
    }

    pub(super) fn find_in_editor(&mut self, pattern: &str) {
        let Some(editor) = self.editor_mut() else {
            return self.note("no editor pane is focused");
        };
        let (row, col) = editor.text.cursor();
        let lines = editor.text.lines();
        let rows = lines.iter().enumerate();
        let after = rows.clone().skip(row).map(|(index, line)| {
            let from = if index == row {
                col.saturating_add(1)
            } else {
                0
            };
            (index, line, from)
        });
        let wrapped = rows
            .take(row.saturating_add(1))
            .map(|(i, line)| (i, line, 0));
        let hit = after.chain(wrapped).find_map(|(index, line, from)| {
            let skip: usize = line.chars().take(from).map(char::len_utf8).sum();
            let at = skip.checked_add(line.get(skip..)?.find(pattern)?)?;
            Some((index, line.get(..at)?.chars().count()))
        });
        let outcome = match hit {
            Some((line, column)) if !pattern.is_empty() => {
                editor.jump(line, column);
                None
            }
            _ => Some(format!("{pattern}: no match")),
        };
        if let Some(note) = outcome {
            self.note(&note);
        }
        self.dirty = true;
    }

    pub(super) fn check_editors(&mut self, now: Instant) {
        if now < self.next_disk_check {
            return;
        }
        self.next_disk_check = now + DISK_POLL;
        self.editors_touched(None);
    }

    pub(super) fn editors_touched(&mut self, path: Option<&str>) {
        let mut notes = Vec::new();
        let mut moved = false;
        for pane in self.state.panes.values_mut() {
            if let PaneContent::Editor(tabs) = &mut pane.content {
                for editor in tabs.files_mut() {
                    if path.is_none_or(|path| path == editor.path) {
                        match editor.check_disk() {
                            Ok(changed) => moved = moved || changed,
                            Err(error) => notes.push(error),
                        }
                    }
                }
            }
        }
        if moved || !notes.is_empty() {
            self.dirty = true;
        }
        for note in notes {
            self.note(&note);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(rows: usize) -> Editor {
        let text: Vec<String> = (0..rows)
            .map(|i| format!("let value_{i} = compute({i});"))
            .collect();
        let mut area = TextArea::from(text);
        area.set_cursor_line_style(ratatui::style::Style::default());
        Editor {
            path: "/repo/a.rs".to_owned(),
            text: Box::new(area),
            dirty: false,
            mtime: None,
            stale: false,
            scroll_top: 0,
            scroll_left: 0,
            widest: None,
            lang: Some("rs".to_owned()),
            primes: Primes::default(),
            rev: 0,
            drawn: None,
            last_cursor: (0, 0),
            crlf: false,
            final_newline: true,
            workdir: "/repo".to_owned(),
        }
    }

    fn showing(
        app: &mut App,
        rows: usize,
        cursor: usize,
        scroll_top: usize,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let id = app.state.focused_pane_id().ok_or("a pane")?;
        let mut editor = file(rows);
        editor.scroll_top = scroll_top;
        editor.jump(cursor, 0);
        editor.primed_lang().ok_or("a primed state")?;
        if let Some(pane) = app.state.panes.get_mut(&id) {
            pane.content = PaneContent::Editor(Box::new(Tabs::new(editor)));
        }
        Ok(())
    }

    fn editor_of(app: &mut App) -> Result<&mut Editor, Box<dyn std::error::Error>> {
        let id = app.state.focused_pane_id().ok_or("a pane")?;
        match app.state.panes.get_mut(&id).map(|pane| &mut pane.content) {
            Some(PaneContent::Editor(tabs)) => Ok(tabs),
            _ => Err("an editor pane".into()),
        }
    }

    fn seek(editor: &mut Editor, row: usize) -> Result<usize, Box<dyn std::error::Error>> {
        let before = editor.primes.parsed();
        editor
            .primes
            .seek(editor.text.lines(), row, || {
                yi_tui::highlight::lang_for("rs")
            })
            .ok_or("a state at the row")?;
        Ok(editor.primes.parsed().saturating_sub(before))
    }

    /// Dies with an edit above the view re-parsing the file from its first row: the single state
    /// this replaced paid the whole prefix, 1,978 ms at 20,000 rows, on the next draw.
    #[test]
    fn an_edit_keeps_the_checkpoints_below_it_and_drops_the_ones_above()
    -> Result<(), Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        showing(&mut app, 1000, 300, 700)?;
        app.editor_key(KeyEvent::from(KeyCode::Char('x')));
        let editor = editor_of(&mut app)?;
        assert!(editor.rev > 0, "a keystroke left the rows key where it was");
        let kept = seek(editor, 290)?;
        assert!(
            kept <= crate::primes::STRIDE,
            "an edit above the view cost {kept} rows below it, over the stride"
        );
        let dropped = seek(editor, 500)?;
        assert!(
            dropped > crate::primes::STRIDE,
            "an edit at row 300 kept a checkpoint above it: {dropped} rows replayed"
        );
        Ok(())
    }

    /// Dies with a panel repainting on a poll that found nothing, once a second, forever, or
    /// with a reload landing in the buffer without a repaint.
    #[test]
    fn a_poll_that_finds_no_change_reports_nothing() -> Result<(), Box<dyn std::error::Error>> {
        let path = std::env::temp_dir().join(format!("yi-console-quiet-{}.rs", std::process::id()));
        std::fs::write(&path, "let a = 1;\n")?;
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        let id = app.state.focused_pane_id().ok_or("a pane")?;
        let seen = path.to_str().ok_or("a utf8 path")?;
        let editor = load(seen, "/repo".to_owned())?;
        if let Some(pane) = app.state.panes.get_mut(&id) {
            pane.content = PaneContent::Editor(Box::new(Tabs::new(editor)));
        }
        app.dirty = false;
        app.editors_touched(None);
        assert!(!app.dirty, "a poll found no change and repainted anyway");
        std::fs::write(&path, "let a = 2;\n")?;
        app.editors_touched(None);
        assert!(app.dirty, "a poll reloaded the file and did not repaint");
        assert!(
            editor_of(&mut app)?
                .text
                .lines()
                .iter()
                .any(|line| line.contains("let a = 2;")),
            "the rewritten file was never loaded back into the panel"
        );
        let _ = std::fs::remove_file(&path);
        Ok(())
    }

    /// Dies with a keystroke re-highlighting the whole window, or with a window never redrawn
    /// after the text moved: a frame reuses the rows it drew until something they depend on moves.
    #[test]
    fn a_frame_reuses_its_rows_until_the_text_moves() -> Result<(), Box<dyn std::error::Error>> {
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new("/repo".to_owned(), theme);
        showing(&mut app, 40, 0, 0)?;
        let id = app.state.focused_pane_id().ok_or("a pane")?;
        let tabs = app.tabs_of(id).ok_or("an editor pane")?;
        let area = ratatui::layout::Rect::new(0, 0, 80, 20);
        crate::editor_view::view(tabs, area, &theme);
        let (key, palette, _) = tabs.drawn.take().ok_or("a cache")?;
        tabs.drawn = Some((key, palette, vec![ratatui::text::Line::from("sentinel")]));
        let (_, reused, _) = crate::editor_view::view(tabs, area, &theme);
        assert_eq!(
            reused.get(1).map(ToString::to_string).as_deref(),
            Some("sentinel"),
            "a frame with nothing moved re-highlighted its window"
        );
        tabs.rev = tabs.rev.saturating_add(1);
        let (_, fresh, _) = crate::editor_view::view(tabs, area, &theme);
        assert_ne!(
            fresh.get(1).map(ToString::to_string).as_deref(),
            Some("sentinel"),
            "a frame after an edit kept the rows drawn from the text before it"
        );
        Ok(())
    }
}
