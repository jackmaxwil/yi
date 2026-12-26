//! The Plugins and MCP tabs: rows from `_yi/ext_list`, one action a key, and a confirm before
//! anything that removes a program or starts one on this machine; the Local tab's engine rows.

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use serde_json::Value;
use yi_tui::manage::{self, Step, confirm_text, key_action, primary_action, step};
pub use yi_tui::manage::{Ask, help, value};
use yi_tui::wizard::{Move, Wizard};
use yi_types::manage::{ManageAction as Act, ManageKind, ManageRow};
use yi_types::settings::SettingRow;

use super::{Control, Intent, MCP, PLUGINS, PROVIDERS, Settings, Shown};

pub fn is_ext(tab: usize) -> bool {
    tab == PLUGINS || tab == MCP || tab == PROVIDERS
}

pub fn hints(tab: usize) -> [&'static str; 2] {
    if tab == PROVIDERS {
        [
            " ↑↓ move · ←→ tab · enter paste a key · L logout · R refresh",
            " a missing row takes a pasted key · an env key cannot be pasted over",
        ]
    } else {
        manage::hints(tab == MCP)
    }
}

pub fn rows(settings: &Settings) -> Vec<&ManageRow> {
    let kind = if settings.tab == MCP {
        ManageKind::Mcp
    } else if settings.tab == PROVIDERS {
        ManageKind::Provider
    } else {
        ManageKind::Plugin
    };
    settings
        .manage
        .iter()
        .flatten()
        .filter(|row| row.kind == kind)
        .collect()
}

fn offset(settings: &Settings) -> usize {
    usize::from(settings.tab == MCP)
}

pub fn confirm_rows(ask: &Ask) -> [(String, String); 2] {
    let what = format!("{} {}", manage::verb(&ask.action), ask.id);
    [
        (format!("Yes: {what}"), "Does it now.".to_owned()),
        ("Cancel".to_owned(), "Changes nothing.".to_owned()),
    ]
}

fn plain(label: String, help: String) -> Shown<'static> {
    (
        label,
        String::new(),
        String::new(),
        help,
        false,
        Control::Note,
    )
}

pub fn shown(settings: &Settings) -> Vec<Shown<'_>> {
    if let Some(ask) = &settings.confirm {
        return confirm_rows(ask)
            .into_iter()
            .map(|(l, h)| plain(l, h))
            .collect();
    }
    if let Some(wizard) = &settings.wizard {
        return wizard
            .rows()
            .into_iter()
            .map(|(l, h)| plain(l, h))
            .collect();
    }
    let add = (settings.tab == MCP).then(|| {
        let help = "Guided: pick a kind, paste an address, name it. Click here or press enter.";
        plain("＋ Add an MCP server".to_owned(), help.to_owned())
    });
    let listed = rows(settings).into_iter().map(|row| {
        let shown = if row.kind == ManageKind::Provider {
            match &row.state {
                yi_types::manage::ManageState::Missing => "missing".to_owned(),
                yi_types::manage::ManageState::Other(text) => text.clone(),
                _ => value(row),
            }
        } else {
            value(row)
        };
        (
            row.id.clone(),
            shown,
            manage::applies_text(row.applies).to_owned(),
            help(row),
            false,
            Control::Note,
        )
    });
    add.into_iter().chain(listed).collect()
}

pub fn len(settings: &Settings) -> usize {
    if settings.confirm.is_some() {
        return 2;
    }
    settings.wizard.as_ref().map_or_else(
        || rows(settings).len().saturating_add(offset(settings)),
        Wizard::len,
    )
}

fn at(settings: &Settings) -> Option<&ManageRow> {
    let index = settings.cursor.checked_sub(offset(settings))?;
    rows(settings).get(index).copied()
}

fn open_wizard(settings: &mut Settings) -> Intent {
    settings.wizard = Some(Wizard::default());
    settings.cursor = 0;
    Intent::None
}

fn wizard_move(settings: &mut Settings, moved: Option<Move>) -> Intent {
    settings.cursor = settings.wizard.as_ref().map_or(0, |wizard| wizard.cursor);
    match moved {
        Some(Move::Cancel) => {
            settings.wizard = None;
            settings.cursor = 0;
            Intent::None
        }
        Some(Move::Add(ask)) => {
            settings.wizard = None;
            settings.cursor = 0;
            Intent::Manage(ask)
        }
        Some(Move::Stay) | None => Intent::None,
    }
}

