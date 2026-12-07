use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::widgets::Widget;
use tui_textarea::{CursorMove, TextArea};
use unicode_width::UnicodeWidthChar;

use crate::transcript::show_controls;

struct HistorySearch {
    original: String,
    query: String,
    match_cursor: Option<usize>,
}

pub struct Composer {
    pub textarea: TextArea<'static>,
    pastes: BTreeMap<u32, String>,
    paste_counter: u32,
    images: BTreeMap<u32, crate::clipboard::ClipImage>,
    pub(crate) history: Vec<String>,
    pub(crate) history_index: Option<usize>,
    pub(crate) draft: Option<String>,
    search: Option<HistorySearch>,
    wrap_width: usize,
    top: usize,
    assist: crate::assist::Assist,
    recalled: bool,
    group: Option<Group>,
    foot: Option<ratatui::text::Line<'static>>,
    foot_at: std::cell::Cell<Option<(u16, u16)>>,
    pub(crate) rewrite: crate::rewrite::Rewrite,
    pub(crate) suggest: crate::suggest::Suggest,
}

/// A replacement's textarea steps, whether undo or redo takes them next, the lines they left
/// and the cursor to put back: one step while the box still holds those lines.
struct Group {
    steps: usize,
    undo: bool,
    lines: Vec<String>,
    cursor: (usize, usize),
}

impl Default for Composer {
    fn default() -> Self {
        let mut textarea = TextArea::default();
        textarea.set_cursor_line_style(ratatui::style::Style::default());
        Self {
            textarea,
            pastes: BTreeMap::new(),
            paste_counter: 0,
            images: BTreeMap::new(),
            history: Vec::new(),
            history_index: None,
            draft: None,
            search: None,
            wrap_width: 80,
            top: 0,
            assist: crate::assist::Assist::default(),
            recalled: false,
            group: None,
            foot: None,
            foot_at: std::cell::Cell::new(None),
            rewrite: crate::rewrite::Rewrite::default(),
            suggest: crate::suggest::Suggest::default(),
        }
    }
}

/// Invariant: a paste reaches the model as typed, tabs and escapes included, so only line
/// endings change here; the box draws the rest through [`show_controls`].
pub fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

const MARKER_LINES: usize = 10;
const MARKER_CHARS: usize = 1000;

impl Composer {
    pub fn text(&self) -> String {
        self.textarea.lines().join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.textarea.lines().iter().all(|l| l.trim().is_empty())
    }

    pub fn set_text(&mut self, text: &str) {
        self.textarea = TextArea::from(text.lines().map(str::to_owned).collect::<Vec<_>>());
        self.textarea
            .set_cursor_line_style(ratatui::style::Style::default());
        self.textarea.move_cursor(tui_textarea::CursorMove::Bottom);
        self.textarea.move_cursor(tui_textarea::CursorMove::End);
        self.recalled = true;
    }

    /// Re-styled per draw so theme and running state stay current; a reverse-i-search title
    /// takes the top border over `title`.
    pub fn set_frame(
        &mut self,
        border: ratatui::style::Style,
        placeholder: ratatui::style::Style,
        cursor: ratatui::style::Style,
        title: Option<ratatui::text::Line<'static>>,
    ) {
        use ratatui::widgets::{Block, BorderType, Borders};
        self.textarea.set_placeholder_style(placeholder);
        self.textarea.set_cursor_style(cursor);
        self.assist
            .set_styles(self.assist.typo_style(), placeholder);
        let mut block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(border);
        if let Some(title) = self.search_title().map(Into::into).or(title) {
            block = block.title(title);
        }
        if let Some(foot) = self.foot.clone() {
            block = block.title_bottom(foot);
        }
        self.textarea.set_block(block);
    }

    pub(crate) fn set_foot(&mut self, foot: Option<ratatui::text::Line<'static>>) {
        self.foot = foot;
    }

    pub fn set_typo_style(&mut self, style: ratatui::style::Style) {
        self.assist.set_styles(style, self.assist.dim_style());
    }

