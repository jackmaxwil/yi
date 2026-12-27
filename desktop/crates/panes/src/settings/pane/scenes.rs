//! The pane's scenes: the mockup's ten settings stepped into the model, a search, a line
//! that does not parse, and Yi's own settings from a recording.

use std::borrow::Cow;

use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::row::{Row, Value, rows_from_json};
use yd_core::settings::schema::{Control, Setting, SettingValue, Store, choice};
use yd_core::settings::store;
use yd_core::settings::store::SettingsMsg;
use yd_core::settings::store::text::render;
use yd_core::wire::replay::play;
use yd_ui::pane::{SCENE_PANE, Scene, Stage};
use yd_ui::win::Hub;

use super::state::{Draft, State, Tab};

const MOCKUP: &str = include_str!("../../../../../fixtures/mockup/settings.rows.json");
const LISTS: &str = include_str!("../../../../../fixtures/wire/lists.jsonl");
/// The recording's lines up to the server's answer to `_yi/settings`.
const SETTINGS_READ: usize = 41;

pub const SCENES: &[Scene] = &[
    scene("settings/mockup", mockup),
    scene("settings/search", search),
    scene("settings/bad-line", bad_line),
    scene("settings/yi", yi),
    scene("settings/groups", groups),
    scene("settings/manage", manage),
    scene("settings/servers", servers),
    scene("settings/local", local),
    scene("settings/update", update),
    scene("settings/list", list),
    // The same pane under the fixtures of its two side columns: parity reads a scene by name.
    scene("settings-groups/mockup", mockup),
    scene("settings-text/mockup", mockup),
];

const fn scene(name: &'static str, setup: fn(&mut Hub)) -> Scene {
    Scene {
        name,
        stage: Stage::Pane(PaneKind::Settings),
        setup,
    }
}

const fn text(value: &'static str) -> SettingValue {
    SettingValue::Text(Cow::Borrowed(value))
}

/// What the mockup draws but its rows do not say: how each setting is set, and its default.
/// It marks seven rows changed and names no defaults: these make the same seven differ.
const SPECS: &[(&str, Control, SettingValue)] = &[
    (
        "appearance.theme",
        Control::Theme(Cow::Borrowed(&[
            choice("Yi Dark", "Yi Dark"),
            choice("Graphite", "Graphite"),
            choice("Ink", "Ink"),
            choice("High contrast", "High contrast"),
            choice("Terminal", "Terminal"),
        ])),
        text("Yi Dark"),
    ),
    (
        "appearance.density",
        Control::Segmented(Cow::Borrowed(&[
            choice("Dense", "dense"),
            choice("Compact", "compact"),
            choice("Roomy", "roomy"),
        ])),
        text("dense"),
    ),
    (
        "appearance.text_font",
        Control::Select(Cow::Borrowed(&[
            choice("System", "system"),
            choice("Geist", "geist"),
        ])),
        text("geist"),
    ),
    (
        "appearance.code_font",
        Control::Select(Cow::Borrowed(&[
            choice("Geist Mono", "Geist Mono"),
            choice("System mono", "System mono"),
        ])),
        text("System mono"),
    ),
    (
        "appearance.glass",
        Control::Slider {
            min: 0.0,
            max: 1.0,
            unit: Cow::Borrowed("%"),
        },
        SettingValue::Number(0.2),
    ),
    (
        "layout.chat_side",
        Control::Segmented(Cow::Borrowed(&[
            choice("Left", "left"),
            choice("Right", "right"),
        ])),
        text("right"),
    ),
    (
        "layout.sidebar_folded",
        Control::Select(Cow::Borrowed(&[
            choice("Full titles", "titles"),
            choice("Icons only", "icons"),
        ])),
        text("icons"),
    ),
    ("appearance.needs_you", Control::Colour, text("#6cc4b8")),
    ("motion.springs", Control::Toggle, SettingValue::Flag(true)),
    (
        "motion.moving_light",
        Control::Toggle,
        SettingValue::Flag(true),
    ),
];

