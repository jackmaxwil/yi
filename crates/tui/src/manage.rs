//! The Plugins and MCP page of the solo TUI, and the pieces the console's tabs share: how a row
//! reads, which action a key asks for, and which actions confirm first.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use yi_runtime::{manage, mcp_page};
use yi_types::manage::{ManageAction as Act, ManageKind, ManageRow, ManageState};
use yi_types::settings::Applies;

use crate::colors::Theme;
use crate::keymap::{KeyCodeValue, SingleKey};
use crate::popup::{BottomView, PopupResult, clip};

#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub kind: ManageKind,
    pub id: String,
    pub action: Act,
    pub target: Option<String>,
}

pub fn applies_text(applies: Applies) -> &'static str {
    match applies {
        Applies::Live => "now",
        Applies::NextSession => "next session",
        Applies::DaemonRestart => "after restart",
        Applies::ConsoleRestart => "next console",
        Applies::SoloTui => "solo tui only",
    }
}

fn state_text(state: &ManageState) -> String {
    match state {
        ManageState::Installed => "installed".to_owned(),
        ManageState::Stale => "out of date".to_owned(),
        ManageState::OnPath => "on PATH, not pinned".to_owned(),
        ManageState::Missing => "not installed".to_owned(),
        ManageState::Unsupported => "not for this machine".to_owned(),
        ManageState::Live => "live".to_owned(),
        ManageState::Unauthorized => "login needed".to_owned(),
        ManageState::Expired => "login expired".to_owned(),
        ManageState::Disconnected => "disconnected".to_owned(),
        ManageState::Disabled => "disabled".to_owned(),
        ManageState::Unknown => "not probed".to_owned(),
        ManageState::Other(other) => other.clone(),
    }
}

pub fn value(row: &ManageRow) -> String {
    let state = state_text(&row.state);
    match (&row.version, row.tools) {
        (Some(version), _) => format!("{state} {version}"),
        (None, Some(tools)) => format!("{state} · {tools} tools"),
        (None, None) => state,
    }
}

pub fn help(row: &ManageRow) -> String {
    let place = row.target.as_deref().unwrap_or(&row.source);
    [
        row.summary.as_str(),
        row.needs.as_deref().unwrap_or(""),
        place,
        &format!("applies {}", applies_text(row.applies)),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" · ")
}

pub fn hints(mcp: bool) -> [&'static str; 2] {
    if mcp {
        [
            " ↑↓ move · ←→ tab · a add (guided) · x remove · e enable/disable · t mcp on/off",
            " p probe · r restart · l login · L logout · o open file · R refresh",
        ]
    } else {
        [
            " ↑↓ move · ←→ tab · i install · u update · x remove · R refresh",
            " enter does the row's main action · y confirms a prompt",
        ]
    }
}

pub fn verb(action: &Act) -> &'static str {
    match action {
        Act::Add => "add",
        Act::Install => "install",
        Act::Update => "update",
        Act::Remove => "remove",
        Act::Enable => "enable",
        Act::Disable => "disable",
        Act::Probe => "probe",
        Act::Restart => "restart",
        Act::Login => "log in to",
        Act::Logout => "log out of",
        Act::OpenFile => "open the file of",
        Act::Other(_) => "act on",
    }
}

pub fn key_action(letter: char, row: Option<&ManageRow>) -> Option<Act> {
    Some(match letter {
        'i' => Act::Install,
        'u' => Act::Update,
        'x' => Act::Remove,
        'p' => Act::Probe,
        'r' => Act::Restart,
        'l' => Act::Login,
        'L' => Act::Logout,
        'o' => Act::OpenFile,
        'e' if row.is_some_and(|row| row.actions.contains(&Act::Disable)) => Act::Disable,
        'e' => Act::Enable,
        _ => return None,
    })
}