    pub fn set_assist(&mut self, assist: crate::assist::Assist) {
        self.assist = assist;
    }

    pub fn sync_assist(&mut self, cwd: &str) {
        let (row, col) = self.textarea.cursor();
        let text = self.text();
        let typed = !std::mem::take(&mut self.recalled);
        let at = crate::assist::At {
            text: &text,
            row,
            col,
            cwd,
            typed,
        };
        self.assist.sync(&at);
    }

    pub(crate) fn assist_open(&self) -> bool {
        self.assist.open()
    }

    pub(crate) fn assist_lines(&self, width: usize) -> Option<Vec<ratatui::text::Line<'static>>> {
        self.assist.lines(width)
    }

    pub(crate) fn assist_selected_line(&self) -> usize {
        self.assist.selected_line()
    }

    pub(crate) fn dismiss_assist(&mut self) -> bool {
        self.assist.dismiss()
    }

    pub(crate) fn move_assist(&mut self, down: bool) -> bool {
        self.assist.move_sel(down)
    }

    pub(crate) fn enter_assist(&mut self) -> Option<bool> {
        let (row, _) = self.textarea.cursor();
        let line = self.line_at(row);
        let (act, submit) = self.assist.enter(&line);
        self.apply(act, row).then_some(submit)
    }

    pub(crate) fn autocorrect_after_space(&mut self) {
        let (row, col) = self.textarea.cursor();
        let word_end = col.saturating_sub(1);
        if let Some((start, end, fixed)) = self.assist.correction(&self.line_at(row), word_end) {
            self.splice(row, start, end, &fixed);
        }
    }

    pub(crate) fn close_shortcode(&mut self) {
        let (row, col) = self.textarea.cursor();
        if let Some((start, end, emoji)) = crate::assist::shortcode_before(&self.text(), row, col) {
            self.splice(row, start, end, emoji);
        }
    }

    fn apply(&mut self, act: crate::assist::Act, row: usize) -> bool {
        match act {
            crate::assist::Act::Nope => false,
            crate::assist::Act::Shown => true,
            crate::assist::Act::Insert(text) => self.textarea.insert_str(text),
            crate::assist::Act::Splice { start, end, text } => {
                self.splice(row, start, end, &text);
                true
            }
        }
    }

    fn line_at(&self, row: usize) -> String {
        self.textarea.lines().get(row).cloned().unwrap_or_default()
    }

    /// Invariant: the textarea takes a replacement as a delete and an insert; [`Composer::group`]
    /// makes them one undo step that puts back the typed text and the cursor.
    fn splice(&mut self, row: usize, start: usize, end: usize, text: &str) {
        let before = self.textarea.cursor();
        let inserted = start.saturating_add(text.chars().count());
        let after = match before.1 {
            col if col >= end => inserted.saturating_add(col.saturating_sub(end)),
            col if col >= start => inserted,
            col => col,
        };
        let (Ok(at), Ok(col), Ok(back)) = (
            u16::try_from(row),
            u16::try_from(start),
            u16::try_from(after),
        ) else {
            return;
        };
        self.textarea.move_cursor(CursorMove::Jump(at, col));
        let steps = usize::from(self.textarea.delete_str(end.saturating_sub(start)))
            + usize::from(self.textarea.insert_str(text));
        self.textarea.move_cursor(CursorMove::Jump(at, back));
        self.group = Some(Group {
            steps,
            undo: true,
            lines: self.textarea.lines().to_vec(),
            cursor: before,
        });
    }

    /// One undo or redo over a whole replacement, or `false` when the last edit was not one.
    fn step_group(&mut self, undo: bool) -> bool {
        let Some(Group {
            steps,
            undo: next,
            lines,
            cursor,
        }) = self.group.take()
        else {
            return false;
        };
        if next != undo || lines != self.textarea.lines() {
            return false;
        }
        let back = self.textarea.cursor();
        for _ in 0..steps {
            if undo {
                self.textarea.undo();
            } else {
                self.textarea.redo();
            }
        }
        if let (Ok(row), Ok(col)) = (u16::try_from(cursor.0), u16::try_from(cursor.1)) {
            self.textarea.move_cursor(CursorMove::Jump(row, col));
        }
        self.group = Some(Group {
            steps,
            undo: !undo,
            lines: self.textarea.lines().to_vec(),
            cursor: back,
        });
        true
    }

    pub fn search_active(&self) -> bool {
        self.search.is_some()
    }

    pub fn search_title(&self) -> Option<String> {
        let search = self.search.as_ref()?;
        Some(if search.query.is_empty() {
            "reverse-i-search".to_owned()
        } else if search.match_cursor.is_none() {
            format!("failing reverse-i-search: {}", search.query)
        } else {
            format!("reverse-i-search: {}", search.query)
        })
    }

    pub fn begin_search(&mut self) {
        if self.search.is_some() {
            self.search_older();
            return;
        }
        // Invariant: empty query never previews; match_cursor stays None until a hit.
        self.search = Some(HistorySearch {
            original: self.text(),
            query: String::new(),
            match_cursor: None,
        });
    }

    pub fn cancel_search(&mut self) -> bool {
        let Some(search) = self.search.take() else {
            return false;
        };
        self.set_text(&search.original);
        true
    }

    pub fn accept_search(&mut self) -> bool {
        if self
            .search
            .as_ref()
            .is_none_or(|s| s.match_cursor.is_none())
        {
            return false;
        }
        self.search = None;
        true
    }

    pub fn search_older(&mut self) {
        self.step_search(true);
    }

    pub fn search_newer(&mut self) {
        self.step_search(false);
    }

    pub fn handle_search_key(&mut self, event: KeyEvent) {
        match event.code {
            KeyCode::Up => self.search_older(),
            KeyCode::Down => self.step_search(false),
            KeyCode::Char('s') if event.modifiers.contains(KeyModifiers::CONTROL) => {
                self.step_search(false);
            }
            KeyCode::Backspace => self.edit_query(None),
            KeyCode::Char('h') if event.modifiers.contains(KeyModifiers::CONTROL) => {
                self.edit_query(None);
            }
            KeyCode::Char(ch)
                if !event.modifiers.contains(KeyModifiers::CONTROL)
                    && !event.modifiers.contains(KeyModifiers::ALT)
                    && !ch.is_control() =>
            {
                self.edit_query(Some(ch));
            }
            _ => {}
        }
    }

    fn edit_query(&mut self, push: Option<char>) {
        let Some(search) = self.search.as_mut() else {
            return;
        };
        match push {
            Some(ch) => search.query.push(ch),
            None => {
                let _ = search.query.pop();
            }
        }
        self.refresh_search();
    }

    fn step_search(&mut self, older: bool) {
        let Some(search) = self.search.as_ref() else {
            return;
        };
        if search.query.is_empty() {
            return;
        }
        let hits = self.unique_matches(&search.query);
        let Some(last) = hits.len().checked_sub(1) else {
            return;
        };
        let next = match search.match_cursor {
            None => 0,
            Some(i) if older => i.saturating_add(1).min(last),
            Some(i) => i.saturating_sub(1),
        };
        if let Some(search) = self.search.as_mut() {
            search.match_cursor = Some(next);
        }
        self.apply_preview();
    }

    fn refresh_search(&mut self) {
        let Some(search) = self.search.as_ref() else {
            return;
        };
        let hits = self.unique_matches(&search.query);
        let cursor = (!search.query.is_empty() && !hits.is_empty()).then_some(0);
        if let Some(search) = self.search.as_mut() {
            search.match_cursor = cursor;
        }
        self.apply_preview();
    }

    fn unique_matches(&self, query: &str) -> Vec<usize> {
        let needle = query.to_lowercase();
        let mut seen = HashSet::new();
        let mut hits = Vec::new();
        for (index, entry) in self.history.iter().enumerate().rev() {
            if entry.to_lowercase().contains(&needle) && seen.insert(entry.as_str()) {
                hits.push(index);
            }
        }
        hits
    }

    fn apply_preview(&mut self) {
        let Some(search) = self.search.as_ref() else {
            return;
        };
        let original = search.original.clone();
        let preview = search.match_cursor.and_then(|cursor| {
            let hits = self.unique_matches(&search.query);
            hits.get(cursor).and_then(|i| self.history.get(*i)).cloned()
        });
        self.set_text(preview.as_deref().unwrap_or(&original));
    }

    pub fn input(&mut self, event: KeyEvent) {
        self.history_index = None;
        match history_key(&event) {
            Some(undo) if self.step_group(undo) => return,
            Some(_) => {}
            None => self.group = None,
        }
        let up = match event.code {
            KeyCode::Up => true,
            KeyCode::Down => false,
            _ => {
                edit_key(&mut self.textarea, event);
                return;
            }
        };
        if event.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            if !event.modifiers.contains(KeyModifiers::SHIFT) {
                self.textarea.cancel_selection();
            } else if !self.textarea.is_selecting() {
                self.textarea.start_selection();
            }
            let _ = self.move_row(up);
        } else {
            edit_key(&mut self.textarea, event);
        }
    }

    /// Up and Down walk wrapped rows at the same display column, not logical lines; false when
    /// the cursor already sits on the edge row, so the caller may recall a prompt instead.
    pub(crate) fn move_row(&mut self, up: bool) -> bool {
        let rows = wrap(self.textarea.lines(), self.wrap_width);
        let (line, col) = self.textarea.cursor();
        let at = cursor_row(&rows, line, col);
        let target = if up {
            at.checked_sub(1)
        } else {
            at.checked_add(1)
        };
        let (Some(&(from_line, from, _)), Some(&(to_line, start, end))) =
            (rows.get(at), target.and_then(|t| rows.get(t)))
        else {
            return false;
        };
        let lines = self.textarea.lines();
        let x = width_of(lines.get(from_line), from, col);
        let text = lines.get(to_line).map(String::as_str).unwrap_or_default();
        let last = rows
            .get(target.unwrap_or_default().saturating_add(1))
            .is_none_or(|next| next.0 != to_line);
        // Invariant: only a line's last row owns the column at its end; on any other row
        // that column is the next row's first, so the walk stops one short.
        let limit = if last {
            end
        } else {
            end.saturating_sub(1).max(start)
        };
        let mut used = 0;
        let mut to = start;
        for ch in text.chars().skip(start).take(limit.saturating_sub(start)) {
            used += cell_width(ch);
            if used > x {
                break;
            }
            to += 1;
        }
        if let (Ok(row), Ok(col)) = (u16::try_from(to_line), u16::try_from(to)) {
            self.textarea.move_cursor(CursorMove::Jump(row, col));
        }
        true
    }

    pub fn insert_newline(&mut self) {
        self.textarea.insert_newline();
    }

    pub fn handle_paste(&mut self, raw: &str) {
        self.recalled = true;
        let text = normalize_newlines(raw);
        let lines = text.split('\n').count();
        if lines > MARKER_LINES || text.chars().count() > MARKER_CHARS {
            self.paste_counter += 1;
            let id = self.paste_counter;
            let marker = if lines > MARKER_LINES {
                format!("[Paste #{id}, +{lines} lines]")
            } else {
                format!("[Paste #{id}, {} chars]", text.chars().count())
            };
            self.pastes.insert(id, text);
            self.textarea.insert_str(&marker);
        } else {
            self.textarea.insert_str(&text);
        }
    }

    pub fn attach_image(&mut self, image: crate::clipboard::ClipImage) {
        self.recalled = true;
        self.paste_counter += 1;
        let id = self.paste_counter;
        self.textarea.insert_str(format!("[Image #{id}]"));
        self.images.insert(id, image);
    }

    /// One pass, so replaced content is never rescanned and a pasted body
    /// keeps a marker label. Longer labels first so `#1` never shadows `#10`.
    pub fn expand_markers(&self, text: &str) -> String {
        let mut labels: Vec<(String, &str)> = Vec::new();
        for (id, content) in &self.pastes {
            let lines = content.split('\n').count();
            labels.push((format!("[Paste #{id}, +{lines} lines]"), content));
            labels.push((
                format!("[Paste #{id}, {} chars]", content.chars().count()),
                content,
            ));
            labels.push((format!("[Paste #{id}]"), content));
        }
        labels.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        if labels.is_empty() {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        'outer: while !rest.is_empty() {
            for (label, content) in &labels {
                if let Some(stripped) = rest.strip_prefix(label.as_str()) {
                    out.push_str(content);
                    rest = stripped;
                    continue 'outer;
                }
            }
            let mut chars = rest.chars();
            if let Some(ch) = chars.next() {
                out.push(ch);
            }
            rest = chars.as_str();
        }
        out
    }

    /// Backspace deletes a whole paste marker when the cursor sits at its
    /// end (the atom rule: a marker never decays into stray text).
    pub fn backspace(&mut self) {
        self.group = None;
        let (row, col) = self.textarea.cursor();
        let line = self.textarea.lines().get(row).cloned().unwrap_or_default();
        let prefix: String = line.chars().take(col).collect();
        if prefix.ends_with(']')
            && let Some(start) = ["[Paste #", "[Image #"]
                .iter()
                .filter_map(|open| prefix.rfind(open))
                .max()
        {
            let head = prefix.get(..start).unwrap_or_default();
            let token = prefix.get(start..).unwrap_or_default();
            if let Some(id) = token
                .strip_prefix("[Image #")
                .and_then(|rest| rest.strip_suffix(']'))
                .and_then(|digits| digits.parse::<u32>().ok())
            {
                self.images.remove(&id);
            }
            let token_len = prefix.chars().count().saturating_sub(head.chars().count());
            for _ in 0..token_len {
                self.textarea.delete_char();
            }
            return;
        }
        self.textarea.delete_char();
    }

    pub(crate) fn foot_at(&self) -> Option<(u16, u16)> {
        self.foot_at.get()
    }

    pub(crate) fn has_attachments(&self) -> bool {
        !self.pastes.is_empty() || !self.images.is_empty()
    }

    pub fn take_submission(&mut self) -> Option<String> {
        self.take_message().map(|(text, _)| text)
    }

    /// The submission and the images its markers still name: deleting a marker drops its image.
    pub fn take_message(&mut self) -> Option<(String, Vec<crate::clipboard::ClipImage>)> {
        let text = self.text();
        if text.trim().is_empty() {
            return None;
        }
        let expanded = self.expand_markers(&text);
        self.history.push(text.clone());
        self.history_index = None;
        self.search = None;
        self.pastes.clear();
        let images = std::mem::take(&mut self.images)
            .into_iter()
            .filter(|(id, _)| text.contains(&format!("[Image #{id}]")))
            .map(|(_, image)| image)
            .collect();
        self.set_text("");
        Some((expanded, images))
    }

    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next_index = match self.history_index {
            None => {
                self.draft = Some(self.text());
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.history_index = Some(next_index);
        if let Some(entry) = self.history.get(next_index).cloned() {
            self.set_text(&entry);
        }
    }

    pub fn history_next(&mut self) {
        let Some(index) = self.history_index else {
            return;
        };
        if index + 1 >= self.history.len() {
            self.history_index = None;
            let draft = self.draft.take().unwrap_or_default();
            self.set_text(&draft);
        } else {
            self.history_index = Some(index + 1);
            if let Some(entry) = self.history.get(index + 1).cloned() {
                self.set_text(&entry);
            }
        }
    }

    /// Box height for a composer `width` cells wide in a pane `rows` tall, borders included.
    pub fn layout(&mut self, width: u16, rows: u16) -> u16 {
        // One cell of margin a side, a border a side, and one column kept for the cursor.
        self.wrap_width = usize::from(width.saturating_sub(5)).max(1);
        let wrapped = wrap(self.textarea.lines(), self.wrap_width);
        let rows = usize::from(rows);
        // Invariant: the box never takes more than 38.2% of the pane, the golden split.
        let cap = (rows.saturating_mul(382) / 1000).saturating_sub(2).max(1);
        let want = wrapped.len().max(1);
        let step = GROWTH
            .iter()
            .copied()
            .find(|step| *step >= want)
            .unwrap_or(want);
        let height = step.min(cap);
        let (line, col) = self.textarea.cursor();
        let cursor = cursor_row(&wrapped, line, col);
        self.top = self
            .top
            .min(cursor)
            .max(cursor.saturating_add(1).saturating_sub(height));
        u16::try_from(height).unwrap_or(1).saturating_add(2)
    }

    /// Paints the wrapped text with its cursor and selection; [`Composer::layout`] runs first.
    pub fn render(&self, area: Rect, buffer: &mut Buffer) {
        let foot = (
            area.left().saturating_add(1),
            area.bottom().saturating_sub(1),
        );
        self.foot_at.set(Some(foot));
        let inner = match self.textarea.block() {
            Some(block) => {
                let inner = block.inner(area);
                block.render(area, buffer);
                inner
            }
            None => area,
        };
        let lines = self.textarea.lines();
        let wrapped = wrap(lines, self.wrap_width);
        let (cursor_line, cursor_col) = self.textarea.cursor();
        let cursor = cursor_row(&wrapped, cursor_line, cursor_col);
        let selection = self.textarea.selection_range();
        let style = self.textarea.style();
        let cursor_style = self.textarea.cursor_style();
        let rows = wrapped.iter().enumerate().skip(self.top);
        for (y, (index, &(line, start, end))) in (inner.top()..inner.bottom()).zip(rows) {
            let text = lines.get(line).map(String::as_str).unwrap_or_default();
            let mut x = inner.left();
            let mut col = start;
            for ch in text.chars().skip(start).take(end.saturating_sub(start)) {
                let mut cell_style = style;
                if selection.is_some_and(|(from, to)| from <= (line, col) && (line, col) < to) {
                    cell_style = cell_style.add_modifier(Modifier::REVERSED);
                }
                if self.assist.typo_at(line, col)
                    && !(index == cursor && crate::assist::in_typing_word(text, cursor_col, col))
                {
                    cell_style = cell_style.patch(self.assist.typo_style());
                }
                if index == cursor && col == cursor_col {
                    cell_style = cell_style.patch(cursor_style);
                }
                let mut utf8 = [0; 4];
                let plain = &*ch.encode_utf8(&mut utf8);
                let shown = if ch.is_control() {
                    Cow::Owned(show_controls(plain))
                } else {
                    Cow::Borrowed(plain)
                };
                let (next, _) = buffer.set_stringn(
                    x,
                    y,
                    shown,
                    usize::from(inner.right().saturating_sub(x)),
                    cell_style,
                );
                x = next;
                col += 1;
            }
            if index == cursor
                && cursor_col == end
                && let Some(cell) = buffer.cell_mut((x, y))
            {
                cell.set_symbol(" ").set_style(style.patch(cursor_style));
            }
            if index == cursor && cursor_col == end && !self.assist.ghost().is_empty() {
                let ghost_at = x.saturating_add(1);
                let room = usize::from(inner.right().saturating_sub(ghost_at));
                buffer.set_stringn(
                    ghost_at,
                    y,
                    self.assist.ghost(),
                    room,
                    self.assist.dim_style(),
                );
            }
            if index == cursor
                && cursor_col == end
                && self.assist.ghost().is_empty()
                && self.textarea.is_empty()
                && let Some(line) = self.suggest.shown()
            {
                let at = x.saturating_add(1);
                let room = usize::from(inner.right().saturating_sub(at));
                let shown: String = if line.chars().count() > room {
                    (line.chars().take(room.saturating_sub(1)))
                        .chain(std::iter::once('…'))
                        .collect()
                } else {
                    line.to_owned()
                };
                buffer.set_stringn(at, y, shown, room, self.assist.dim_style());
            }
        }
    }
}