pub fn paste(settings: &mut Settings, text: &str) -> bool {
    if settings.tab == PROVIDERS
        && let Some(super::Edit::Type(current)) = &mut settings.edit
    {
        current.push_str(text.trim());
        return true;
    }
    let Some(wizard) = &mut settings.wizard else {
        return false;
    };
    wizard.paste(text);
    true
}

pub fn empty(settings: &Settings) -> &'static str {
    let on = settings
        .rows
        .iter()
        .flatten()
        .find(|row| row.id == "mcp.enabled")
        .and_then(|row| row.value.as_bool());
    match (settings.tab == MCP, settings.tab == PROVIDERS, on) {
        (true, _, Some(false) | None) => " MCP is off · t turns mcp.enabled on",
        (_, true, _) => " no providers listed",
        _ => " nothing here",
    }
}

/// Rows load once per pane; R reloads. A tab switch is a keypress, and each list spawns a child.
pub fn entered(settings: &Settings) -> Intent {
    if is_ext(settings.tab) && settings.manage.is_none() {
        Intent::LoadManage
    } else {
        Intent::None
    }
}

fn apply(settings: &mut Settings, next: Step) -> Intent {
    match next {
        Step::Run(ask) => Intent::Manage(ask),
        Step::Confirm(ask, why) => {
            let text = confirm_text(&ask, &why);
            settings.confirm = Some(ask);
            settings.cursor = 0;
            Intent::Note(text)
        }
        Step::Refuse(why) => Intent::Note(why),
    }
}

fn request(settings: &mut Settings, action: Act) -> Intent {
    if let Some(busy) = &settings.busy {
        return Intent::Note(format!("still working: {busy}"));
    }
    let row = at(settings).cloned();
    if settings.tab == PROVIDERS
        && action == Act::Login
        && row.as_ref().is_some_and(|row| row.editable)
    {
        settings.edit = Some(super::Edit::Type(String::new()));
        return Intent::None;
    }
    let next = step(row.as_ref(), action);
    apply(settings, next)
}

pub fn commit_paste(settings: &Settings, text: &str) -> Intent {
    let Some(row) = at(settings) else {
        return Intent::None;
    };
    if text.trim().is_empty() {
        return Intent::Note("paste a key".to_owned());
    }
    Intent::Paste {
        id: row.id.clone(),
        key: text.to_owned(),
    }
}

pub fn primary(settings: &mut Settings) -> Intent {
    if settings.tab == MCP && settings.cursor == 0 {
        return open_wizard(settings);
    }
    let action = at(settings).and_then(primary_action);
    action.map_or(Intent::None, |action| request(settings, action))
}

pub fn click(settings: &mut Settings, row: usize) -> Intent {
    if let Some(ask) = settings.confirm.take() {
        settings.cursor = 0;
        return if row == 0 {
            Intent::Manage(ask)
        } else {
            Intent::Note("cancelled".to_owned())
        };
    }
    if let Some(wizard) = &mut settings.wizard {
        let moved = wizard.press(row);
        return wizard_move(settings, Some(moved));
    }
    if settings.tab == MCP && row == 0 {
        return open_wizard(settings);
    }
    if settings.cursor == row {
        return primary(settings);
    }
    settings.cursor = row;
    Intent::None
}

pub fn key(settings: &mut Settings, key: KeyEvent) -> Option<Intent> {
    if !is_ext(settings.tab) {
        return None;
    }
    if let Some(wizard) = &mut settings.wizard {
        let code = yi_tui::keymap::SingleKey::from_event(&key).map(|single| single.code);
        let moved = code.map(|code| wizard.key(code));
        return Some(wizard_move(settings, moved));
    }
    if let Some(ask) = settings.confirm.take() {
        settings.cursor = 0;
        return Some(match key.code {
            KeyCode::Char('y') | KeyCode::Enter => Intent::Manage(ask),
            _ => Intent::Note("cancelled".to_owned()),
        });
    }
    let letter = match key.code {
        KeyCode::Enter => return Some(primary(settings)),
        KeyCode::Char(letter) => letter,
        _ => return None,
    };
    match letter {
        'R' => Some(Intent::LoadManage),
        't' if settings.tab == MCP => {
            let on = (settings.rows.iter().flatten())
                .any(|row| row.id == "mcp.enabled" && row.value.as_bool() == Some(true));
            Some(Intent::SaveDefault {
                id: "mcp.enabled".to_owned(),
                value: serde_json::Value::Bool(!on),
            })
        }
        'a' if settings.tab == MCP => Some(open_wizard(settings)),
        _ => {
            let action = key_action(letter, at(settings))?;
            Some(request(settings, action))
        }
    }
}

