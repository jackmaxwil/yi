use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::colors::Theme;
use crate::keymap::{KeyCodeValue, SingleKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BottomMouse {
    Down(u16, u16),
    Moved(u16, u16),
    ScrollUp,
    ScrollDown,
}

#[derive(Debug)]
pub enum PopupResult {
    Open,
    Close,
    Insert(String),
}

/// A bottom view renders in place of the composer and owns keys while open.
pub trait BottomView {
    fn lines(&self, width: usize, theme: &Theme) -> Vec<Line<'static>>;
    fn handle_key(&mut self, key: &SingleKey) -> PopupResult;
    /// A view with a text field takes a paste there; one without swallows it, so a paste never
    /// lands in the composer hidden behind the view.
    fn paste(&mut self, _text: &str) {}
    fn handle_mouse(&mut self, _event: BottomMouse, _area: ratatui::layout::Rect) -> PopupResult {
        PopupResult::Open
    }
}

/// Cut to `width` display cells, ending in `…` when anything was cut.
pub(crate) fn clip(text: &str, width: usize) -> String {
    use unicode_width::UnicodeWidthChar;
    if unicode_width::UnicodeWidthStr::width(text) <= width {
        return text.to_owned();
    }
    let room = width.saturating_sub(1);
    let mut used = 0;
    let kept: String = text
        .chars()
        .take_while(|c| {
            used += c.width().unwrap_or(0);
            used <= room
        })
        .collect();
    format!("{kept}…")
}

pub(crate) fn one_line(text: &str) -> String {
    let kept: String = text
        .chars()
        .filter(|c| c.is_whitespace() || !c.is_control())
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub struct ListPopup {
    pub prefix: char,
    pub query: String,
    pub items: Vec<String>,
    pub selected: usize,
    pub note: Option<String>,
}

const MAX_VISIBLE: usize = 8;

/// The rows of a `total`-long list shown with `cursor` the last of at most eight: first, count.
pub fn window(cursor: usize, total: usize) -> (usize, usize) {
    let start = cursor.saturating_sub(MAX_VISIBLE - 1);
    (start, total.saturating_sub(start).min(MAX_VISIBLE))
}

impl ListPopup {
    pub fn new(prefix: char, items: Vec<String>) -> Self {
        Self {
            prefix,
            query: String::new(),
            items,
            selected: 0,
            note: None,
        }
    }

    /// Invariant: a query that is exactly one item's name selects that item, not a longer one
    /// it prefixes — `/plan` must not run `/plantree`, whatever order the table is in.
    pub fn filtered(&self) -> Vec<&String> {
        let query = self.query.to_lowercase();
        let mut found: Vec<&String> = self
            .items
            .iter()
            .filter(|item| item.to_lowercase().contains(&query))
            .collect();
        if let Some(exact) = found.iter().position(|item| item.to_lowercase() == query) {
            let hit = found.remove(exact);
            found.insert(0, hit);
        }
        found
    }
}

impl BottomView for ListPopup {
    fn lines(&self, width: usize, theme: &Theme) -> Vec<Line<'static>> {
        let filtered = self.filtered();
        let mut out = vec![Line::from(vec![
            Span::styled(
                format!(" {}{}", self.prefix, self.query),
                Style::default().fg(theme.text),
            ),
            Span::styled("█", Style::default().fg(theme.accent)),
        ])];
        let (start, shown) = window(self.selected, filtered.len());
        for (i, item) in filtered.iter().enumerate().skip(start).take(shown) {
            let selected = i == self.selected;
            let style = if selected {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                theme.muted_style()
            };
            let marker = if selected { "›" } else { " " };
            let text = format!(" {marker} {item}");
            let text: String = text.chars().take(width.saturating_sub(1)).collect();
            out.push(Line::from(Span::styled(text, style)));
        }
        if filtered.len() > MAX_VISIBLE {
            out.push(Line::from(Span::styled(
                format!("   … {} more", filtered.len() - MAX_VISIBLE),
                theme.dim_style(),
            )));
        }
        if let Some(note) = &self.note {
            let note: String = format!("   {note}").chars().take(width).collect();
            out.push(Line::from(Span::styled(note, theme.dim_style())));
        }
        out
    }

    fn paste(&mut self, text: &str) {
        self.query.push_str(&one_line(text));
        self.selected = 0;
    }

    fn handle_key(&mut self, key: &SingleKey) -> PopupResult {
        let count = self.filtered().len();
        match key.code {
            KeyCodeValue::Esc => PopupResult::Close,
            KeyCodeValue::Up => {
                self.selected = self.selected.saturating_sub(1);
                PopupResult::Open
            }
            KeyCodeValue::Down => {
                if self.selected + 1 < count {
                    self.selected += 1;
                }
                PopupResult::Open
            }
            KeyCodeValue::Enter | KeyCodeValue::Tab => {
                // Completing to the selected item would drop the arguments.
                let typo = key.code == KeyCodeValue::Enter && count == 0;
                if self.prefix == '/' && (self.query.contains(' ') || typo) {
                    return PopupResult::Insert(format!("{}{}", self.prefix, self.query));
                }
                match self.filtered().get(self.selected) {
                    Some(item) => PopupResult::Insert(format!("{}{}", self.prefix, item)),
                    None => PopupResult::Close,
                }
            }
            KeyCodeValue::Backspace => {
                if self.query.pop().is_none() {
                    return PopupResult::Close;
                }
                self.selected = 0;
                PopupResult::Open
            }
            KeyCodeValue::Char(c) if !key.ctrl && !key.alt => {
                self.query.push(c);
                self.selected = 0;
                PopupResult::Open
            }
            KeyCodeValue::Space => {
                self.query.push(' ');
                PopupResult::Open
            }
            _ => PopupResult::Open,
        }
    }
}

/// One walk, shared with the `glob` and `grep` tools.
pub fn walk_files(root: &std::path::Path, cap: usize) -> Vec<String> {
    yi_runtime::list_files(root, cap)
}

/// One ignore engine, shared with the `glob` and `grep` tools.
pub use yi_runtime::Ignore;