/// Invariant: each step is about the golden ratio past the last, so a long paste moves the
/// layout a handful of times rather than once per row.
const GROWTH: [usize; 10] = [1, 2, 3, 5, 8, 13, 21, 34, 55, 89];

/// Incident: the textarea counted logical lines, so a long paragraph sat on one row and
/// scrolled sideways. Rows here are `(line, start char, end char)`, word-wrapped by display width.
fn wrap(lines: &[String], width: usize) -> Vec<(usize, usize, usize)> {
    let mut rows = Vec::new();
    for (line, text) in lines.iter().enumerate() {
        let (mut start, mut used, mut space) = (0, 0, None);
        for (at, ch) in text.chars().enumerate() {
            let cells = cell_width(ch);
            if used + cells > width && at > start {
                let cut = space.filter(|&cut| cut > start).unwrap_or(at);
                rows.push((line, start, cut));
                used = text.chars().skip(cut).take(at - cut).map(cell_width).sum();
                start = cut;
                space = None;
            }
            used += cells;
            if ch == ' ' {
                space = Some(at + 1);
            }
        }
        rows.push((line, start, text.chars().count()));
    }
    rows
}

/// Invariant: the width [`show_controls`] gives the char, or wrapping and the cursor drift from
/// the row the render draws.
fn cell_width(ch: char) -> usize {
    match ch {
        '\t' => crate::markdown::TAB_STOP,
        c if c.is_control() => 1,
        c => c.width().unwrap_or(0),
    }
}

