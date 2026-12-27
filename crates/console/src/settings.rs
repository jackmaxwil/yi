//! The settings pane: the focused session's live options, every config default the daemon
//! serves, and the key table, a tab each.
use agent_client_protocol_schema::v2 as acp;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;
use yi_tui::colors::Theme;
use yi_tui::theme_file::{BUILT_IN, ground_id, is_theme_row};
use yi_types::settings::{
    SettingKind, SettingRow, TABS, off_when_unset, pane_edits, primary_model_id,
};

use crate::model::SessionId;

pub(crate) mod ext;
mod models;
mod search;
mod tabs;
use search::{list_height, list_span, listed};
use tabs::{strip, tab_bar};

pub const KEYS: usize = TABS.len();
pub const PLUGINS: usize = KEYS + 1;
pub const MCP: usize = KEYS + 2;
pub const PROVIDERS: usize = MCP + 1;

pub fn tab_name(tab: usize) -> &'static str {
    match tab {
        KEYS => "Keys",
        PLUGINS => "Plugins",
        MCP => "MCP",
        PROVIDERS => "Providers",
        n => TABS.get(n).copied().unwrap_or("?"),
    }
}

pub enum Edit {
    Pick { options: Vec<String>, cursor: usize },
    Type(String),
    Search { query: String, cursor: usize },
}

pub struct Settings {
    pub tab: usize,
    pub cursor: usize,
    pub session: Option<SessionId>,
    /// `None` until the daemon answers `_yi/settings`.
    pub rows: Option<Vec<SettingRow>>,
    pub edit: Option<Edit>,
    pub status: Option<String>,
    /// `~/.yi/themes`, listed beside the shipped themes each time a theme row opens.
    pub themes: Option<std::path::PathBuf>,
    /// `None` until the daemon answers `_yi/ext_list`.
    pub manage: Option<Vec<yi_types::manage::ManageRow>>,
    pub confirm: Option<ext::Ask>,
    pub wizard: Option<yi_tui::wizard::Wizard>,
    /// What an action in flight is doing, shown until its reply.
    pub busy: Option<String>,
    /// Each engine's state as `_yi/local` last answered, keyed by engine name.
    pub engines: Vec<Value>,
    /// Every `provider/id` the daemon's last `_yi/settings` answer offered to a model search.
    pub models: Vec<String>,
    /// Providers whose model list the daemon did not have yet, as that answer named them.
    pub asking: Vec<String>,
    /// The Models tab shows its tuning rows below the cards.
    pub advanced: bool,
}

impl Settings {
    pub fn new(session: Option<SessionId>, tab: usize) -> Self {
        Self {
            tab,
            cursor: 0,
            session,
            rows: None,
            edit: None,
            status: None,
            themes: None,
            manage: None,
            confirm: None,
            wizard: None,
            busy: None,
            engines: Vec::new(),
            models: Vec::new(),
            asking: Vec::new(),
            advanced: false,
        }
    }

    fn tab_rows(&self) -> Vec<&SettingRow> {
        let name = tab_name(self.tab);
        if name == models::TAB {
            return models::rows(self);
        }
        self.rows
            .iter()
            .flatten()
            .filter(|row| row.tab == name)
            .collect()
    }
}

/// A theme painted from an open list, and the palette any close but a save puts back.
pub struct ThemePreview {
    pub restore: Theme,
    pub pane: crate::layout::PaneId,
    pub id: String,
    pub shown: String,
    pub warned: bool,
    /// Enter sent the save; the palette now waits on the daemon's answer, not on the list.
    pub saving: bool,
}

/// What a key asks the app to send; the pane itself only moves its cursor and edit.
pub enum Intent {
    None,
    SaveDefault {
        id: String,
        value: Value,
    },
    SetSession {
        config_id: String,
        value: String,
    },
    PreviewTheme {
        id: String,
        name: String,
    },
    RestoreTheme,
    Note(String),
    LoadManage,
    Manage(ext::Ask),
    Paste {
        id: String,
        key: String,
    },
    /// An engine verb for `_yi/local`: `status`, `install splash`, `start mlx <model>`, …
    Local(String),
}

pub const LOCAL_TAB: &str = "Local";

fn current_of(option: &acp::SessionConfigOption) -> String {
    match &option.kind {
        acp::SessionConfigKind::Select(select) => select.current_value.0.to_string(),
        _ => String::new(),
    }
}

fn default_of(config_id: &str) -> Option<&'static str> {
    match config_id {
        "model" => Some("model"),
        "thought_level" => Some("thinking"),
        "mode" => Some("permissions.mode"),
        _ => None,
    }
}

fn option_for<'a>(
    row: &str,
    options: &'a [acp::SessionConfigOption],
) -> Option<&'a acp::SessionConfigOption> {
    options
        .iter()
        .find(|option| default_of(&option.config_id.0) == Some(row))
}
/// `models.primary` wins over `model` when both are set, so a default model goes where it reads.
fn primary_over<'a>(settings: &Settings, id: &'a str) -> &'a str {
    let primary = settings
        .rows
        .iter()
        .flatten()
        .any(|row| row.id == "models.primary" && !row.value.is_null());
    if id == "model" {
        primary_model_id(primary)
    } else {
        id
    }
}
pub(crate) fn count(settings: &Settings) -> usize {
    match settings.tab {
        KEYS => crate::keys::CHORDS.len(),
        PLUGINS | MCP | PROVIDERS => ext::len(settings),
        _ => settings.tab_rows().len(),
    }
}

fn waiting(settings: &Settings) -> bool {
    match settings.tab {
        KEYS => false,
        PLUGINS | MCP | PROVIDERS => settings.wizard.is_none() && settings.manage.is_none(),
        _ => settings.rows.is_none(),
    }
}

fn typed(kind: &SettingKind, text: &str) -> Result<Value, String> {
    match kind {
        SettingKind::Number { .. } => serde_json::from_str::<serde_json::Number>(text.trim())
            .map(Value::Number)
            .map_err(|_| format!("{text:?} is not a number")),
        SettingKind::List => Ok(listed_value(text)),
        SettingKind::Json => serde_json::from_str::<Value>(text.trim())
            .map_err(|error| format!("{text:?} is not JSON: {error}")),
        _ => Ok(Value::String(text.to_owned())),
    }
}

fn listed_value(text: &str) -> Value {
    if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text.trim()) {
        return Value::Array(items);
    }
    let items = yi_types::settings::comma_list(text);
    if items.is_empty() {
        Value::Null
    } else {
        Value::Array(items.into_iter().map(Value::String).collect())
    }
}

fn listed_text(value: &Value) -> String {
    match value.as_array() {
        Some(items) if items.iter().all(Value::is_string) => shown_value(value),
        _ => value.to_string(),
    }
}

/// The control a press works: a key opens a choice's picker, a click steps to the next value and
/// saves it, so no setting on the page needs a key.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    Key,
    Click,
}

fn theme_row(settings: &Settings) -> Option<String> {
    let rows = settings.tab_rows();
    let row = rows.get(settings.cursor)?;
    is_theme_row(&row.id).then(|| row.id.clone())
}

pub(crate) fn theme_list_open(settings: &Settings) -> Option<String> {
    theme_row(settings).filter(|_| matches!(settings.edit, Some(Edit::Pick { .. })))
}

