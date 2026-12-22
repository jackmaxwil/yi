use std::time::Instant;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::agents::CONFIRM;
use crate::colors::Theme;
use crate::keymap::{KeyCodeValue, SingleKey};
use crate::popup::{BottomView, PopupResult};

/// Home row first. `x` stops a child, so it never jumps to one.
pub const LETTERS: &str = "asdfghjklqwertyuiopzcvbnm";
pub const CLOSE: &str = "✕";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Open(String),
    Stop(String),
    Close,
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
    close: bool,
    pub act: Option<Act>,
}

impl AgentPick {
    /// The table as drawn this frame. A picked child that left it hands the cursor to the first.
    pub fn sync(&mut self, mut order: Vec<String>, rows: usize, close: bool) {
        let show_close = close && self.filter.is_empty();
        if show_close {
            order.insert(0, CLOSE.to_owned());
        }
        let kept = self
            .picked
            .as_ref()
            .is_some_and(|id| order.contains(id) && (*id != CLOSE || show_close));
        if !kept {
            self.picked = order.first().cloned();
        }
        self.order = order;
        self.rows = rows;
        self.close = show_close;
    }

    fn index(&self) -> usize {
        self.picked
            .as_ref()
            .and_then(|id| self.order.iter().position(|held| held == id))
            .unwrap_or(0)
    }

    pub fn at(&self) -> usize {
        let Some(picked) = self.picked.as_ref() else {
            return 0;
        };
        if picked == CLOSE {
            return usize::MAX;
        }
        self.index().saturating_sub(usize::from(self.close))
    }

    pub fn filter(&self) -> &str {
        &self.filter
    }

    pub fn picked(&self) -> Option<String> {
        self.picked
            .as_ref()
            .filter(|id| id.as_str() != CLOSE)
            .cloned()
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
            self.index().saturating_add(1).min(last)
        } else {
            self.index().saturating_sub(1)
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
            .and_then(|at| self.order.get(at.saturating_add(usize::from(self.close))))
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
        } else if self.picked.as_deref() == Some(CLOSE) {
            "  ·  Enter closes finished rows  ·  ↑↓ moves  ·  Esc back".to_owned()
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
                self.act = self.picked.clone().map(|id| {
                    if id == CLOSE {
                        Act::Close
                    } else {
                        Act::Open(id)
                    }
                });
                return PopupResult::Close;
            }
            KeyCodeValue::Up | KeyCodeValue::Left => self.step(false),
            KeyCodeValue::Down | KeyCodeValue::Right => self.step(true),
            KeyCodeValue::Char('/') => {
                self.filter.clear();
                self.typing = true;
            }
            KeyCodeValue::Char('x' | 'X') if self.armed() => {
                if self.picked.as_deref() != Some(CLOSE) {
                    self.act = self.picked.clone().map(Act::Stop);
                }
                return PopupResult::Close;
            }
            KeyCodeValue::Char('x' | 'X') => {
                if self.picked.as_deref() != Some(CLOSE) {
                    self.armed = self.picked.clone().map(|id| (id, Instant::now()));
                }
            }
            KeyCodeValue::Char(letter) => self.jump(letter),
            _ => {}
        }
        PopupResult::Open
    }
}