fn cursor_row(rows: &[(usize, usize, usize)], line: usize, col: usize) -> usize {
    rows.iter()
        .rposition(|&(l, start, _)| l == line && start <= col)
        .unwrap_or(0)
}

fn width_of(text: Option<&String>, from: usize, to: usize) -> usize {
    text.map_or(0, |text| {
        text.chars()
            .skip(from)
            .take(to.saturating_sub(from))
            .map(cell_width)
            .sum()
    })
}

/// `Some(true)` for an undo chord, `Some(false)` for a redo one.
fn history_key(key: &KeyEvent) -> Option<bool> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let cmd = key.modifiers.contains(KeyModifiers::SUPER);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    match key.code {
        KeyCode::Char('Z') if ctrl => Some(false),
        KeyCode::Char('U') if cmd => Some(false),
        KeyCode::Char('z') if ctrl => Some(!shift),
        KeyCode::Char('u') if cmd => Some(!shift),
        _ => None,
    }
}

/// Incident: Ghostty sends Cmd+Delete as ctrl+u, which the textarea took for undo. Shell and
/// macOS editing keys are bound here before the textarea's own emacs table; true when handled.
pub fn edit_key(textarea: &mut TextArea<'_>, key: KeyEvent) -> bool {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let cmd = key.modifiers.contains(KeyModifiers::SUPER);
    let jump = |textarea: &mut TextArea<'_>, to| {
        textarea.move_cursor(to);
        true
    };
    match key.code {
        KeyCode::Char('u') if ctrl => clear_line(textarea),
        KeyCode::Backspace if cmd => clear_line(textarea),
        KeyCode::Backspace if ctrl => textarea.delete_word(),
        KeyCode::Delete if ctrl => textarea.delete_next_word(),
        _ if history_key(&key) == Some(false) => textarea.redo(),
        _ if history_key(&key) == Some(true) => textarea.undo(),
        KeyCode::Char('j') if ctrl => {
            textarea.insert_newline();
            true
        }
        KeyCode::Enter if alt => {
            textarea.insert_newline();
            true
        }
        KeyCode::Left if alt => jump(textarea, CursorMove::WordBack),
        KeyCode::Right if alt => jump(textarea, CursorMove::WordForward),
        KeyCode::Left if cmd => jump(textarea, CursorMove::Head),
        KeyCode::Right if cmd => jump(textarea, CursorMove::End),
        KeyCode::Up if cmd => jump(textarea, CursorMove::Top),
        KeyCode::Down if cmd => jump(textarea, CursorMove::Bottom),
        // The textarea pages on these emacs keys, a jump nobody expects from a prompt.
        KeyCode::Char('v') if ctrl || alt => false,
        _ => textarea.input(key),
    }
}