/// The value a press moves a choice to: the one after the current, wrapping.
fn stepped(picks: &[String], current: &str) -> Option<String> {
    if picks.len() < 2 {
        return None;
    }
    let at = picks
        .iter()
        .position(|pick| pick == current)
        .map_or(0, |at| at.saturating_add(1) % picks.len());
    picks.get(at).cloned()
}

pub fn key(settings: &mut Settings, key: KeyEvent, options: &[acp::SessionConfigOption]) -> Intent {
    let rows = count(settings);
    match settings.edit.take() {
        Some(Edit::Pick {
            options: picks,
            cursor,
        }) => {
            let len = picks.len().max(1);
            let (next, chosen) = match key.code {
                KeyCode::Up => (
                    Some(cursor.checked_sub(1).unwrap_or(len.saturating_sub(1))),
                    None,
                ),
                KeyCode::Down => (Some(cursor.saturating_add(1) % len), None),
                KeyCode::Enter => (None, picks.get(cursor).cloned()),
                KeyCode::Esc => (None, None),
                _ => (Some(cursor), None),
            };
            let theme = theme_row(settings);
            if let Some(cursor) = next {
                let name = picks.get(cursor).cloned();
                settings.edit = Some(Edit::Pick {
                    options: picks,
                    cursor,
                });
                return match (theme, name) {
                    (Some(id), Some(name)) => Intent::PreviewTheme { id, name },
                    _ => Intent::None,
                };
            }
            return match (theme, chosen) {
                (Some(_), None) => Intent::RestoreTheme,
                (Some(_), Some(choice)) if choice == BUILT_IN => {
                    commit(settings, options, Value::Null)
                }
                (_, Some(choice)) => commit(settings, options, Value::String(choice)),
                (None, None) => Intent::None,
            };
        }
        Some(Edit::Search { query, cursor }) => {
            return search::key(settings, key, options, (query, cursor));
        }
        Some(Edit::Type(mut text)) => {
            match key.code {
                KeyCode::Enter => return commit_typed(settings, options, &text),
                KeyCode::Esc => return Intent::None,
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Char(ch) => text.push(ch),
                _ => {}
            }
            settings.edit = Some(Edit::Type(text));
            return Intent::None;
        }
        None => {}
    }
    if let Some(intent) = ext::key(settings, key) {
        return intent;
    }
    if tab_name(settings.tab) == LOCAL_TAB
        && let Some(intent) = ext::engine_key(settings, key.code)
    {
        return intent;
    }
    match key.code {
        KeyCode::Left | KeyCode::Right => {
            let tabs = PROVIDERS.saturating_add(1);
            settings.tab = if key.code == KeyCode::Right {
                settings.tab.saturating_add(1) % tabs
            } else {
                settings.tab.checked_sub(1).unwrap_or(PROVIDERS)
            };
            settings.cursor = 0;
            ext::entered(settings)
        }
        KeyCode::Char(digit @ '1'..='9') => {
            let tab = usize::from(u8::try_from(digit).unwrap_or(b'1') - b'1');
            if tab > PROVIDERS {
                return Intent::None;
            }
            settings.tab = tab;
            settings.cursor = 0;
            ext::entered(settings)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            settings.cursor = settings.cursor.saturating_sub(1);
            Intent::None
        }
        KeyCode::Char('j') | KeyCode::Down => {
            settings.cursor = settings
                .cursor
                .saturating_add(1)
                .min(rows.saturating_sub(1));
            Intent::None
        }
        KeyCode::Char('a') if models::active(settings) => {
            settings.advanced = !settings.advanced;
            settings.cursor = settings.cursor.min(count(settings).saturating_sub(1));
            Intent::None
        }
        KeyCode::Enter => begin(settings, options, How::Key),
        KeyCode::Char(' ') => begin(settings, options, How::Click),
        KeyCode::Char('u') if settings.tab != KEYS => {
            let Some(row) = settings.tab_rows().get(settings.cursor).copied() else {
                return Intent::None;
            };
            match control(row) {
                Control::Note => in_config(row),
                Control::Step
                | Control::Pick(_)
                | Control::Theme
                | Control::Edit
                | Control::Model => commit(settings, options, Value::Null),
            }
        }
        KeyCode::Char('d') if settings.tab != KEYS && !ext::is_ext(settings.tab) => {
            let rows = settings.tab_rows();
            let Some(row) = rows.get(settings.cursor).copied() else {
                return Intent::None;
            };
            let value = option_for(&row.id, options)
                .map(|option| Value::String(current_of(option)))
                .unwrap_or_else(|| effective(settings, row).clone());
            Intent::SaveDefault {
                id: primary_over(settings, &row.id).to_owned(),
                value,
            }
        }
        _ => Intent::None,
    }
}

/// A press on row `row`: the pane focuses it and works its control, so no setting needs a key.
pub(crate) fn click(
    settings: &mut Settings,
    row: usize,
    options: &[acp::SessionConfigOption],
) -> Intent {
    if ext::is_ext(settings.tab) {
        (settings.edit, settings.status) = (None, None);
        return ext::click(settings, row);
    }
    settings.cursor = row;
    (settings.edit, settings.status) = (None, None);
    begin(settings, options, How::Click)
}

fn begin(settings: &mut Settings, options: &[acp::SessionConfigOption], how: How) -> Intent {
    if settings.tab == KEYS || ext::is_ext(settings.tab) {
        return Intent::None;
    }
    if let Some(engine) = ext::engine_row(settings) {
        let model = ext::engine_state(settings, engine)
            .and_then(|s| s.get("model"))
            .and_then(Value::as_str);
        settings.edit = Some(Edit::Type(model.unwrap_or_default().to_owned()));
        return Intent::None;
    }
    let Some(row) = settings
        .tab_rows()
        .get(settings.cursor)
        .map(|row| (*row).clone())
    else {
        return Intent::None;
    };
    match control(&row) {
        Control::Step => {
            let on = if row.value.is_null() {
                &row.default
            } else {
                &row.value
            };
            commit(settings, options, Value::Bool(on != &Value::Bool(true)))
        }
        Control::Theme => {
            let current = row.value.as_str().unwrap_or(BUILT_IN);
            let picks = yi_tui::theme_file::list(settings.themes.as_deref());
            let cursor = picks.iter().position(|pick| pick == current).unwrap_or(0);
            settings.edit = Some(Edit::Pick {
                options: picks,
                cursor,
            });
            Intent::None
        }
        Control::Pick(picks) => {
            let current = row.value.as_str().unwrap_or_default();
            if how == How::Click {
                return stepped(picks, current).map_or(Intent::None, |value| {
                    commit(settings, options, Value::String(value))
                });
            }
            let cursor = picks.iter().position(|pick| pick == current).unwrap_or(0);
            settings.edit = Some(Edit::Pick {
                options: picks.to_vec(),
                cursor,
            });
            Intent::None
        }
        Control::Model => {
            settings.edit = Some(Edit::Search {
                query: String::new(),
                cursor: 0,
            });
            Intent::None
        }
        Control::Edit => {
            let value = if row.value.is_null() {
                &row.default
            } else {
                &row.value
            };
            let text = match &row.kind {
                _ if value.is_null() => String::new(),
                SettingKind::List | SettingKind::Json if pane_edits(&row.id) => listed_text(value),
                _ => shown_value(value),
            };
            settings.edit = Some(Edit::Type(text));
            Intent::None
        }
        Control::Note => in_config(&row),
    }
}

fn in_config(row: &SettingRow) -> Intent {
    Intent::Note(format!("{} is edited in ~/.yi/config.json", row.id))
}