pub fn engine_row(settings: &Settings) -> Option<&'static str> {
    let row = settings.tab_rows().get(settings.cursor).copied()?;
    yi_types::config::local_engine_of(&row.id)
}

pub fn engine_state<'a>(settings: &'a Settings, engine: &str) -> Option<&'a Value> {
    (settings.engines.iter())
        .find(|state| state.get("engine").and_then(Value::as_str) == Some(engine))
}

/// What an engine row shows: its state and the model it serves or will serve.
fn engine_shown(settings: &Settings, engine: &str) -> String {
    let Some(state) = engine_state(settings, engine) else {
        return "checking…".to_owned();
    };
    let field = |key: &str| state.get(key).and_then(Value::as_str).unwrap_or_default();
    match field("model") {
        "" => field("state").to_owned(),
        model => format!("{} · {model}", field("state")),
    }
}

/// An engine row's one-key actions; `None` when the key means nothing there.
pub fn engine_key(settings: &Settings, code: KeyCode) -> Option<Intent> {
    let engine = engine_row(settings)?;
    let state = engine_state(settings, engine);
    let field = |key: &str| {
        state
            .and_then(|s| s.get(key))
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    let running = matches!(field("state"), "serving" | "starting");
    Some(match code {
        KeyCode::Char('i') => Intent::Local(format!("install {engine}")),
        KeyCode::Char('s') if running => Intent::Local(format!("stop {engine}")),
        KeyCode::Char('s') => Intent::Local(format!("start {engine}")),
        KeyCode::Char('x') => Intent::Local(format!("remove {engine}")),
        _ => return None,
    })
}

pub fn engine_shown_row<'a>(settings: &Settings, row: &SettingRow, engine: &str) -> Shown<'a> {
    (
        row.label.clone(),
        engine_shown(settings, engine),
        "now".to_owned(),
        format!(
            "{engine} serves as provider `{engine}`; its model, port and flags are {} in \
             config.json, and the first start downloads the model",
            row.id
        ),
        false,
        Control::Note,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyModifiers;
    use yi_types::manage::ManageState;
    use yi_types::settings::Applies;

    fn press(settings: &mut Settings, ch: char) -> Option<Intent> {
        key(
            settings,
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
        )
    }

    fn row(kind: ManageKind, id: &str, state: ManageState, actions: Vec<Act>) -> ManageRow {
        ManageRow {
            kind,
            id: id.to_owned(),
            state,
            applies: Applies::Live,
            actions,
            version: None,
            summary: String::new(),
            source: String::new(),
            needs: None,
            transport: None,
            target: None,
            tools: None,
            editable: true,
        }
    }

    fn on(tab: usize, rows: Vec<ManageRow>) -> Settings {
        let mut settings = Settings::new(None, tab);
        settings.manage = Some(rows);
        settings
    }

    #[test]
    fn probing_a_server_that_starts_a_program_asks_first_and_a_web_one_does_not() {
        let mut stdio = row(
            ManageKind::Mcp,
            "files",
            ManageState::Unknown,
            vec![Act::Probe],
        );
        stdio.needs = Some("starts a program on this machine".to_owned());
        let web = row(
            ManageKind::Mcp,
            "web",
            ManageState::Unknown,
            vec![Act::Probe],
        );
        let mut settings = on(MCP, vec![stdio, web]);
        settings.cursor = 1;
        assert!(matches!(press(&mut settings, 'p'), Some(Intent::Note(_))));
        assert!(settings.confirm.is_some());
        press(&mut settings, 'n');
        settings.cursor = 2;
        assert!(matches!(press(&mut settings, 'p'), Some(Intent::Manage(_))));
    }

    #[test]
    fn removing_asks_first_and_only_y_runs_it() {
        let plugin = row(
            ManageKind::Plugin,
            "ripwire",
            ManageState::Installed,
            vec![Act::Remove],
        );
        let mut settings = on(PLUGINS, vec![plugin]);
        assert!(matches!(press(&mut settings, 'x'), Some(Intent::Note(_))));
        assert!(settings.confirm.is_some());
        assert!(matches!(press(&mut settings, 'n'), Some(Intent::Note(_))));
        assert!(settings.confirm.is_none());
        press(&mut settings, 'x');
        assert!(matches!(
            press(&mut settings, 'y'),
            Some(Intent::Manage(Ask {
                action: Act::Remove,
                ..
            }))
        ));
    }

    #[test]
    fn an_action_the_row_does_not_offer_is_named_not_sent() -> Result<(), String> {
        let editor = row(
            ManageKind::Mcp,
            "cursor-one",
            ManageState::Live,
            vec![Act::Probe],
        );
        let mut settings = on(MCP, vec![editor]);
        settings.cursor = 1;
        let Some(Intent::Note(why)) = press(&mut settings, 'x') else {
            return Err("expected a note".to_owned());
        };
        assert!(why.contains("offers no remove"), "{why}");
        Ok(())
    }

    #[test]
    fn a_press_on_the_selected_row_runs_its_main_action_and_a_first_press_only_selects() {
        let missing = row(
            ManageKind::Plugin,
            "a",
            ManageState::Missing,
            vec![Act::Install],
        );
        let live = row(
            ManageKind::Plugin,
            "b",
            ManageState::Installed,
            vec![Act::Remove],
        );
        let mut settings = on(PLUGINS, vec![missing, live]);
        assert!(matches!(click(&mut settings, 0), Intent::Manage(_)));
        assert!(matches!(click(&mut settings, 1), Intent::None));
        assert_eq!(settings.cursor, 1);
        assert!(matches!(click(&mut settings, 1), Intent::None));
    }

    #[test]
    fn a_target_never_shows_in_the_value_column_only_state_and_version() {
        let mut plugin = row(
            ManageKind::Plugin,
            "chrome",
            ManageState::Stale,
            vec![Act::Update],
        );
        plugin.version = Some("155".to_owned());
        assert_eq!(value(&plugin), "out of date 155");
    }
}

#[cfg(test)]
mod wizard_tests {
    use super::*;
    use ratatui::crossterm::event::{KeyCode, KeyModifiers};

    #[test]
    fn an_empty_mcp_tab_offers_a_clickable_add_row_that_walks_to_an_add_request() {
        let mut settings = Settings::new(None, MCP);
        settings.manage = Some(Vec::new());
        assert_eq!(len(&settings), 1);
        assert!(matches!(click(&mut settings, 0), Intent::None));
        assert!(settings.wizard.is_some());
        click(&mut settings, 0);
        assert!(paste(&mut settings, "https://mcp.example.com/mcp"));
        click(&mut settings, 0);
        click(&mut settings, 0);
        let added = click(&mut settings, 0);
        assert!(
            matches!(&added, Intent::Manage(ask) if ask.id == "example" && ask.action == Act::Add)
        );
        assert!(settings.wizard.is_none());
    }

    #[test]
    fn escape_backs_out_one_step_and_cancel_closes_the_walkthrough() {
        let mut settings = Settings::new(None, MCP);
        settings.manage = Some(Vec::new());
        open_wizard(&mut settings);
        click(&mut settings, 0);
        key(
            &mut settings,
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        );
        assert!(settings.wizard.is_some());
        click(&mut settings, 3);
        assert!(settings.wizard.is_none());
    }
}

#[cfg(test)]
mod confirm_tests {
    use super::*;
    use yi_types::manage::ManageState;
    use yi_types::settings::Applies;

    fn installed(id: &str) -> ManageRow {
        ManageRow {
            kind: ManageKind::Plugin,
            id: id.to_owned(),
            state: ManageState::Installed,
            applies: Applies::NextSession,
            actions: vec![Act::Remove],
            version: None,
            summary: String::new(),
            source: String::new(),
            needs: None,
            transport: None,
            target: None,
            tools: None,
            editable: false,
        }
    }

    #[test]
    fn a_removal_is_confirmed_or_cancelled_by_clicking_its_rows() {
        let mut settings = Settings::new(None, PLUGINS);
        settings.manage = Some(vec![installed("ripwire")]);
        assert!(matches!(
            request(&mut settings, Act::Remove),
            Intent::Note(_)
        ));
        assert_eq!(len(&settings), 2);
        let sent = click(&mut settings, 0);
        assert!(
            matches!(&sent, Intent::Manage(ask) if ask.id == "ripwire" && ask.action == Act::Remove)
        );
        assert!(settings.confirm.is_none());

        request(&mut settings, Act::Remove);
        assert!(matches!(click(&mut settings, 1), Intent::Note(note) if note == "cancelled"));
        assert!(settings.confirm.is_none());
        assert_eq!(len(&settings), 1);
    }
}