pub fn primary_action(row: &ManageRow) -> Option<Act> {
    let login = matches!(row.state, ManageState::Unauthorized | ManageState::Expired)
        .then_some(Act::Login)
        .filter(|login| row.actions.contains(login));
    login
        .or_else(|| row.actions.contains(&Act::Login).then_some(Act::Login))
        .or_else(|| {
            [Act::Install, Act::Update, Act::Enable, Act::Probe]
                .into_iter()
                .find(|act| row.actions.contains(act))
        })
}

/// What a press of an action key does on `row`: run now, ask first (with the sentence), or
/// refuse by name.
pub enum Step {
    Run(Ask),
    Confirm(Ask, String),
    Refuse(String),
}

pub fn step(row: Option<&ManageRow>, action: Act) -> Step {
    let Some(row) = row else {
        return Step::Refuse("nothing selected".to_owned());
    };
    if !row.actions.contains(&action) {
        return Step::Refuse(format!("{} offers no {} right now", row.id, verb(&action)));
    }
    let ask = Ask {
        kind: row.kind.clone(),
        id: row.id.clone(),
        action: action.clone(),
        target: None,
    };
    let host_install = matches!(action, Act::Install | Act::Update)
        && row.kind == ManageKind::Plugin
        && row.needs.is_some();
    let starts_program = matches!(action, Act::Probe | Act::Restart)
        && row.kind == ManageKind::Mcp
        && row.needs.is_some();
    if action == Act::Remove || host_install || starts_program {
        let why = row
            .needs
            .as_deref()
            .map_or(String::new(), |needs| format!(" it {needs}"));
        return Step::Confirm(ask, why);
    }
    Step::Run(ask)
}

pub fn confirm_text(ask: &Ask, why: &str) -> String {
    format!(
        "{} {}?{why} · y confirms, any other key cancels",
        verb(&ask.action),
        ask.id
    )
}

enum Outcome {
    Rows(String, Vec<ManageRow>),
    Failed(String),
}

type Slot = Arc<Mutex<Option<Outcome>>>;

pub struct ManagePage {
    home: Option<PathBuf>,
    mcp: bool,
    rows: Option<Vec<ManageRow>>,
    selected: usize,
    note: String,
    error: Option<String>,
    busy: Option<(String, Slot)>,
    confirm: Option<Ask>,
    wizard: Option<crate::wizard::Wizard>,
}

impl crate::app::App {
    pub fn open_manage(&mut self, mcp: bool) {
        self.bottom = Some(crate::app::Bottom::Manage(Box::new(ManagePage::open(
            crate::theme_file::home(),
            mcp,
        ))));
        self.scheduler.request();
    }

    pub(crate) fn poll_manage(&mut self) {
        if let Some(crate::app::Bottom::Manage(page)) = &mut self.bottom
            && page.poll()
        {
            self.scheduler.request();
        }
    }
}

impl ManagePage {
    pub fn open(home: Option<PathBuf>, mcp: bool) -> Self {
        let mut page = Self::from_rows(home, mcp, None);
        page.reload();
        page
    }