fn commit(settings: &Settings, options: &[acp::SessionConfigOption], value: Value) -> Intent {
    let rows = settings.tab_rows();
    let Some(row) = rows.get(settings.cursor) else {
        return Intent::None;
    };
    let id = primary_over(settings, &row.id).to_owned();
    match (option_for(&row.id, options), value) {
        (Some(option), Value::String(value)) if settings.session.is_some() => Intent::SetSession {
            config_id: option.config_id.0.to_string(),
            value,
        },
        (_, value) => Intent::SaveDefault { id, value },
    }
}

fn commit_typed(settings: &Settings, options: &[acp::SessionConfigOption], text: &str) -> Intent {
    if settings.tab == PROVIDERS {
        return ext::commit_paste(settings, text);
    }
    if let Some(engine) = ext::engine_row(settings) {
        return match text.split_whitespace().collect::<Vec<_>>().as_slice() {
            [model] => Intent::Local(format!("model {engine} {model}")),
            _ => Intent::Note("a model is one word: owner/repo[:variant] or a path".to_owned()),
        };
    }
    let Some(row) = settings
        .tab_rows()
        .get(settings.cursor)
        .map(|row| (*row).clone())
    else {
        return Intent::None;
    };
    if text.trim().is_empty() {
        return commit(settings, options, Value::Null);
    }
    match typed(&row.kind, text) {
        Ok(value) => commit(settings, options, value),
        Err(why) => Intent::Note(why),
    }
}

fn shown(row: &SettingRow) -> String {
    let entries =
        matches!(&row.kind, SettingKind::List | SettingKind::Json) && !pane_edits(&row.id);
    match (&row.value, &row.default) {
        (Value::Number(count), _) if entries => format!("{count} entries"),
        (Value::Null, _) if is_theme_row(&row.id) => BUILT_IN.to_owned(),
        (Value::Null, _) if off_when_unset(&row.id).is_some() => "⚠ not set".to_owned(),
        (Value::Null, default) if !default.is_null() => {
            format!("{} (default)", shown_value(default))
        }
        (value, _) => shown_value(value),
    }
}

fn shown_value(value: &Value) -> String {
    match value {
        Value::Null => "unset".to_owned(),
        Value::Bool(true) => "on".to_owned(),
        Value::Bool(false) => "off".to_owned(),
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map_or_else(|| item.to_string(), str::to_owned)
            })
            .collect::<Vec<_>>()
            .join(", "),
        other => other.to_string(),
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Control<'a> {
    Step,
    Pick(&'a [String]),
    Theme,
    Edit,
    Model,
    Note,
}

fn control(row: &SettingRow) -> Control<'_> {
    if is_theme_row(&row.id) {
        return Control::Theme;
    }
    match &row.kind {
        SettingKind::Toggle => Control::Step,
        SettingKind::Choice { options } => Control::Pick(options),
        SettingKind::Model => Control::Model,
        SettingKind::Number { .. } | SettingKind::Text => Control::Edit,
        SettingKind::List | SettingKind::Json if pane_edits(&row.id) => Control::Edit,
        SettingKind::List | SettingKind::Json | SettingKind::Other(_) => Control::Note,
    }
}

fn clip(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count <= width {
        return format!("{text:<width$}");
    }
    let kept: String = text.chars().take(width.saturating_sub(1)).collect();
    format!("{kept}…")
}

/// A click target of the pane: a tab, or a row, so the drawing and the hit table are one table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Tab(usize),
    Row(usize),
}

/// (rect, pane, target) of every click target of every settings pane on screen.
pub(crate) fn hits(
    app: &crate::app::App,
    panes: &[crate::render::PaneView],
) -> Vec<(Rect, crate::layout::PaneId, Target)> {
    let mut hits = Vec::new();
    for view in panes {
        let Some(crate::model::PaneContent::Settings(settings)) =
            app.state.panes.get(&view.id).map(|pane| &pane.content)
        else {
            continue;
        };
        for (rect, target) in targets(settings, view.rect.inner(view.margin)) {
            hits.push((rect, view.id, target));
        }
    }
    hits
}

/// Where every target sits inside the pane: the strip's tabs, then every row the frame draws.
pub(crate) fn targets(settings: &Settings, inner: Rect) -> Vec<(Rect, Target)> {
    let mut out = Vec::new();
    let mut x = 0_u16;
    for (text, tab) in strip(settings, usize::from(inner.width)) {
        let cells = u16::try_from(Line::raw(text).width()).unwrap_or(u16::MAX);
        out.extend(tab.map(|tab| {
            let rect = Rect::new(inner.x.saturating_add(x), inner.y, cells, 1).intersection(inner);
            (rect, Target::Tab(tab))
        }));
        x = x.saturating_add(cells);
    }
    if matches!(settings.edit, Some(Edit::Search { .. })) {
        return out;
    }
    let visible_rows: Vec<(usize, usize)> = if models::active(settings) {
        let (slots, first, room) = models::window(
            settings,
            usize::from(inner.width),
            usize::from(inner.height),
        );
        slots
            .into_iter()
            .skip(first)
            .take(room)
            .enumerate()
            .filter_map(|(offset, row)| row.map(|row| (offset, row)))
            .collect()
    } else {
        let total = count(settings);
        let (first, room) = window(settings, usize::from(inner.height));
        let listed = list_height(settings);
        (first..total.min(first.saturating_add(room)))
            .map(|row| {
                (
                    row.saturating_sub(first)
                        .saturating_add(if row > settings.cursor { listed } else { 0 }),
                    row,
                )
            })
            .collect()
    };
    let header = settings
        .wizard
        .as_ref()
        .map_or(0, |_| yi_tui::wizard::HEADER_LINES);
    let top = inner
        .y
        .saturating_add(2)
        .saturating_add(u16::try_from(header).unwrap_or(0));
    for (offset, row) in visible_rows {
        let offset = u16::try_from(offset).unwrap_or(u16::MAX);
        out.push((
            Rect::new(inner.x, top.saturating_add(offset), inner.width, 1).intersection(inner),
            Target::Row(row),
        ));
    }
    out
}

/// (label, value, when it applies, help, default state, control) of every row on the current tab.
pub(crate) type Shown<'a> = (String, String, String, String, bool, Control<'a>);

fn shown_rows<'a>(
    settings: &'a Settings,
    options: &[acp::SessionConfigOption],
    cmd: bool,
) -> Vec<Shown<'a>> {
    match settings.tab {
        KEYS => crate::keys::CHORDS
            .iter()
            .map(|chord| {
                let prefix = if chord.prefix.is_empty() {
                    String::new()
                } else {
                    format!("ctrl+b {}", chord.prefix)
                };
                (
                    chord.what.to_owned(),
                    chord.key(cmd).to_owned(),
                    prefix,
                    String::new(),
                    false,
                    Control::Note,
                )
            })
            .collect(),
        PLUGINS | MCP | PROVIDERS => ext::shown(settings),
        _ => settings
            .tab_rows()
            .into_iter()
            .map(|row| match yi_types::config::local_engine_of(&row.id) {
                Some(engine) => ext::engine_shown_row(settings, row, engine),
                None => {
                    let mut plain = plain_shown(row);
                    if let Some(live) = live_of(settings, options, row) {
                        plain.1 = live;
                        plain.2 = "this session".to_owned();
                    }
                    plain
                }
            })
            .collect(),
    }
}

