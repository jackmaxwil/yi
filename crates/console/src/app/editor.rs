use std::path::Path;
use std::time::Instant;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tui_textarea::CursorMove;
use yi_types::draft::draft_file;

use crate::client::Outbound;
use crate::editor_view::Tabs;
use crate::keys::Action;
use crate::layout::PaneId;
use crate::model::{Editor, PaneContent};

use super::App;

const MAX_EDITOR_BYTES: u64 = 8 * 1024 * 1024;
/// Invariant: the text area's cursor jump takes a u16 row index, so a longer file is refused.
pub(crate) const MAX_EDITOR_LINES: usize = 65_536;

/// The file as the host will read it: `\r\n` ends drop only when every line has one, and bytes that
/// are not UTF-8 are shown replaced, since the host lets nobody edit such a file.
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
    let bytes = std::fs::read(path).map_err(|error| format!("{path}: {error}"))?;
    let mut source = String::from_utf8_lossy(&bytes).into_owned();
    let lines = source.lines().count();
    if lines > MAX_EDITOR_LINES {
        return Err(format!(
            "{path}: {lines} lines is over the 65,536-line editor limit"
        ));
    }
    if source.matches("\r\n").count() == source.matches('\n').count() {
        source = source.replace("\r\n", "\n");
    }
    Ok(Editor::new(path, &source, workdir))
}

/// Whether the file is gone and the host still holds words typed into it, which it will show.
fn kept(path: &str) -> bool {
    let path = Path::new(path);
    let gone = path.symlink_metadata().is_err();
    // Its folder may be gone with it: the host names it by the nearest one still there.
    let real = path.ancestors().skip(1).find_map(|at| {
        let rest = path.strip_prefix(at).ok()?;
        Some(at.canonicalize().ok()?.join(rest))
    });
    let at = real.zip(std::env::var_os("HOME"));
    let at = at.map(|(file, home)| draft_file(Path::new(&home), &file));
    gone && at.is_some_and(|at| at.is_file())
}

/// How a file comes on screen.
#[derive(Debug, Clone, Default)]
pub(super) struct Show {
    /// A tab that waits, the keys left alone.
    pub quiet: bool,
    /// The person did not ask for it, so a timeline that is open stays.
    pub stay: bool,
    /// The file is known to be gone and opens empty, for its timeline.
    pub gone: bool,
    /// The session that asked for it, where that is not the one in use.
    pub session: Option<crate::model::SessionId>,
}

fn moves(code: KeyCode) -> bool {
    use KeyCode::{Down, End, Home, Left, PageDown, PageUp, Right, Up};
    matches!(
        code,
        Up | Down | Left | Right | Home | End | PageUp | PageDown
    )
}

impl Editor {
    fn key(&mut self, key: KeyEvent, at: Instant) {
        if self.draft.typable() && self.settle_key(key, at) {
            return;
        }
        if self.draft.text_hidden() {
            return;
        }
        let before = self.text.cursor();
        if !self.draft.typable() && !moves(key.code) {
            return;
        }
        // Invariant: a mixed file's `\r` stays at its line's end, so nothing is typed after it.
        let line = self.text.lines().get(before.0);
        if !moves(key.code)
            && before.1 > 0
            && line.is_some_and(|line| line.ends_with('\r') && line.chars().count() == before.1)
        {
            self.text.move_cursor(CursorMove::Back);
        }
        let redo = key.code == KeyCode::Char('r') && key.modifiers == KeyModifiers::CONTROL;
        let step = if redo {
            Some(false)
        } else {
            yi_tui::composer::history_key(&key)
        };
        let edited = match step {
            Some(undo) => self.step_history(undo),
            None => yi_tui::composer::edit_key(&mut self.text, key),
        };
        if edited && !moves(key.code) {
            // An undo by its key may change rows above where it leaves the cursor.
            let plain = (key.modifiers - KeyModifiers::SHIFT).is_empty();
            let row = if plain {
                before.0.min(self.text.cursor().0)
            } else {
                0
            };
            self.touched(row, at);
        }
    }

    /// A terminal sends a paste's line ends as `\r`, which the text area would drop.
    fn paste(&mut self, text: &str, at: Instant) {
        let lines = text.replace("\r\n", "\n").replace('\r', "\n");
        if self.draft.text_hidden() {
            return;
        }
        let range = self.text.selection_range();
        let row = range.map_or(self.text.cursor().0, |(from, _)| from.0);
        if self.draft.typable() && self.text.insert_str(lines) {
            self.touched(row, at);
        }
    }