/// Clears the cursor's line, as zsh's ctrl+u does; an empty line is left, never joined.
fn clear_line(textarea: &mut TextArea<'_>) -> bool {
    textarea.cancel_selection();
    textarea.move_cursor(CursorMove::Head);
    let (line, _) = textarea.cursor();
    textarea
        .lines()
        .get(line)
        .is_some_and(|text| !text.is_empty())
        && textarea.delete_line_by_end()
}

impl crate::app::App {
    /// Invariant: a quote lands whole on its own lines; a long one never folds into a paste marker.
    pub fn quote(&mut self, text: &str) {
        let quoted: String = normalize_newlines(text)
            .lines()
            .map(|line| format!("> {line}\n"))
            .collect();
        if self.composer.textarea.cursor().1 != 0 {
            self.composer.textarea.insert_newline();
        }
        self.composer.textarea.insert_str(quoted);
    }

    pub fn ghost_showing(&self) -> bool {
        !self.composer.assist.ghost().is_empty()
    }

    pub fn set_assist(&mut self, assist: crate::assist::Assist) {
        self.composer.set_assist(assist);
    }

    pub fn assist_wake(&self) -> std::time::Duration {
        let wake = self.composer.assist.wake();
        if self.clip_read.is_some() {
            wake.min(std::time::Duration::from_millis(30))
        } else {
            wake
        }
    }