fn plain_shown(row: &SettingRow) -> Shown<'_> {
    (
        row.label.clone(),
        shown(row),
        yi_tui::manage::applies_text(row.applies).to_owned(),
        format!(
            "{} · {} · applies {}{}",
            row.id,
            row.help,
            yi_tui::manage::applies_text(row.applies),
            off_when_unset(&row.id)
                .filter(|_| row.value.is_null())
                .map_or_else(String::new, |effect| format!(" · unset: {effect}")),
        ),
        row.value.is_null() || row.value == row.default,
        control(row),
    )
}

fn effective<'a>(settings: &'a Settings, row: &'a SettingRow) -> &'a Value {
    if row.id != models::MAIN {
        return &row.value;
    }
    settings
        .rows
        .iter()
        .flatten()
        .find(|other| other.id == models::PRIMARY && !other.value.is_null())
        .map_or(&row.value, |primary| &primary.value)
}
pub(super) fn live_of(
    settings: &Settings,
    options: &[acp::SessionConfigOption],
    row: &SettingRow,
) -> Option<String> {
    let option = option_for(&row.id, options).filter(|_| settings.session.is_some())?;
    let live = current_of(option);
    (live != effective(settings, row).as_str().unwrap_or_default()).then_some(live)
}

/// The pane's lines; `options` is the session's, `visible` its text rows.
pub fn view(
    settings: &Settings,
    options: &[acp::SessionConfigOption],
    cmd: bool,
    width: usize,
    visible: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let mut lines = vec![
        tab_bar(settings, width, theme),
        Line::styled("─".repeat(width), theme.dim_style()),
    ];
    if models::active(settings) {
        lines.extend(models::body(settings, options, theme, width, visible));
        return lines;
    }
    for (index, text) in settings.wizard.iter().flat_map(|w| w.header()).enumerate() {
        let style = match (index, text.contains('✕')) {
            (_, true) => Style::default().fg(theme.error),
            (0, _) => theme.accent_style().add_modifier(Modifier::BOLD),
            _ => Style::default().fg(theme.text),
        };
        lines.push(Line::styled(text, style));
    }
    let rows = shown_rows(settings, options, cmd);
    let (first, room) = window(settings, visible);
    if waiting(settings) {
        lines.push(Line::styled(
            " asking the daemon for the config…",
            theme.dim_style(),
        ));
    } else if rows.is_empty() {
        let empty = match settings.tab {
            PLUGINS | MCP | PROVIDERS => ext::empty(settings),
            _ => " nothing here",
        };
        lines.push(Line::styled(empty, theme.dim_style()));
    }
    let tail = if width >= 60 { 14 } else { 0 };
    let value = if settings.tab == KEYS {
        14
    } else {
        width.saturating_sub(4) / 3
    };
    let label = width.saturating_sub(value.saturating_add(tail).saturating_add(1));
    for (index, (name, shown, applies, _, at_default, _)) in
        rows.iter().enumerate().skip(first).take(room)
    {
        let chosen = index == settings.cursor;
        let marker = if chosen { "▸ " } else { "  " };
        let editing = chosen
            .then_some(settings.edit.as_ref())
            .flatten()
            .filter(|_| !ext::is_ext(settings.tab) || settings.tab == PROVIDERS);
        let shown = match editing {
            Some(Edit::Type(text)) if settings.tab == PROVIDERS => {
                format!("{}▌", "*".repeat(text.chars().count()))
            }
            Some(Edit::Type(text)) => format!("{text}▌"),
            Some(Edit::Search { query, .. }) => format!("search: {query}▌"),
            Some(Edit::Pick { options, cursor }) => options
                .get(*cursor)
                .map_or_else(String::new, |pick| format!("‹ {pick} ›")),
            None => shown.clone(),
        };
        let bar = if chosen {
            Style::default().bg(theme.selection_bg())
        } else {
            Style::default()
        };
        let label_style = if chosen {
            bar.fg(theme.text).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };
        let value_style = if editing.is_some() {
            bar.fg(theme.accent).add_modifier(Modifier::BOLD)
        } else if *at_default {
            bar.patch(theme.dim_style())
        } else {
            bar.fg(theme.teal)
        };
        let mut spans = vec![
            Span::styled(
                format!(" {marker}{}", clip(name, label.saturating_sub(3))),
                label_style,
            ),
            Span::styled(clip(&shown, value), value_style),
            Span::styled(clip(applies, tail), bar.patch(theme.dim_style())),
        ];
        let used: usize = spans.iter().map(|span| span.content.chars().count()).sum();
        spans.push(Span::styled(" ".repeat(width.saturating_sub(used)), bar));
        lines.push(Line::from(spans));
        if let (true, Some((start, shown, total))) = (chosen, list_span(settings)) {
            lines.extend(listed(settings, start, shown, theme));
            if shown < total {
                let more = format!(
                    "        … {} more · ↑↓ to reach",
                    total.saturating_sub(shown)
                );
                lines.push(Line::styled(more, theme.dim_style()));
            }
        }
    }
    if rows.len() > room {
        lines.push(Line::styled(
            format!(
                " […] rows {}-{} of {}",
                first.saturating_add(1),
                first.saturating_add(room).min(rows.len()),
                rows.len()
            ),
            theme.dim_style(),
        ));
    }
    lines.push(Line::default());
    let help = rows
        .get(settings.cursor)
        .map_or("", |(_, _, _, help, _, _)| help.as_str());
    lines.extend(
        yi_tui::wrap::wrap_line(&Line::raw(help), width.saturating_sub(1), " ")
            .into_iter()
            .take(3),
    );
    if let Some(busy) = &settings.busy {
        lines.push(Line::styled(
            format!(" working: {busy}…"),
            theme.dim_style(),
        ));
    }
    if let Some(status) = &settings.status {
        lines.push(Line::styled(
            format!(" {status}"),
            Style::default().fg(theme.warning),
        ));
    }
    let listing = theme_list_open(settings).map(|id| id == ground_id(theme.dark));
    let control = rows
        .get(settings.cursor)
        .map_or(Control::Note, |(_, _, _, _, _, control)| *control);
    if let Some(wizard) = &settings.wizard {
        lines.push(Line::styled(wizard.hint(), theme.dim_style()));
        return lines;
    }
    if ext::is_ext(settings.tab) && settings.edit.is_none() {
        let [first, second] = ext::hints(settings.tab);
        lines.push(Line::styled(first, theme.dim_style()));
        lines.push(Line::styled(second, theme.dim_style()));
        return lines;
    }
    let on_session_row = settings.session.is_some()
        && settings
            .tab_rows()
            .get(settings.cursor)
            .is_some_and(|row| option_for(&row.id, options).is_some());
    let hint = match (&settings.edit, settings.tab) {
        (Some(Edit::Type(_)), _) => " type · enter save · empty unsets · esc cancel",
        (Some(Edit::Search { .. }), _) => " type to search · ↑↓ choose · enter save · esc cancel",
        (Some(Edit::Pick { .. }), _) if listing == Some(true) => {
            " ↑↓ preview · enter save · esc restore"
        }
        (Some(Edit::Pick { .. }), _) if listing == Some(false) && theme.dark => {
            " ↑↓ choose · enter saves it for a light terminal · esc cancel"
        }
        (Some(Edit::Pick { .. }), _) if listing == Some(false) => {
            " ↑↓ choose · enter saves it for a dark terminal · esc cancel"
        }
        (Some(Edit::Pick { .. }), _) => " ↑↓ choose · enter save · esc cancel",
        (None, KEYS) => " ↑↓ move · ←→ tab",
        (None, _) if ext::engine_row(settings).is_some() => {
            " enter model · i install · s start/stop · x remove"
        }
        (None, _) if on_session_row => " ↑↓ move · ←→ tab · enter this session · d make default",
        (None, _) => match control {
            Control::Step => " ↑↓ move · ←→ tab · space toggle · u unset",
            Control::Pick(_) | Control::Theme => {
                " ↑↓ move · ←→ tab · space next · enter pick · u unset"
            }
            Control::Edit => " ↑↓ move · ←→ tab · enter edit · u unset",
            Control::Model => " ↑↓ move · ←→ tab · enter search models · u unset",
            Control::Note => " ↑↓ move · ←→ tab · enter config.json",
        },
    };
    lines.push(Line::styled(hint, theme.dim_style()));
    lines
}