/// A mockup row as a setting: its words and value from the row, the rest from [`SPECS`].
fn setting(row: &Row) -> Option<Setting> {
    let key = row.words("key")?;
    let (_, control, default) = SPECS.iter().find(|(each, ..)| *each == key)?;
    let choices = match control {
        Control::Select(c) | Control::Segmented(c) | Control::Theme(c) => Some(c),
        _ => None,
    };
    let value = match row.get("value")? {
        Value::Flag(on) => SettingValue::Flag(*on),
        Value::Meter { ratio, .. } => SettingValue::Number(ratio.to_string().parse().ok()?),
        Value::Text(label) => match choices {
            Some(choices) => {
                SettingValue::Text(choices.iter().find(|c| c.label == *label)?.value.clone())
            }
            None => SettingValue::Text(label.clone().into()),
        },
        _ => return None,
    };
    Some(Setting {
        key: yd_core::ids::SettingKey::new(key),
        group: crate::logs::desc::capitalised(key.split_once('.')?.0).into(),
        name: row.words("setting")?.to_owned().into(),
        description: row.words("description")?.to_owned().into(),
        control: control.clone(),
        store: Store::App,
        default: Some(default.clone()),
        value: Some(value),
    })
}

fn state(hub: &mut Hub) -> Option<&mut State> {
    hub.panes.get_mut::<State>(Some(SCENE_PANE))
}

fn mockup(hub: &mut Hub) {
    let rows = rows_from_json(MOCKUP).unwrap_or_default();
    let declared: Vec<Setting> = rows.iter().filter_map(setting).collect();
    step(
        &mut hub.model,
        Msg::Settings(SettingsMsg::Declare(declared)),
    );
    if let Some(state) = state(hub) {
        state.tab = Tab::All;
        state.group = Some("Appearance".to_owned());
    }
}

pub(super) fn manage(hub: &mut Hub) {
    use yd_core::wire::Applies;
    use yd_core::wire::frame::Kept;
    use yd_core::wire::manage::{ManageAction, ManageKind, ManageRow, ManageState};
    let plugin = |id: &str, state, actions, needs: Option<&str>| {
        Kept::Known(ManageRow {
            kind: ManageKind::Plugin,
            id: id.to_owned(),
            state,
            applies: Applies::NextSession,
            actions,
            version: Some("1".to_owned()),
            summary: String::new(),
            source: String::new(),
            needs: needs.map(str::to_owned),
            transport: None,
            target: None,
            tools: None,
            editable: false,
        })
    };
    hub.model.wire.manage = vec![
        plugin(
            "ripwire",
            ManageState::Missing,
            vec![ManageAction::Install],
            None,
        ),
        plugin(
            "agent-desktop",
            ManageState::Installed,
            vec![ManageAction::Remove],
            Some("drives this Mac"),
        ),
    ];
    if let Some(state) = state(hub) {
        state.tab = Tab::Plugins;
    }
}

/// Two MCP servers, with the first press on Log in made on one.
fn servers(hub: &mut Hub) {
    use yd_core::wire::Applies;
    use yd_core::wire::frame::Kept;
    use yd_core::wire::manage::{ManageAction as Act, ManageKind, ManageRow, ManageState};
    let server = |id: &str, state, actions: &[Act], summary: &str| {
        Kept::Known(ManageRow {
            kind: ManageKind::Mcp,
            id: id.to_owned(),
            state,
            applies: Applies::Live,
            actions: actions.to_vec(),
            version: None,
            summary: summary.to_owned(),
            source: "~/.yi/config.json".to_owned(),
            needs: None,
            transport: None,
            target: None,
            tools: None,
            editable: true,
        })
    };
    hub.model.wire.manage = vec![
        server(
            "linear",
            ManageState::Unauthorized,
            &[Act::Login, Act::Probe, Act::Disable, Act::Remove],
            "https://mcp.linear.app/mcp",
        ),
        server(
            "docs",
            ManageState::Live,
            &[Act::Probe, Act::Disable, Act::Restart, Act::Remove],
            "npx docs-server --größe",
        ),
    ];
    let says = super::manage::browser("linear", crate::far::place(&hub.model));
    if let Some(state) = state(hub) {
        state.tab = Tab::Mcp;
        state.confirm = Some("Mcp/linear/Login".to_owned());
        state.problem = Some(says);
    }
}