    fn poll_clipboard(&mut self) {
        let Some((rx, say_none)) = self.clip_read.as_ref() else {
            return;
        };
        let say_none = *say_none;
        let done = match rx.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Ok(None),
        };
        self.clip_read = None;
        match done {
            Ok(Some(image)) => self.composer.attach_image(image),
            Ok(None) if say_none => self.notice("no image on the clipboard".to_owned()),
            Ok(None) => {}
            Err(error) => self.notice(error),
        }
        self.scheduler.request();
    }

    /// Answers that arrived since the last key: marks and the ghost redraw without one.
    pub(crate) fn poll_assist(&mut self) {
        self.poll_clipboard();
        if self.composer.assist.poll() {
            self.composer.recalled = true;
            self.sync_assist();
            self.scheduler.request();
        }
    }

    pub(crate) fn sync_assist(&mut self) {
        let cwd = self.options.cwd.clone();
        self.composer.sync_assist(&cwd);
        if self.composer.assist.lost() {
            let deadline = yi_runtime::spell::DEADLINE.as_secs();
            self.commit_cell(&crate::cell::Cell::Notice {
                text: format!(
                    "spelling marks off for this session: the spell checker failed or took over {deadline} s"
                ),
            });
        }
    }

    /// Tab takes a drawn suggestion; ctrl+. lists guesses for the word before the cursor.
    pub(crate) fn assist_key(&mut self, key: &crate::keymap::SingleKey) -> bool {
        use crate::keymap::KeyCodeValue;
        let (row, col) = self.composer.textarea.cursor();
        if key.ctrl && key.code == KeyCodeValue::Char('.') {
            let line = self.composer.line_at(row);
            self.composer.assist.toggle_guesses(&line, col);
            return true;
        }
        let plain = !key.ctrl && !key.alt && !key.shift;
        if plain && matches!(key.code, KeyCodeValue::Up | KeyCodeValue::Down) {
            return self.composer.move_assist(key.code == KeyCodeValue::Down);
        }
        if key.code != KeyCodeValue::Tab || !plain {
            return false;
        }
        let text = self.composer.text();
        let at = crate::assist::At {
            text: &text,
            row,
            col,
            cwd: &self.options.cwd,
            typed: true,
        };
        let act = self.composer.assist.tab(&at);
        self.composer.apply(act, row)
    }
}