    pub fn from_rows(home: Option<PathBuf>, mcp: bool, rows: Option<Vec<ManageRow>>) -> Self {
        Self {
            home,
            mcp,
            rows,
            selected: 0,
            note: String::new(),
            error: None,
            busy: None,
            confirm: None,
            wizard: None,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    pub fn paste(&mut self, text: &str) {
        if let Some(wizard) = &mut self.wizard {
            wizard.paste(text);
        }
    }

    fn kind(&self) -> ManageKind {
        if self.mcp {
            ManageKind::Mcp
        } else {
            ManageKind::Plugin
        }
    }

    fn shown(&self) -> Vec<&ManageRow> {
        let kind = self.kind();
        self.rows
            .iter()
            .flatten()
            .filter(|row| row.kind == kind)
            .collect()
    }

    fn selected_row(&self) -> Option<&ManageRow> {
        self.shown().get(self.selected).copied()
    }

    fn spawn(&mut self, label: String, job: impl FnOnce() -> Outcome + Send + 'static) {
        let slot: Slot = Arc::new(Mutex::new(None));
        let writer = Arc::clone(&slot);
        let working = std::thread::Builder::new().spawn(move || {
            let outcome = job();
            if let Ok(mut guard) = writer.lock() {
                *guard = Some(outcome);
            }
        });
        if let Err(error) = working {
            self.error = Some(format!("{label}: {error}"));
            return;
        }
        self.error = None;
        self.busy = Some((label, slot));
    }

    fn reload(&mut self) {
        let Some(home) = self.home.clone() else {
            self.error = Some("HOME is not set, so the config cannot be found".to_owned());
            return;
        };
        self.spawn("listing".to_owned(), move || match manage::list(&home) {
            Ok(rows) => Outcome::Rows("listed".to_owned(), rows),
            Err(error) => Outcome::Failed(error),
        });
    }

    fn run(&mut self, ask: Ask) {
        let Some(home) = self.home.clone() else {
            self.error = Some("HOME is not set, so the config cannot be found".to_owned());
            return;
        };
        let label = format!("{} {}", verb(&ask.action), ask.id);
        self.spawn(label, move || {
            let done = manage::act(
                &home,
                &ask.kind,
                &ask.id,
                &ask.action,
                ask.target.as_deref(),
            );
            match done {
                Ok(rows) => Outcome::Rows(format!("{} {}: done", verb(&ask.action), ask.id), rows),
                Err(error) => Outcome::Failed(error),
            }
        });
    }

    fn apply(&mut self, step: Step) {
        match step {
            Step::Run(ask) => self.run(ask),
            Step::Confirm(ask, why) => {
                self.note = confirm_text(&ask, &why);
                self.confirm = Some(ask);
            }
            Step::Refuse(why) => self.error = Some(why),
        }
    }

    fn toggle_mcp(&mut self) {
        let Some(home) = self.home.clone() else {
            return;
        };
        let now = !mcp_page::enabled(&home);
        match mcp_page::set_enabled(&home, now) {
            Ok(()) => {
                self.note = format!("mcp.enabled is now {}", if now { "on" } else { "off" });
                self.reload();
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub fn poll(&mut self) -> bool {
        let Some((_, slot)) = &self.busy else {
            return false;
        };
        let Some(outcome) = slot.lock().ok().and_then(|mut guard| guard.take()) else {
            return false;
        };
        self.busy = None;
        match outcome {
            Outcome::Rows(note, rows) => {
                self.note = note;
                self.rows = Some(rows);
                self.selected = self.selected.min(self.shown().len().saturating_sub(1));
            }
            Outcome::Failed(error) => self.error = Some(error),
        }
        true
    }

    fn tabs(&self, theme: &Theme) -> Line<'static> {
        let chip = |label: &str, on: bool| {
            if on {
                Span::styled(
                    format!(" {label} "),
                    Style::default()
                        .fg(theme.text)
                        .bg(theme.selection_bg())
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled(format!(" {label} "), theme.dim_style())
            }
        };
        let mut spans = vec![chip("Plugins", !self.mcp), chip("MCP", self.mcp)];
        if let Some((label, _)) = &self.busy {
            spans.push(Span::styled(format!(" · {label}…"), theme.accent_style()));
        } else if !self.note.is_empty() {
            spans.push(Span::styled(format!(" · {}", self.note), theme.dim_style()));
        }
        Line::from(spans)
    }
}

impl BottomView for ManagePage {
    fn lines(&self, width: usize, theme: &Theme) -> Vec<Line<'static>> {
        let mut out = vec![self.tabs(theme)];
        if let Some(error) = &self.error {
            out.push(Line::styled(
                format!(" ✕ {}", crate::popup::one_line(error)),
                Style::default().fg(theme.error),
            ));
        }
        let rows = self.shown();
        if self.rows.is_none() {
            out.push(Line::styled(" listing…", theme.dim_style()));
        } else if rows.is_empty() {
            out.push(Line::styled(
                if self.mcp {
                    " no servers listed · t turns mcp.enabled on, a adds one"
                } else {
                    " nothing here"
                },
                theme.dim_style(),
            ));
        }
        for (index, row) in rows.iter().enumerate() {
            let chosen = index == self.selected;
            let style = if chosen {
                theme.accent_style().add_modifier(Modifier::BOLD)
            } else {
                theme.muted_style()
            };
            out.push(Line::from(vec![
                Span::styled(if chosen { " ▸ " } else { "   " }.to_owned(), style),
                Span::styled(format!("{:<18}", clip(&row.id, 17)), style),
                Span::styled(
                    clip(&value(row), width.saturating_sub(24)),
                    theme.muted_style(),
                ),
            ]));
        }
        if let Some(row) = rows.get(self.selected) {
            out.push(Line::styled(
                format!("   {}", clip(&help(row), width.saturating_sub(4))),
                theme.dim_style(),
            ));
        }
        if let Some(wizard) = &self.wizard {
            for (index, text) in wizard.header().into_iter().enumerate() {
                let style = if text.contains('✕') {
                    Style::default().fg(theme.error)
                } else if index == 0 {
                    theme.accent_style().add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text)
                };
                out.push(Line::styled(clip(&text, width), style));
            }
            for (index, (label, help)) in wizard.rows().into_iter().enumerate() {
                let chosen = index == wizard.cursor;
                let style = if chosen {
                    theme.accent_style().add_modifier(Modifier::BOLD)
                } else {
                    theme.muted_style()
                };
                let mark = if chosen { " ▸ " } else { "   " };
                out.push(Line::styled(format!("{mark}{label}"), style));
                if chosen {
                    out.push(Line::styled(
                        clip(&format!("     {help}"), width),
                        theme.dim_style(),
                    ));
                }
            }
            out.push(Line::styled(clip(wizard.hint(), width), theme.dim_style()));
            return out;
        }
        for hint in hints(self.mcp) {
            out.push(Line::styled(clip(hint, width), theme.dim_style()));
        }
        out
    }

    fn handle_key(&mut self, key: &SingleKey) -> PopupResult {
        if let Some(ask) = self.confirm.take() {
            self.note.clear();
            if matches!(key.code, KeyCodeValue::Char('y') | KeyCodeValue::Enter) {
                self.run(ask);
            }
            return PopupResult::Open;
        }
        if let Some(wizard) = &mut self.wizard {
            match wizard.key(key.code) {
                crate::wizard::Move::Stay => {}
                crate::wizard::Move::Cancel => self.wizard = None,
                crate::wizard::Move::Add(ask) => {
                    self.wizard = None;
                    self.run(ask);
                }
            }
            return PopupResult::Open;
        }
        let last = self.shown().len().saturating_sub(1);
        match key.code {
            KeyCodeValue::Esc if self.busy.is_none() => return PopupResult::Close,
            KeyCodeValue::Esc => {}
            KeyCodeValue::Up | KeyCodeValue::Char('k') => {
                self.selected = self.selected.saturating_sub(1);
            }
            KeyCodeValue::Down | KeyCodeValue::Char('j') => {
                self.selected = self.selected.saturating_add(1).min(last);
            }
            KeyCodeValue::Left | KeyCodeValue::Right | KeyCodeValue::Tab => {
                self.mcp = !self.mcp;
                self.selected = 0;
            }
            _ if self.busy.is_some() => {}
            KeyCodeValue::Enter => {
                let action = self.selected_row().and_then(primary_action);
                if let Some(action) = action {
                    self.apply(step(self.selected_row(), action));
                }
            }
            KeyCodeValue::Char('R') => self.reload(),
            KeyCodeValue::Char('t') if self.mcp => self.toggle_mcp(),
            KeyCodeValue::Char('a') if self.mcp => {
                self.wizard = Some(crate::wizard::Wizard::default())
            }
            KeyCodeValue::Char(letter) => {
                if let Some(action) = key_action(letter, self.selected_row()) {
                    self.apply(step(self.selected_row(), action));
                }
            }
            _ => {}
        }
        PopupResult::Open
    }
}
