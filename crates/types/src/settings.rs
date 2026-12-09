//! The settings page's rows: every `config.json` leaf, how it is edited, and when a saved
//! change takes hold. The daemon fills each row's value from the file and refuses an edit here.

use crate::wire::{Unknown, UnknownTag};
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Applies {
    Live,
    NextSession,
    DaemonRestart,
    ConsoleRestart,
    SoloTui,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum SettingKind {
    Toggle,
    Choice {
        options: Vec<String>,
    },
    Number {
        integer: bool,
        min: Option<Number>,
        max: Option<Number>,
    },
    Text,
    Model,
    List,
    Json,
    /// A kind this build does not know, written by a newer build; kept as written.
    #[serde(untagged)]
    Other(UnknownSetting),
}

/// The setting-kind object as read; it re-emits as serde_json writes it.
pub type UnknownSetting = Unknown<SettingTag>;

#[derive(Debug, Clone, PartialEq)]
pub struct SettingTag;

impl UnknownTag for SettingTag {
    const TAG: &'static str = "type";
    const KNOWN: &'static [&'static str] = &[
        "toggle", "choice", "number", "text", "model", "list", "json",
    ];
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingRow {
    pub id: String,
    pub label: String,
    pub tab: String,
    pub help: String,
    pub kind: SettingKind,
    pub applies: Applies,
    /// The file's value; `null` is unset, and the help names what unset means. The daemon sends
    /// a list or JSON row's entry count, except the list rows the pane edits (the routing rows).
    #[serde(default)]
    pub value: Value,
    /// What an unset toggle means, so the page flips the value in effect, not the stored one.
    #[serde(default)]
    pub default: Value,
}

pub const TABS: [&str; 7] = [
    "Models",
    "Local",
    "Permissions",
    "Tools",
    "Agents",
    "Budget",
    "Interface",
];

/// Every leaf of [`crate::config::UserConfig`], in page order; the table is data so a row is
/// one line of `settings.json`, and a table that fails to parse is no rows, which a test refuses.
pub fn rows() -> Vec<SettingRow> {
    serde_json::from_str(include_str!("settings.json")).unwrap_or_default()
}

/// The comma-separated text a config field or flag carries, as its items: trimmed, empties gone.
pub fn comma_list(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The list and JSON rows the pane edits. Every other one points at config.json: its value must
/// not leave the daemon (a key), or another control owns it (a local engine).
pub fn pane_edits(id: &str) -> bool {
    matches!(
        id,
        "routing.order"
            | "routing.only"
            | "permissions.allowWrite"
            | "permissions.allow"
            | "sandbox.egress"
            | "sandbox.hostRecipes"
            | "skills.global"
            | "node.isolation"
            | "lanes.land"
            | "console.titleWeights"
            | "console.projectOrder"
            | "open"
            | "local.splash.args"
            | "local.llamaCpp.args"
            | "local.mlx.args"
    )
}

/// Model roles that do nothing until named: the pages flag them and a session start lists them.
pub const OFF_WHEN_UNSET: [(&str, &str); 4] = [
    ("models.advisor", "no review of the work"),
    ("models.selector", "cut bash output is not narrowed"),
    ("models.rewriter", "drafts are sent as typed"),
    ("models.suggester", "no next-prompt line"),
];

pub fn off_when_unset(id: &str) -> Option<&'static str> {
    OFF_WHEN_UNSET
        .iter()
        .find(|(role, _)| *role == id)
        .map(|(_, effect)| *effect)
}

/// The one line a session start says when roles are left unset; none when all are named.
pub fn unset_roles_notice(unset: &[&str]) -> Option<String> {
    if unset.is_empty() {
        return None;
    }
    let named: Vec<String> = unset
        .iter()
        .map(|id| match off_when_unset(id) {
            Some(effect) => format!("{} ({effect})", id.trim_start_matches("models.")),
            None => (*id).to_owned(),
        })
        .collect();
    Some(format!(
        "model roles not set: {} · set them in yi console under Settings > Models",
        named.join(", ")
    ))
}

/// Why `value` cannot be saved under `row`; `null` (unset) always can.
pub fn refusal(row: &SettingRow, value: &Value) -> Option<String> {
    let fits = match (&row.kind, value) {
        (_, Value::Null) | (SettingKind::Json, _) => true,
        (SettingKind::Toggle, Value::Bool(_)) => true,
        (SettingKind::Choice { options }, Value::String(text)) => options.contains(text),
        (SettingKind::Text, Value::String(_)) => true,
        (SettingKind::Model, Value::String(text)) => text
            .split_once('/')
            .is_some_and(|(p, m)| !p.is_empty() && !m.is_empty()),
        (SettingKind::List, Value::Array(items)) => items.iter().all(Value::is_string),
        (SettingKind::Number { integer, min, max }, Value::Number(number)) => {
            return number_refusal(*integer, min.as_ref(), max.as_ref(), number)
                .map(|why| format!("{} takes {why}", row.id));
        }
        _ => false,
    };
    (!fits).then(|| format!("{} takes {}", row.id, describe(&row.kind)))
}

fn number_refusal(
    integer: bool,
    min: Option<&Number>,
    max: Option<&Number>,
    number: &Number,
) -> Option<String> {
    let as_f64 = |n: &Number| n.as_f64().unwrap_or(f64::NAN);
    if integer && number.as_u64().is_none() {
        return Some("a whole number".to_owned());
    }
    let low = min.is_some_and(|min| as_f64(number) < as_f64(min));
    let high = max.is_some_and(|max| as_f64(number) > as_f64(max));
    match (low, high, min, max) {
        (true, _, Some(min), _) => Some(format!("at least {min}")),
        (_, true, _, Some(max)) => Some(format!("at most {max}")),
        _ => None,
    }
}

fn describe(kind: &SettingKind) -> String {
    match kind {
        SettingKind::Toggle => "true or false".to_owned(),
        SettingKind::Choice { options } => format!("one of {}", options.join(", ")),
        SettingKind::Number { integer: true, .. } => "a whole number".to_owned(),
        SettingKind::Number { integer: false, .. } => "a number".to_owned(),
        SettingKind::Text => "text".to_owned(),
        SettingKind::Model => "provider/model".to_owned(),
        SettingKind::List => "a list of text".to_owned(),
        SettingKind::Json => "any JSON".to_owned(),
        SettingKind::Other(_) => "a kind this build does not know".to_owned(),
    }
}

/// The value at `id`'s dotted path in a raw config.
pub fn lookup<'a>(config: &'a Value, id: &str) -> &'a Value {
    id.split('.')
        .try_fold(config, |at, key| at.get(key))
        .unwrap_or(&Value::Null)
}

pub fn primary_model_id(primary_set: bool) -> &'static str {
    if primary_set {
        "models.primary"
    } else {
        "model"
    }
}