/// The Update tab on a paired machine, asked once.
fn update(hub: &mut Hub) {
    mockup(hub);
    hub.model.wire.far = Some("studio-mac".to_owned());
    hub.model.wire.link = yd_core::reduce::state::Link::Up {
        server: "0.1618.0".to_owned(),
        since: yd_core::ids::Millis(0),
        latency: None,
    };
    if let Some(state) = state(hub) {
        state.tab = Tab::Update;
        state.confirm = Some(super::update::ASKED.to_owned());
    }
}

fn search(hub: &mut Hub) {
    mockup(hub);
    if let Some(state) = state(hub) {
        state.search = "font".to_owned();
    }
}

/// The text view after a value was typed past its slider's range.
fn bad_line(hub: &mut Hub) {
    mockup(hub);
    let rendered = render(&store::all(&hub.model));
    let text = rendered.replace("= 0.6", "= 60");
    if let Some(state) = state(hub) {
        state.draft = Some(Draft { text, rendered });
    }
}

fn yi(hub: &mut Hub) {
    let recording: Vec<&str> = LISTS.lines().take(SETTINGS_READ).collect();
    if play(&mut hub.model, &recording.join("\n")).is_err() {
        return;
    }
    if let Some(state) = state(hub) {
        state.group = Some("Permissions".to_owned());
    }
}

/// No group chosen: what a phone lists first.
fn groups(hub: &mut Hub) {
    yi(hub);
    if let Some(state) = state(hub) {
        state.group = None;
    }
}

/// Permissions with the allowed calls opened: a long call, words in another script, and the
/// other lists shut.
pub(super) fn list(hub: &mut Hub) {
    yi(hub);
    let held = [
        (
            "permissions.allow",
            r#"["bash cargo test*",
                "bash git -C ~/Development/yi log --oneline --graph --decorate --all*",
                "read ~/Größe/日本語/*"]"#,
        ),
        (
            "permissions.allowWrite",
            r#"["~/notes", "~/scratch", "/tmp/out"]"#,
        ),
        ("sandbox.egress", r#"["example.com"]"#),
        ("sandbox.hostRecipes", r#"{"just check": ["justfile"]}"#),
    ];
    for row in &mut hub.model.wire.settings {
        if let yd_core::wire::frame::Kept::Known(row) = row
            && let Some((_, value)) = held.iter().find(|(id, _)| *id == row.id)
        {
            row.value = value.parse().unwrap_or_default();
        }
    }
    if let Some(state) = state(hub) {
        state.editing = Some(yd_core::ids::SettingKey::fixed("permissions.allow"));
    }
}

/// The Local group: one engine serving, one stopped, one not installed, so every button shows.
/// The recording predates the Local rows, so they ride its `_yi/settings` answer as text.
fn local(hub: &mut Hub) {
    let row = |id: &str, label: &str, kind: &str| {
        format!(
            r#"{{"id":"{id}","label":"{label}","tab":"Local","help":"","kind":{{"type":"{kind}"}},"applies":"live","value":null,"default":null}},"#
        )
    };
    let rows = [
        row("local.autoStart", "Start engines on demand", "toggle"),
        row("local.splash", "Splash engine", "json"),
        row("local.llamaCpp", "llama.cpp engine", "json"),
        row("local.mlx", "MLX engine", "json"),
    ]
    .concat();
    let recording: Vec<&str> = LISTS.lines().take(SETTINGS_READ).collect();
    let played = recording
        .join("\n")
        .replace(r#""rows":["#, &format!(r#""rows":[{rows}"#));
    if play(&mut hub.model, &played).is_err() {
        return;
    }
    let engine =
        |engine: &str, state: &str, model: Option<&str>| yd_core::reduce::state::LocalEngine {
            engine: engine.to_owned(),
            state: state.to_owned(),
            model: model.map(str::to_owned),
        };
    hub.model.wire.local = vec![
        engine(
            "splash",
            "serving",
            Some("nokeepai/Inkling-2-Mini-Unbound-GGUF:v3.1-Q4_K_M"),
        ),
        engine(
            "llama-cpp",
            "stopped",
            Some("unsloth/Qwen3-0.6B-GGUF:Q4_K_M"),
        ),
        engine("mlx", "not installed", None),
    ];
    if let Some(state) = state(hub) {
        state.group = Some("Local".to_owned());
    }
}