    pub(crate) fn jump(&mut self, row: usize, col: usize) {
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

    /// Whether the focused pane is a file, which takes the paste.
    pub(super) fn editor_paste(&mut self, text: &str) -> bool {
        let Some(PaneContent::Editor(tabs)) =
            (self.state.focused_pane_mut()).map(|pane| &mut pane.content)
        else {
            return false;
        };
        tabs.paste(text, Instant::now());
        self.dirty = true;
        true
    }

    pub(super) fn open_editor(&mut self, path: &str, workdir: String) {
        if let Err(error) = self.show_file(path, workdir, None, Show::default()) {
            self.dirty = true;
            self.note(&error);
        }
    }

    /// A file of a merge: this folder may hold none of that name, so then it opens empty.
    pub(super) fn open_merging(&mut self, path: &str, workdir: String) {
        let shown = self.show_file(path, workdir.clone(), None, Show::default());
        if shown.is_err() {
            let gone = Show {
                gone: true,
                ..Show::default()
            };
            let _an_empty_one_opens = self.show_file(path, workdir, None, gone);
        }
    }

    /// A file the agent points at, its cursor on `line`: in front with the keys, or `quiet`,
    /// a tab that waits, in a split of its own where no editor is open, the keys left alone.
    pub(super) fn show_file(
        &mut self,
        path: &str,
        workdir: String,
        line: Option<usize>,
        Show {
            quiet,
            stay,
            gone,
            session,
        }: Show,
    ) -> Result<(), String> {
        if !quiet {
            self.state.zone = crate::model::Zone::Panes;
        }
        let row = line.map(|line| line.saturating_sub(1));
        let home = self.state.focused_pane_id();
        // Read before the editor takes the keys: two chats in one folder both hold the file.
        let from = session.or_else(|| self.session_here());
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
            let mut open = tabs.files_mut().find(|file| file.is(path));
            if let (Some(row), Some(open)) = (row, &mut open) {
                open.jump(row, 0);
                // The person went to a line, and a timeline stands where the text would.
                open.past = open.past.take().filter(|_| quiet || stay);
            }
            // The one shown here: the file may be open in another tab of the workspace too.
            let id = open.map(|open| open.draft.id);
            if let (Some(id), Some(from)) = (id, from) {
                self.move_draft(id, &from);
            }
            self.dirty = true;
            return Ok(());
        }
        let mut file = match self.reopened(path) {
            Some(file) => file,
            None if gone || kept(path) => Editor::new(path, "", workdir),
            None => load(path, workdir)?,
        };
        self.home_draft(&mut file, from);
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
        match self.tabs_of(pane).and_then(|tabs| tabs.take(index)) {
            Some(file) => self.set_file_aside(file),
            None => self.apply_action(outbound, Action::ClosePane),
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
            && let Some(file) = tabs.take(tabs.shown_index())
        {
            self.set_file_aside(file);
            return Some(crate::model::Pane::empty_session());
        }
        let mut pane = self.state.close_focused_pane()?;
        let empty = crate::model::Pane::empty_session().content;
        if matches!(pane.content, PaneContent::Editor(_)) {
            self.set_aside(std::mem::replace(&mut pane.content, empty));
        }
        Some(pane)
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
        if self.past_key(key) {
            return;
        }
        if key.code == KeyCode::Char('s') && key.modifiers == KeyModifiers::CONTROL {
            self.editor_action(Action::Save);
        } else if self.code_key(&key, Instant::now()) {
        } else if let Some(editor) = self.editor_mut() {
            if editor.draft.text_hidden() {
                let asked = editor.settling_key(key);
                self.settle_asked(asked);
            } else {
                editor.key(key, Instant::now());
            }
        }
        self.dirty = true;
    }

    pub(super) fn editor_action(&mut self, action: Action) -> bool {
        let Some(editor) = self.editor_mut() else {
            return false;
        };
        let now = Instant::now();
        let moved = match action {
            Action::Save => {
                editor.save(now);
                self.dirty = true;
                return true;
            }
            Action::Undo | Action::Redo
                if !editor.draft.typable() || editor.draft.text_hidden() =>
            {
                return true;
            }
            Action::Undo => editor.step_history(true),
            Action::Redo => editor.step_history(false),
            _ => return false,
        };
        let note = (!moved).then_some(match action {
            Action::Undo => "nothing to undo",
            _ => "nothing to redo",
        });
        if moved {
            // An undo may change rows above where it leaves the cursor.
            editor.touched(0, now);
        }
        if let Some(note) = note {
            self.note(note);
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
                let hits = |line: &String| line.matches(pattern).count();
                let above: usize = lines.iter().take(line).map(hits).sum();
                let row = lines.get(line).map_or("", String::as_str);
                let left: String = row.chars().take(column).collect();
                let at = above
                    .saturating_add(left.matches(pattern).count())
                    .saturating_add(1);
                let total: usize = lines.iter().map(hits).sum();
                editor.found = Some((pattern.to_owned(), format!("{at} of {total}")));
                editor.jump(line, column);
                None
            }
            _ => {
                editor.found = None;
                Some(format!("{pattern}: no match"))
            }
        };
        if let Some(note) = outcome {
            self.note(&note);
        }
        self.dirty = true;
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn file(rows: usize) -> Editor {
        let text: Vec<String> = (0..rows)
            .map(|i| format!("let value_{i} = compute({i});"))
            .collect();
        Editor::new("/repo/a.rs", &text.join("\n"), "/repo".to_owned())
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
        let editor = editor_of(&mut app)?;
        let now = Instant::now();
        editor.hurry(now);
        editor.next_ask(now).ok_or("an open ask")?;
        let text = Some(editor.text.lines().join("\n"));
        let opened = yi_types::draft::DraftResult {
            text,
            ..Default::default()
        };
        editor.answered(Ok(opened), now);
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
        crate::editor_view::view(tabs, area, &theme, false);
        let (key, palette, _) = tabs.drawn.take().ok_or("a cache")?;
        tabs.drawn = Some((key, palette, vec![ratatui::text::Line::from("sentinel")]));
        let (_, reused, _) = crate::editor_view::view(tabs, area, &theme, false);
        assert_eq!(
            reused.get(1).map(ToString::to_string).as_deref(),
            Some("sentinel"),
            "a frame with nothing moved re-highlighted its window"
        );
        tabs.rev = tabs.rev.saturating_add(1);
        let (_, fresh, _) = crate::editor_view::view(tabs, area, &theme, false);
        assert_ne!(
            fresh.get(1).map(ToString::to_string).as_deref(),
            Some("sentinel"),
            "a frame after an edit kept the rows drawn from the text before it"
        );
        Ok(())
    }

    /// Two chats side by side, `s-a` in `dir` and `s-b` in `lane` of it, and their panes.
    pub(in crate::app) fn two_chats(
        dir: &Path,
        lane: &str,
    ) -> Result<(App, [PaneId; 2]), Box<dyn std::error::Error>> {
        use crate::model::{SessionId, SessionRow, SessionStatus};
        let theme = yi_tui::colors::Theme::new(yi_tui::colors::ColorTier::TrueColor, true);
        let mut app = App::new(dir.display().to_string(), theme);
        app.state.link = crate::model::Link::Connected;
        app.state
            .split_focused(ratatui::layout::Direction::Horizontal);
        let panes: Vec<PaneId> = app.state.panes.keys().copied().collect();
        let panes: [PaneId; 2] = panes.try_into().map_err(|_| "two panes")?;
        for (pane, (id, root)) in panes
            .iter()
            .zip([("s-a", dir.to_path_buf()), ("s-b", dir.join(lane))])
        {
            let id = SessionId(id.to_owned());
            app.state.upsert_row(SessionRow {
                id: id.clone(),
                root: root.display().to_string(),
                status: SessionStatus::Idle,
                attached: false,
                name: None,
                created_ms: 0,
                last_ms: 0,
                pinned: None,
            });
            app.state.panes.get_mut(pane).ok_or("a pane")?.content = PaneContent::Session {
                session: Some(id),
                chat: None,
            };
        }
        Ok((app, panes))
    }

    /// Dies with the second file opened from a chat asked about through another chat whose folder
    /// holds it too, so its Changes and its edits are that chat's.
    #[test]
    fn a_file_is_asked_about_through_the_chat_it_was_opened_from()
    -> Result<(), Box<dyn std::error::Error>> {
        for lane in ["", "lané"] {
            let tag = format!("yi-console-asks-{lane}-{}", std::process::id());
            let dir = std::env::temp_dir().join(tag);
            std::fs::create_dir_all(dir.join(lane))?;
            let (mut app, [_, chat]) = two_chats(&dir, lane)?;
            let (outbound, sent) = Outbound::capture();
            // The last is opened from the file before it and not from the chat.
            for (file, from_chat) in [("a.rs", true), ("é.rs", true), ("c.rs", false)] {
                let path = dir.join(lane).join(file);
                std::fs::write(&path, "let é = 1;\n")?;
                if from_chat {
                    app.focus_pane(chat);
                }
                app.open_editor(&path.display().to_string(), String::new());
                app.send_drafts(&outbound, Instant::now());
            }
            // It stays the chat's it was opened from though another's folder is nearer to it, until
            // that chat refuses.
            let near = dir.join(lane).join("é.rs").display().to_string();
            let first = crate::model::SessionId("s-a".to_owned());
            let own = app.draft_session(&near, &[], Some(&first));
            assert_eq!(own.as_ref(), Some(&first), "lane: {lane:?}");
            let next = app.draft_session(&near, &[first], None);
            assert_eq!(next.map(|id| id.0).as_deref(), Some("s-b"));
            std::fs::remove_dir_all(&dir)?;
            let asks: Vec<serde_json::Value> = sent
                .try_iter()
                .filter_map(|line| serde_json::from_str(&line).ok())
                .collect();
            let through = asks.iter().map(|ask| &ask["params"]["sessionId"]);
            let through: Vec<_> = through.filter_map(|id| id.as_str()).collect();
            assert_eq!(through, ["s-b"; 3], "lane: {lane:?}");
        }
        Ok(())
    }

    /// Dies with a file opened again from the second chat still the first one's, so its Changes
    /// are not the ones just read, and with words not sent or not saved taken from the chat that
    /// keeps them.
    #[test]
    fn a_file_opened_again_from_another_chat_is_that_ones() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = std::env::temp_dir().join(format!("yi-console-again-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("é.rs");
        std::fs::write(&path, "let é = 1;\n")?;
        let (mut app, [first, second]) = two_chats(&dir, "")?;
        let (outbound, sent) = Outbound::capture();
        let mut through = Vec::new();
        let steps = [(first, ""), (second, "x"), (first, "held"), (first, "")];
        for (chat, then) in steps {
            app.focus_pane(chat);
            app.open_editor(&path.display().to_string(), String::new());
            let file = editor_of(&mut app)?;
            let id = file.draft.id;
            through.push(file.draft.session.clone().map(|id| id.0));
            if then == "held" {
                file.hurry(Instant::now());
            }
            app.send_drafts(&outbound, Instant::now());
            let (text, was) = match then {
                "held" => ("xlet é = 1;\n", Some("let é = 1;\n".to_owned())),
                _ => ("let é = 1;\n", None),
            };
            let held = yi_types::draft::DraftResult {
                text: Some(text.to_owned()),
                dirty: was.is_some(),
                was,
                ..Default::default()
            };
            app.draft_answered(id, &serde_json::json!({"result": held}));
            if then == "x" {
                app.editor_key(KeyEvent::from(KeyCode::Char('x')));
            }
            if then == "held" {
                let file = editor_of(&mut app)?;
                assert!(!file.owed() && file.draft.dirty, "kept and not saved");
            }
        }
        std::fs::remove_dir_all(&dir)?;
        let through: Vec<_> = through.into_iter().flatten().collect();
        assert_eq!(through, ["s-a", "s-b", "s-b", "s-b"]);
        let asks: Vec<serde_json::Value> = sent
            .try_iter()
            .filter_map(|line| serde_json::from_str(&line).ok())
            .collect();
        let asked: Vec<_> = asks.iter().map(|ask| &ask["params"]["sessionId"]).collect();
        assert_eq!(
            asked,
            ["s-a", "s-b", "s-b"],
            "the chat it moved to is asked"
        );
        Ok(())
    }

    /// Dies with the copy of a file in another tab moved for the one that was shown, with that one
    /// waiting for the chat before, or with a late error of that chat sending the file back to it.
    #[test]
    fn the_copy_shown_is_the_one_that_moves_and_it_stays() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = std::env::temp_dir().join(format!("yi-console-copy-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("é.rs");
        std::fs::write(&path, "let é = 1;\n")?;
        let (mut app, _) = two_chats(&dir, "")?;
        let (outbound, sent) = Outbound::capture();
        let mut through = Vec::new();
        for (tab, chat) in [(0, "s-a"), (1, "s-b"), (1, "s-a")] {
            if tab == app.state.tabs.len() {
                app.state.new_tab();
            }
            let from = Show {
                session: Some(crate::model::SessionId(chat.to_owned())),
                ..Show::default()
            };
            app.show_file(&path.display().to_string(), String::new(), None, from)?;
            app.send_drafts(&outbound, Instant::now());
            through = (app.editors().map(|file| file.draft.session.clone()))
                .map(|id| id.map(|id| id.0).unwrap_or_default())
                .collect();
        }
        std::fs::remove_dir_all(&dir)?;
        assert_eq!(through, ["s-a", "s-a"]);
        let asks: Vec<serde_json::Value> = sent
            .try_iter()
            .filter_map(|line| serde_json::from_str(&line).ok())
            .collect();
        let asked: Vec<_> = asks.iter().map(|ask| &ask["params"]["sessionId"]).collect();
        assert_eq!(asked, ["s-a", "s-b", "s-a"], "asked again at once");
        let late = asks
            .iter()
            .find(|ask| ask["params"]["sessionId"] == "s-b")
            .ok_or("s-b was asked")?;
        let error = serde_json::json!({"id": late["id"], "error": {"code": 1, "message": "gone"}});
        app.reduce_response(&outbound, &error);
        let now = editor_of(&mut app)?.draft.session.clone();
        assert_eq!(now.map(|id| id.0).as_deref(), Some("s-a"));
        Ok(())
    }
}