/// The row window `view` draws and a press resolves against: the first row and how many fit.
fn window(settings: &Settings, visible: usize) -> (usize, usize) {
    let wizard = settings
        .wizard
        .as_ref()
        .map_or(0, |_| yi_tui::wizard::HEADER_LINES);
    let reserved = if ext::is_ext(settings.tab) { 10 } else { 8 } + wizard;
    let room = visible
        .saturating_sub(reserved)
        .saturating_sub(list_height(settings))
        .max(1);
    (crate::panes::first_row(settings.cursor, room), room)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yi_tui::colors::ColorTier;

    fn a_row(id: &str, kind: SettingKind, value: Value) -> SettingRow {
        SettingRow {
            id: id.to_owned(),
            label: id.to_owned(),
            tab: "Tools".to_owned(),
            help: String::new(),
            kind,
            applies: yi_types::settings::Applies::Live,
            value,
            default: Value::Null,
        }
    }

    /// A row the pane cannot edit points at config.json: its value must not leave the daemon.
    #[test]
    fn a_list_or_json_row_is_edited_unless_its_value_must_not_leave_the_daemon() {
        let edited = |id: &str, kind: SettingKind| {
            matches!(control(&a_row(id, kind, Value::Null)), Control::Edit)
        };
        assert!(edited("permissions.allow", SettingKind::List));
        assert!(edited("open", SettingKind::Json));
        assert!(!edited("keys", SettingKind::Json));
        assert!(!edited("local.splash", SettingKind::Json));
    }

    /// The box a person opens on a row they never set is the value in effect, not an empty one.
    #[test]
    fn an_edit_opens_on_the_default_when_nothing_is_stored() {
        use ratatui::crossterm::event::{KeyCode, KeyModifiers};
        let rows = yi_types::settings::rows();
        let at = rows
            .iter()
            .position(|row| row.id == "classifier.timeoutMs")
            .unwrap_or(0);
        let tab = TABS
            .iter()
            .position(|tab| *tab == rows[at].tab)
            .unwrap_or(0);
        let mut settings = Settings::new(None, tab);
        settings.rows = Some(rows);
        settings.cursor = settings
            .tab_rows()
            .iter()
            .position(|row| row.id == "classifier.timeoutMs")
            .unwrap_or(0);
        key(
            &mut settings,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &[],
        );
        assert!(matches!(&settings.edit, Some(Edit::Type(text)) if text == "1000"));
    }

    fn strip(tab: usize, width: usize) -> String {
        let theme = Theme::new(ColorTier::TrueColor, true);
        let line = tab_bar(&Settings::new(None, tab), width, &theme);
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    /// A pane narrower than the current tab's name keeps that tab whole in the drawing; its
    /// target must stop at the pane's own edge rather than reach the split and the neighbour.
    #[test]
    fn a_tab_target_never_reaches_past_its_pane() {
        let inner = Rect::new(5, 0, 6, 10);
        let hits = targets(&Settings::new(None, 1), inner);
        assert!(!hits.is_empty(), "the narrow pane lost its tab targets");
        for (rect, _) in hits {
            assert!(
                rect.x.saturating_add(rect.width) <= inner.x.saturating_add(inner.width),
                "{rect:?} reaches past the pane {inner:?}"
            );
        }
    }

    #[test]
    fn a_separator_only_list_unsets_instead_of_saving_an_empty_array() {
        for text in [",", ", ,", ""] {
            assert_eq!(typed(&SettingKind::List, text), Ok(Value::Null), "{text:?}");
        }
        assert_eq!(
            typed(&SettingKind::List, "a, b"),
            Ok(Value::Array(vec!["a".into(), "b".into()]))
        );
    }

    #[test]
    fn a_wide_strip_shows_every_tab_and_a_narrow_one_keeps_the_current_in_view() {
        let wide = strip(0, 100);
        for tab in 0..=PROVIDERS {
            assert!(wide.contains(tab_name(tab)), "{wide}");
        }
        assert!(!wide.contains('‹') && !wide.contains('›'), "{wide}");
        let narrow = strip(5, 30);
        assert!(narrow.contains(" Budget "), "{narrow}");
        assert!(
            narrow.starts_with("‹ ") && narrow.ends_with(" ›"),
            "{narrow}"
        );
        assert!(narrow.chars().count() <= 30, "{narrow}");
    }

    /// A provider list typed as "DeepInfra, Together" must save as the array OpenRouter takes,
    /// and reopen as the same text rather than as JSON.
    #[test]
    fn a_list_row_is_typed_as_comma_separated_names_and_saves_an_array() {
        use ratatui::crossterm::event::KeyModifiers;
        let press = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let mut rows = yi_types::settings::rows();
        let at = rows
            .iter()
            .position(|row| row.id == "routing.order")
            .unwrap_or(0);
        rows[at].value = serde_json::json!(["Together"]);
        let tab = TABS
            .iter()
            .position(|tab| *tab == rows[at].tab)
            .unwrap_or(0);
        let mut settings = Settings::new(None, tab);
        settings.rows = Some(rows);
        settings.advanced = true;
        settings.cursor = settings
            .tab_rows()
            .iter()
            .position(|row| row.id == "routing.order")
            .unwrap_or(0);
        assert!(matches!(
            key(&mut settings, press(KeyCode::Enter), &[]),
            Intent::None
        ));
        assert!(matches!(&settings.edit, Some(Edit::Type(text)) if text == "Together"));
        for ch in ", DeepInfra ,".chars() {
            key(&mut settings, press(KeyCode::Char(ch)), &[]);
        }
        let saved = key(&mut settings, press(KeyCode::Enter), &[]);
        assert!(matches!(
            saved,
            Intent::SaveDefault { ref id, ref value }
                if id == "routing.order" && *value == serde_json::json!(["Together", "DeepInfra"])
        ));
    }

    /// A row the daemon redacts (`keys`) must not open the comma editor on its entry count:
    /// Enter and `u` both point at config.json.
    #[test]
    fn a_redacted_list_row_points_at_config_json() -> Result<(), Box<dyn std::error::Error>> {
        use ratatui::crossterm::event::KeyModifiers;
        fn not_edited(id: &str, value: Value) -> Result<(), Box<dyn std::error::Error>> {
            let press = |code| KeyEvent::new(code, KeyModifiers::NONE);
            let mut rows = yi_types::settings::rows();
            let at = rows.iter().position(|row| row.id == id).ok_or("no row")?;
            rows[at].value = value;
            let tab = TABS
                .iter()
                .position(|tab| *tab == rows[at].tab)
                .ok_or("no tab")?;
            let mut settings = Settings::new(None, tab);
            settings.advanced = true;
            settings.rows = Some(rows);
            settings.cursor = settings
                .tab_rows()
                .iter()
                .position(|row| row.id == id)
                .ok_or("no row")?;
            let hint = view(
                &settings,
                &[],
                false,
                80,
                40,
                &Theme::new(ColorTier::TrueColor, true),
            )
            .last()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .ok_or("no hint")?;
            if tab_name(tab) == "Models" {
                assert_eq!(
                    hint.trim_end(),
                    "  ↑↓ move · ⏎ open config.json · a hide advanced · ←→ tab",
                    "{id} advertises an editor it cannot open"
                );
            } else {
                assert_eq!(
                    hint, " ↑↓ move · ←→ tab · enter config.json",
                    "{id} advertises an editor it cannot open"
                );
            }
            let opened = key(&mut settings, press(KeyCode::Enter), &[]);
            let unset = key(&mut settings, press(KeyCode::Char('u')), &[]);
            assert!(matches!(opened, Intent::Note(_)), "{id} opens an editor");
            assert!(settings.edit.is_none(), "{id} opened an editor");
            assert!(matches!(unset, Intent::Note(_)), "{id} unsets");
            Ok(())
        }
        not_edited("keys", Value::Null)?;
        not_edited("providers", serde_json::json!(1))
    }
}

#[cfg(test)]
mod local_rows {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn on_engine(id: &str, state: &str) -> Result<Settings, Box<dyn std::error::Error>> {
        let tab = TABS
            .iter()
            .position(|tab| *tab == LOCAL_TAB)
            .ok_or("no Local tab")?;
        let mut settings = Settings::new(None, tab);
        settings.rows = Some(yi_types::settings::rows());
        settings.cursor = (settings.tab_rows().iter())
            .position(|row| row.id == id)
            .ok_or("no engine row")?;
        settings.engines =
            vec![serde_json::json!({"engine": "splash", "state": state, "model": "a/b"})];
        Ok(settings)
    }

    fn verb(settings: &mut Settings, ch: char) -> Option<String> {
        match key(
            settings,
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            &[],
        ) {
            Intent::Local(args) => Some(args),
            _ => None,
        }
    }

    /// A person on the Local tab installs, starts, stops and removes an engine by one key; a
    /// stopped engine's `s` starts it and a serving one's stops it, so one key toggles.
    #[test]
    fn an_engine_row_installs_toggles_and_removes_its_engine_by_one_key() -> TestResult {
        let mut settings = on_engine("local.splash", "stopped")?;
        assert_eq!(verb(&mut settings, 'i').as_deref(), Some("install splash"));
        assert_eq!(verb(&mut settings, 's').as_deref(), Some("start splash"));
        assert_eq!(verb(&mut settings, 'x').as_deref(), Some("remove splash"));
        let mut serving = on_engine("local.splash", "serving")?;
        assert_eq!(verb(&mut serving, 's').as_deref(), Some("stop splash"));
        let shown = shown_rows(&serving, &[], false);
        let row = shown.get(serving.cursor).ok_or("no shown row")?;
        assert_eq!(row.1, "serving · a/b");
        let enter = key(
            &mut settings,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &[],
        );
        assert!(
            matches!(enter, Intent::None)
                && matches!(settings.edit, Some(Edit::Type(ref t)) if t == "a/b")
        );
        settings.edit = Some(Edit::Type("nokeepai/Inkling:Q4".to_owned()));
        let saved = key(
            &mut settings,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            &[],
        );
        assert!(
            matches!(saved, Intent::Local(ref a) if a == "model splash nokeepai/Inkling:Q4"),
            "the model went to config.json raw"
        );
        let mut toggle = on_engine("local.autoStart", "stopped")?;
        assert!(
            verb(&mut toggle, 's').is_none(),
            "a non-engine row took an engine key"
        );
        Ok(())
    }
}

#[cfg(test)]
mod theme_rows {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;
    use yi_tui::colors::ColorTier;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn press(settings: &mut Settings, code: KeyCode) -> Intent {
        key(settings, KeyEvent::new(code, KeyModifiers::NONE), &[])
    }

    fn on_dark_theme() -> Result<Settings, Box<dyn std::error::Error>> {
        let rows = yi_types::settings::rows();
        let row = rows
            .iter()
            .find(|row| row.id == "theme.dark")
            .ok_or("no theme.dark")?;
        let tab = TABS
            .iter()
            .position(|tab| *tab == row.tab)
            .ok_or("no tab")?;
        let mut settings = Settings::new(None, tab);
        settings.rows = Some(rows);
        let at = settings
            .tab_rows()
            .iter()
            .position(|row| row.id == "theme.dark");
        settings.cursor = at.ok_or("no row")?;
        Ok(settings)
    }

    fn text(line: &Line) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn a_press_below_an_open_theme_list_lands_on_the_row_drawn_there() -> TestResult {
        let mut settings = on_dark_theme()?;
        assert!(matches!(press(&mut settings, KeyCode::Enter), Intent::None));
        let theme = Theme::new(ColorTier::TrueColor, true);
        let inner = Rect::new(0, 0, 80, 40);
        let lines = view(&settings, &[], false, 80, 40, &theme);
        let labels: Vec<String> = settings
            .tab_rows()
            .iter()
            .map(|row| row.label.clone())
            .collect();
        let mut below = 0;
        for (rect, target) in targets(&settings, inner) {
            let Target::Row(row) = target else { continue };
            let drawn = lines.get(usize::from(rect.y)).map(text).unwrap_or_default();
            let label = labels.get(row).ok_or("a target past the rows")?;
            assert!(
                drawn.contains(label.as_str()),
                "row {row} ({label}) is drawn as {drawn:?}"
            );
            below += usize::from(row > settings.cursor);
        }
        assert!(below > 0, "the tab has rows under the theme row");
        let more = lines.iter().map(text).find(|line| line.contains("more ·"));
        assert_eq!(more.as_deref(), Some("        … 97 more · ↑↓ to reach"));
        Ok(())
    }

    #[test]
    fn space_changes_the_chosen_setting_like_enter() -> TestResult {
        let mut settings = on_dark_theme()?;
        press(&mut settings, KeyCode::Char(' '));
        assert!(settings.edit.is_some(), "space did not open the row");
        Ok(())
    }

    #[test]
    fn the_chosen_settings_row_is_a_full_width_bar_with_dim_defaults() -> TestResult {
        let mut settings = on_dark_theme()?;
        let theme = Theme::new(ColorTier::TrueColor, true);
        let bar = theme.selection_bg();
        let barred = |line: &&Line| {
            !line.spans.is_empty() && line.spans.iter().all(|span| span.style.bg == Some(bar))
        };
        let lines = view(&settings, &[], false, 80, 40, &theme);
        let chosen = lines.iter().find(barred).ok_or("no highlighted row")?;
        assert_eq!(text(chosen).chars().count(), 80, "the bar stops short");
        assert_eq!(
            lines.iter().filter(barred).count(),
            1,
            "more than one row is highlighted"
        );
        let value = chosen.spans.get(1).ok_or("no value span")?;
        assert_eq!(
            value.style.fg,
            theme.dim_style().fg,
            "the default is not dim"
        );
        let row = settings
            .rows
            .as_mut()
            .and_then(|rows| rows.iter_mut().find(|row| row.id == "theme.dark"))
            .ok_or("no theme.dark")?;
        row.value = Value::String("alabaster".to_owned());
        let lines = view(&settings, &[], false, 80, 40, &theme);
        let chosen = lines.iter().find(barred).ok_or("no highlighted row")?;
        let value = chosen.spans.get(1).ok_or("no value span")?;
        assert_eq!(
            value.style.fg,
            Some(theme.teal),
            "the changed value is not teal"
        );
        Ok(())
    }

    #[test]
    fn an_open_theme_list_keeps_the_footer_and_hint_inside_a_short_pane() -> TestResult {
        let mut settings = on_dark_theme()?;
        press(&mut settings, KeyCode::Enter);
        let theme = Theme::new(ColorTier::TrueColor, true);
        let lines = view(&settings, &[], false, 80, 20, &theme);
        let bar = theme.selection_bg();
        let chosen = lines
            .iter()
            .find(|line| {
                !line.spans.is_empty() && line.spans.iter().all(|span| span.style.bg == Some(bar))
            })
            .ok_or("no highlighted row")?;
        let value = chosen.spans.get(1).ok_or("no value span")?;
        assert_eq!(
            value.style.fg,
            Some(theme.accent),
            "the editing value is not accented"
        );
        let texts: Vec<String> = lines.iter().map(text).collect();
        assert!(
            lines.len() <= 20,
            "{} lines in a 20-row pane: {texts:#?}",
            lines.len()
        );
        let last = texts.last().map(String::as_str);
        assert_eq!(last, Some(" ↑↓ preview · enter save · esc restore"));
        Ok(())
    }

    #[test]
    fn the_other_grounds_list_says_it_only_saves() -> TestResult {
        let mut settings = on_dark_theme()?;
        settings.cursor = settings.cursor.saturating_add(1);
        press(&mut settings, KeyCode::Enter);
        let theme = Theme::new(ColorTier::TrueColor, true);
        let lines = view(&settings, &[], false, 80, 40, &theme);
        let hint = lines.last().map(text);
        let saves = " ↑↓ choose · enter saves it for a light terminal · esc cancel";
        assert_eq!(hint.as_deref(), Some(saves));
        Ok(())
    }

    #[test]
    fn a_theme_row_previews_on_move_and_saves_or_restores() -> TestResult {
        let mut settings = on_dark_theme()?;
        press(&mut settings, KeyCode::Enter);
        let preview = press(&mut settings, KeyCode::Down);
        assert!(
            matches!(&preview, Intent::PreviewTheme { id, name } if id == "theme.dark" && name == "alabaster")
        );
        let saved = press(&mut settings, KeyCode::Enter);
        assert!(
            matches!(&saved, Intent::SaveDefault { id, value } if id == "theme.dark" && value == "alabaster")
        );
        press(&mut settings, KeyCode::Enter);
        assert!(matches!(
            press(&mut settings, KeyCode::Esc),
            Intent::RestoreTheme
        ));
        press(&mut settings, KeyCode::Enter);
        let unset = press(&mut settings, KeyCode::Enter);
        assert!(matches!(&unset, Intent::SaveDefault { value, .. } if value.is_null()));
        Ok(())
    }

    fn on_suggester(models: &[&str]) -> Result<Settings, Box<dyn std::error::Error>> {
        let rows = yi_types::settings::rows();
        let mut settings = Settings::new(None, 0);
        settings.rows = Some(rows);
        settings.models = models.iter().map(|route| (*route).to_owned()).collect();
        settings.cursor = settings
            .tab_rows()
            .iter()
            .position(|row| row.id == "models.suggester")
            .ok_or("no suggester row")?;
        Ok(settings)
    }

    #[test]
    fn a_model_row_searches_the_daemons_models_and_saves_the_best_match() -> TestResult {
        let mut settings = on_suggester(&[
            "openrouter/deepseek/deepseek-v4-flash",
            "anthropic/claude-haiku-5-5",
            "anthropic/claude-opus-5-5",
        ])?;
        assert!(matches!(press(&mut settings, KeyCode::Enter), Intent::None));
        for ch in "haiku".chars() {
            press(&mut settings, KeyCode::Char(ch));
        }
        let saved = press(&mut settings, KeyCode::Enter);
        assert!(
            matches!(&saved, Intent::SaveDefault { id, value }
                if id == "models.suggester" && value == "anthropic/claude-haiku-5-5"),
            "saved something else"
        );
        Ok(())
    }

    #[test]
    fn enter_saves_the_model_the_picker_highlights_even_for_a_query_with_a_slash() -> TestResult {
        let theme = Theme::new(ColorTier::TrueColor, true);
        for (query, downs) in [
            ("anthropic/", 0),
            ("openai/gpt", 1),
            ("anthropic/claude-haiku-5", 0),
        ] {
            let mut settings = on_suggester(&[
                "anthropic/claude-haiku-5-5",
                "openai/gpt-5",
                "openai/gpt-5-mini",
            ])?;
            press(&mut settings, KeyCode::Enter);
            for ch in query.chars() {
                press(&mut settings, KeyCode::Char(ch));
            }
            for _ in 0..downs {
                press(&mut settings, KeyCode::Down);
            }
            let drawn: Vec<String> = view(&settings, &[], false, 80, 40, &theme)
                .iter()
                .map(text)
                .collect();
            let lit = drawn
                .iter()
                .find_map(|row| row.trim_start().strip_prefix("▌ "))
                .map(|row| row.trim().to_owned())
                .ok_or("no highlighted model")?;
            let saved = press(&mut settings, KeyCode::Enter);
            assert!(
                matches!(&saved, Intent::SaveDefault { value, .. } if value == lit.as_str()),
                "query {query:?} saved another model than the lit {lit}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_short_pane_keeps_the_highlighted_model_and_the_match_count_on_screen() -> TestResult {
        let routes: Vec<String> = (0..20).map(|n| format!("p/model-{n:02}")).collect();
        let routes: Vec<&str> = routes.iter().map(String::as_str).collect();
        let theme = Theme::new(ColorTier::TrueColor, true);
        for (height, downs) in [(16, 7), (17, 7), (16, 0)] {
            let mut settings = on_suggester(&routes)?;
            press(&mut settings, KeyCode::Enter);
            for _ in 0..downs {
                press(&mut settings, KeyCode::Down);
            }
            let drawn: Vec<String> = view(&settings, &[], false, 80, height, &theme)
                .iter()
                .map(text)
                .take(height)
                .collect();
            let lit = format!("▌ p/model-{downs:02}");
            assert!(
                drawn.iter().any(|row| row.trim_start().starts_with(&lit)),
                "{height} rows, {downs} down: {drawn:#?}"
            );
            assert!(
                drawn.iter().any(|row| row.contains("of 20 models match")),
                "{height} rows: {drawn:#?}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_search_with_no_match_keeps_the_box_open_and_takes_a_typed_route_only_with_a_slash()
    -> TestResult {
        let mut settings = on_suggester(&["anthropic/claude-haiku-5-5"])?;
        press(&mut settings, KeyCode::Enter);
        for ch in "zzzz".chars() {
            press(&mut settings, KeyCode::Char(ch));
        }
        assert!(matches!(
            press(&mut settings, KeyCode::Enter),
            Intent::Note(_)
        ));
        assert!(matches!(settings.edit, Some(Edit::Search { .. })));
        for ch in "/x".chars() {
            press(&mut settings, KeyCode::Char(ch));
        }
        let saved = press(&mut settings, KeyCode::Enter);
        assert!(
            matches!(&saved, Intent::SaveDefault { value, .. } if value == "zzzz/x"),
            "a typed provider/id is kept"
        );
        Ok(())
    }

    /// Dies with a fuzzy match saved over the whole id of a provider still being asked.
    #[test]
    fn a_full_id_of_a_provider_still_being_asked_is_saved_as_typed() -> TestResult {
        let theme = Theme::new(ColorTier::TrueColor, true);
        for (asking, downs, want) in [
            (vec!["or".to_owned()], 0, "or/gpt-5"),
            (vec!["or".to_owned()], 1, "openrouter/openai/gpt-5"),
            (vec!["or".to_owned()], 2, "or/gpt-5"),
            (Vec::new(), 0, "openrouter/openai/gpt-5"),
        ] {
            let mut settings = on_suggester(&["openrouter/openai/gpt-5"])?;
            settings.asking.clone_from(&asking);
            press(&mut settings, KeyCode::Enter);
            for ch in "or/gpt-5".chars() {
                press(&mut settings, KeyCode::Char(ch));
            }
            for _ in 0..downs {
                press(&mut settings, KeyCode::Down);
            }
            let drawn: Vec<String> = view(&settings, &[], false, 80, 40, &theme)
                .iter()
                .map(text)
                .collect();
            let said = drawn.iter().any(|row| row.contains("still asking or ·"));
            assert_eq!(said, !asking.is_empty(), "{drawn:#?}");
            let lit = drawn
                .iter()
                .find_map(|row| row.trim_start().strip_prefix("▌ "))
                .ok_or("no highlighted model")?;
            assert!(lit.starts_with(want), "lit {lit:?}, want {want}");
            let saved = press(&mut settings, KeyCode::Enter);
            assert!(
                matches!(&saved, Intent::SaveDefault { value, .. } if value == want),
                "{asking:?} {downs} down saved another model than {want}"
            );
        }
        Ok(())
    }

    #[test]
    fn an_open_search_draws_the_role_its_query_and_the_matching_models() -> TestResult {
        let mut settings = on_suggester(&["anthropic/claude-haiku-5-5", "openai/gpt-5"])?;
        press(&mut settings, KeyCode::Enter);
        press(&mut settings, KeyCode::Char('g'));
        let theme = Theme::new(ColorTier::TrueColor, true);
        let drawn: Vec<String> = view(&settings, &[], false, 80, 40, &theme)
            .iter()
            .map(text)
            .collect();
        assert!(drawn.iter().any(|row| row.contains("❯ g")), "{drawn:#?}");
        assert!(
            drawn.iter().any(|row| row.contains("▌ openai/gpt-5")),
            "{drawn:#?}"
        );
        Ok(())
    }

    #[test]
    fn an_unset_role_row_says_what_stays_off_and_a_named_one_does_not() -> TestResult {
        let mut settings = on_suggester(&[])?;
        let theme = Theme::new(ColorTier::TrueColor, true);
        let drawn: Vec<String> = view(&settings, &[], false, 100, 40, &theme)
            .iter()
            .map(text)
            .collect();
        let suggester = |drawn: &[String]| {
            drawn
                .iter()
                .position(|row| row.contains("Suggester"))
                .and_then(|at| drawn.get(at.saturating_add(1)))
                .cloned()
                .unwrap_or_default()
        };
        assert!(suggester(&drawn).contains("Pick a model"), "{drawn:#?}");
        if let Some(rows) = settings.rows.as_mut()
            && let Some(row) = rows.iter_mut().find(|row| row.id == "models.suggester")
        {
            row.value = Value::String("anthropic/claude-haiku-5-5".to_owned());
        }
        let drawn: Vec<String> = view(&settings, &[], false, 100, 40, &theme)
            .iter()
            .map(text)
            .collect();
        assert!(suggester(&drawn).contains("claude-haiku-5-5"), "{drawn:#?}");
        Ok(())
    }

    fn on_models() -> Settings {
        let mut settings = Settings::new(None, 0);
        settings.rows = Some(yi_types::settings::rows());
        settings
    }

    #[test]
    fn a_scrolled_model_card_is_clickable_where_its_title_is_drawn() -> TestResult {
        let theme = Theme::new(ColorTier::TrueColor, true);
        for (width, height) in [(40, 16), (80, 24), (120, 44)] {
            for (cursor, title) in [
                "Main model",
                "Thinking",
                "Suggester",
                "Rewriter",
                "Selector",
                "Advisor",
                "Summarizer",
                "Web search model",
            ]
            .iter()
            .enumerate()
            {
                let mut settings = on_models();
                settings.cursor = cursor;
                let lines = view(&settings, &[], false, width, height, &theme);
                let y = lines
                    .iter()
                    .position(|line| text(line).contains(title))
                    .ok_or("selected card title is not visible")?;
                let inner = Rect::new(0, 0, u16::try_from(width)?, u16::try_from(height)?);
                assert!(
                    targets(&settings, inner)
                        .iter()
                        .any(|(rect, target)| usize::from(rect.y) == y
                            && *target == Target::Row(cursor)),
                    "{title} at row {y} has no matching target"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn the_main_model_card_saves_to_primary_only_when_primary_is_already_set() {
        let mut settings = on_models();
        let first = commit(&settings, &[], Value::String("a/b".to_owned()));
        assert!(matches!(&first, Intent::SaveDefault { id, .. } if id == "model"));
        if let Some(rows) = settings.rows.as_mut()
            && let Some(row) = rows.iter_mut().find(|row| row.id == "models.primary")
        {
            row.value = Value::String("c/d".to_owned());
        }
        let then = commit(&settings, &[], Value::String("a/b".to_owned()));
        assert!(matches!(&then, Intent::SaveDefault { id, .. } if id == "models.primary"));
    }

    #[test]
    fn default_key_saves_displayed_model() {
        let mut settings = on_models();
        if let Some(rows) = settings.rows.as_mut() {
            for row in rows {
                match row.id.as_str() {
                    "model" => row.value = Value::String("old/model".to_owned()),
                    "models.primary" => row.value = Value::String("shown/model".to_owned()),
                    _ => {}
                }
            }
        }
        let theme = Theme::new(ColorTier::TrueColor, true);
        let drawn: Vec<String> = view(&settings, &[], false, 80, 40, &theme)
            .iter()
            .map(text)
            .collect();
        assert!(
            drawn.iter().any(|line| line.contains("shown/model")),
            "{drawn:?}"
        );
        let saved = press(&mut settings, KeyCode::Char('d'));
        assert!(matches!(saved, Intent::SaveDefault { id, value }
            if id == "models.primary" && value == "shown/model"));
    }

    #[test]
    fn the_models_tab_lists_cards_first_hides_primary_and_shows_tuning_rows_on_a() {
        let mut settings = on_models();
        let ids = |s: &Settings| {
            s.tab_rows()
                .iter()
                .map(|row| row.id.clone())
                .collect::<Vec<_>>()
        };
        let folded = ids(&settings);
        assert_eq!(folded.first().map(String::as_str), Some("model"));
        assert!(
            !folded
                .iter()
                .any(|id| id == "models.primary" || id == "catalog.enabled")
        );
        press(&mut settings, KeyCode::Char('a'));
        let open = ids(&settings);
        assert!(open.iter().any(|id| id == "catalog.enabled"));
        assert!(!open.iter().any(|id| id == "models.primary"));
        press(&mut settings, KeyCode::Char('a'));
        assert_eq!(ids(&settings), folded);
    }
}
