use std::time::{Duration, Instant};

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::colors::Theme;
use crate::keymap::{KeyCodeValue, SingleKey};
use crate::popup::{BottomView, PopupResult};

/// In-row confirm window, the one the agents list uses for the same key.
const CONFIRM: Duration = Duration::from_secs(2);
/// Home row first. `x` stops a child, so it never jumps to one.
pub const LETTERS: &str = "asdfghjklqwertyuiopzcvbnm";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Open(String),
    Stop(String),
}

/// Agent mode: a cursor over the table's children, held by id so a reorder never moves it.
#[derive(Default)]
pub struct AgentPick {
    /// The children on screen in the table's own order; the first `rows` of them have a row.
    order: Vec<String>,
    rows: usize,
    picked: Option<String>,
    armed: Option<(String, Instant)>,
    filter: String,
    typing: bool,
    pub act: Option<Act>,
}

impl AgentPick {
    /// The table as drawn this frame. A picked child that left it hands the cursor to the first.
    pub fn sync(&mut self, order: Vec<String>, rows: usize) {
        let kept = self.picked.as_ref().is_some_and(|id| order.contains(id));
        if !kept {
            self.picked = order.first().cloned();
        }
        self.order = order;
        self.rows = rows;
    }

    pub fn at(&self) -> usize {
        let picked = self.picked.as_ref();
        let at = picked.and_then(|id| self.order.iter().position(|held| held == id));
        at.unwrap_or(0)
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    fn armed(&self) -> bool {
        let live = self.armed.as_ref().filter(|(_, at)| at.elapsed() < CONFIRM);
        self.picked.is_some() && live.map(|(id, _)| id) == self.picked.as_ref()
    }

    /// No child is left to pick and no filter hides one: the mode has nothing to do.
    pub fn spent(&self) -> bool {
        self.order.is_empty() && self.filter.is_empty() && !self.typing
    }

    fn step(&mut self, forward: bool) {
        let last = self.order.len().saturating_sub(1);
        let at = if forward {
            self.at().saturating_add(1).min(last)
        } else {
            self.at().saturating_sub(1)
        };
        self.picked = self.order.get(at).cloned();
        self.armed = None;
    }

    /// A row's letter lands on its child; the letter after the last row lands on the first dot.
    fn jump(&mut self, letter: char) {
        let at = LETTERS
            .chars()
            .position(|held| held == letter.to_ascii_lowercase());
        if let Some(id) = at
            .filter(|at| *at <= self.rows)
            .and_then(|at| self.order.get(at))
        {
            self.picked = Some(id.clone());
            self.armed = None;
        }
    }

    fn typed(&mut self, key: &SingleKey) -> PopupResult {
        match key.code {
            KeyCodeValue::Char(c) => self.filter.push(c),
            KeyCodeValue::Space => self.filter.push(' '),
            KeyCodeValue::Backspace => {
                self.filter.pop();
            }
            KeyCodeValue::Enter => self.typing = false,
            KeyCodeValue::Esc => {
                self.filter.clear();
                self.typing = false;
            }
            _ => {}
        }
        PopupResult::Open
    }
}

impl BottomView for AgentPick {
    fn lines(&self, _width: usize, theme: &Theme) -> Vec<Line<'static>> {
        let grey = theme.quiet_style();
        let head = Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD);
        let words = if self.typing {
            format!("  ·  /{}▏  ·  Enter keeps  ·  Esc clears", self.filter)
        } else if self.armed() {
            "  ·  X again stops it  ·  Esc back".to_owned()
        } else {
            let filter = match self.filter.as_str() {
                "" => "/ filters".to_owned(),
                held => format!("/{held}"),
            };
            format!(
                "  ·  A–Z jumps  ·  ↑↓ moves  ·  Enter opens  ·  X stops  ·  {filter}  ·  Esc back"
            )
        };
        vec![Line::from(vec![
            Span::styled("  Agents", head),
            Span::styled(words, grey),
        ])]
    }

    fn handle_key(&mut self, key: &SingleKey) -> PopupResult {
        if self.typing {
            return self.typed(key);
        }
        match key.code {
            KeyCodeValue::Esc => return PopupResult::Close,
            KeyCodeValue::Enter => {
                self.act = self.picked.clone().map(Act::Open);
                return PopupResult::Close;
            }
            KeyCodeValue::Up | KeyCodeValue::Left => self.step(false),
            KeyCodeValue::Down | KeyCodeValue::Right => self.step(true),
            KeyCodeValue::Char('/') => {
                self.filter.clear();
                self.typing = true;
            }
            KeyCodeValue::Char('x' | 'X') if self.armed() => {
                self.act = self.picked.clone().map(Act::Stop);
                return PopupResult::Close;
            }
            KeyCodeValue::Char('x' | 'X') => {
                self.armed = self.picked.clone().map(|id| (id, Instant::now()));
            }
            KeyCodeValue::Char(letter) => self.jump(letter),
            _ => {}
        }
        PopupResult::Open
    }
}
