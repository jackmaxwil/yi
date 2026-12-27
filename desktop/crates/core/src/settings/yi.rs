//! Yi's own settings rows, read with `_yi/settings` and written with `_yi/set_default`.

use std::borrow::Cow;

use serde_json::Value;
use yi_types::settings::{SettingKind, SettingRow, pane_edits};

use crate::address::uri::Address;
use crate::command::table::{Run, Target};
use crate::ids::SettingKey;
use crate::kind::Kind;
use crate::reduce::step::commands::SETTINGS_WRITE;
use crate::settings::schema::{Choice, Control, Setting, SettingValue, Store};
use crate::settings::store::value::written;
use crate::wire::frame::Kept;

fn value_of(json: &Value) -> Option<SettingValue> {
    match json {
        Value::Null => None,
        Value::Bool(on) => Some(SettingValue::Flag(*on)),
        Value::Number(n) => n.as_f64().map(SettingValue::Number),
        Value::String(text) => Some(SettingValue::Text(text.clone().into())),
        Value::Array(_) | Value::Object(_) => Some(SettingValue::Json(json.to_string().into())),
    }
}

/// The control of a list or a table Yi sends whole: a list only when every entry is text. An
/// older server sends how many it holds, which nothing can be edited from.
fn editable(row: &SettingRow) -> Option<Control> {
    let texts = |items: &Vec<Value>| items.iter().all(Value::is_string);
    match (&row.kind, &row.value) {
        (SettingKind::List | SettingKind::Json, _) if !pane_edits(&row.id) => None,
        (SettingKind::List, Value::Null) => Some(Control::List),
        (SettingKind::List, Value::Array(items)) if texts(items) => Some(Control::List),
        (SettingKind::Json, Value::Null | Value::Array(_) | Value::Object(_)) => {
            Some(Control::Json)
        }
        _ => None,
    }
}

fn control_of(row: &SettingRow) -> Control {
    if let Some(control) = editable(row) {
        return control;
    }
    match &row.kind {
        SettingKind::Toggle => Control::Toggle,
        SettingKind::Choice { options } => {
            let choices = options.iter().map(|option| Choice {
                label: option.clone().into(),
                value: option.clone().into(),
            });
            Control::Select(Cow::Owned(choices.collect()))
        }
        SettingKind::Number {
            integer: false,
            min: Some(min),
            max: Some(max),
        } => match (min.as_f64(), max.as_f64()) {
            (Some(min), Some(max)) => Control::Slider {
                min,
                max,
                unit: "".into(),
            },
            _ => Control::Number,
        },
        SettingKind::Number { .. } => Control::Number,
        SettingKind::Text => Control::Text,
        SettingKind::Model => Control::Model,
        SettingKind::List => Control::Other("list".into()),
        SettingKind::Json => Control::Other("json value".into()),
        SettingKind::Other(_) => Control::Other("a kind this build does not know".into()),
    }
}

/// What a row says of itself, less the words that hold only where a list is typed on one line,
/// and with the file named for a reader who has none at hand.
fn help(row: &SettingRow) -> String {
    let help = row.help.replace(", comma separated", "");
    help.replace(
        "edit in config.json",
        "changed in config.json where Yi runs",
    )
}

fn setting(row: &SettingRow) -> Setting {
    Setting {
        key: SettingKey::new(row.id.as_str()),
        group: row.tab.clone().into(),
        name: row.label.clone().into(),
        description: help(row).into(),
        control: control_of(row),
        store: Store::Yi,
        default: value_of(&row.default),
        value: value_of(&row.value),
    }
}

/// The rows the server last sent, as settings. A row this build cannot read is left out.
pub fn rows(sent: &[Kept<SettingRow>]) -> Vec<Setting> {
    sent.iter().filter_map(Kept::known).map(setting).collect()
}

/// The entries of the list `id` as the server last sent it; none when it sent no such row.
pub fn list<'a>(sent: &'a [Kept<SettingRow>], id: &str) -> Option<Vec<&'a str>> {
    let row = sent
        .iter()
        .filter_map(Kept::known)
        .find(|row| row.id == id)?;
    let entries = row.value.as_array().into_iter().flatten();
    Some(entries.filter_map(Value::as_str).collect())
}

/// Whether the switch `id` is on: its value, else its default. One the server did not send is
/// on, as in the terminal.
pub fn on(sent: &[Kept<SettingRow>], id: &str) -> bool {
    let row = sent.iter().filter_map(Kept::known).find(|row| row.id == id);
    row.and_then(|row| row.value.as_bool().or(row.default.as_bool()))
        .unwrap_or(true)
}

/// The command that writes `value` (`None` unsets it) as the server's default for `key`.
pub fn write(key: &SettingKey, value: Option<&SettingValue>) -> Option<Run> {
    let target = Target::Thing(Address::new(Kind::Setting, key.as_str()).ok()?);
    let text = value.map_or_else(|| "null".to_owned(), written);
    Some(Run {
        text: Some(text),
        ..Run::new(SETTINGS_WRITE).on(target)
    })
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use serde_json::json;

    use super::*;

    fn sent(row: Value) -> Result<Vec<Kept<SettingRow>>, Box<dyn Error>> {
        Ok(vec![Kept::read(row)])
    }

    #[test]
    fn a_choice_a_number_and_a_list_become_the_controls_they_are_edited_with()
    -> Result<(), Box<dyn Error>> {
        let base = |id: &str, kind: Value, value: Value| {
            json!({"id": id, "label": id, "tab": "Models", "help": "h", "kind": kind,
                   "applies": "live", "value": value, "default": null})
        };
        let mut all = sent(base(
            "thinking",
            json!({"type": "choice", "options": ["off", "high"]}),
            json!("high"),
        ))?;
        all.extend(sent(base(
            "classifier.allowAt",
            json!({"type": "number", "integer": false, "min": 0, "max": 1}),
            Value::Null,
        ))?);
        all.extend(sent(base(
            "routing.order",
            json!({"type": "list"}),
            json!(3),
        ))?);
        let made = rows(&all);
        assert!(matches!(&made[0].control, Control::Select(c) if c.len() == 2));
        assert_eq!(made[0].value, Some(SettingValue::Text("high".into())));
        assert!(
            matches!(made[1].control, Control::Slider { min, max, .. } if min == 0.0 && max == 1.0)
        );
        assert!(matches!(&made[2].control, Control::Other(kind) if kind == "list"));
        assert_eq!(made[0].group, "Models", "a row's tab is its group");
        Ok(())
    }

    /// Dies with a list a person cannot add to, or with one an older server counted, a key's
    /// table or a list of other things offered for an edit that would lose what it holds.
    #[test]
    fn only_a_list_yi_sends_whole_is_edited() -> Result<(), Box<dyn Error>> {
        let made = |id: &str, kind: &str, value: Value| -> Result<Control, Box<dyn Error>> {
            let row = sent(json!({"id": id, "label": id, "tab": "Models", "help": "h",
                "kind": {"type": kind}, "applies": "live", "value": value, "default": null}))?;
            let mut rows = rows(&row);
            Ok(rows.pop().ok_or("the row was not read")?.control)
        };
        let list = made("routing.order", "list", json!(["DeepInfra", "Größe"]))?;
        assert_eq!(list, Control::List);
        assert_eq!(made("lanes.land", "list", Value::Null)?, Control::List);
        assert_eq!(
            made("open", "json", json!([{"name": "Zed"}]))?,
            Control::Json
        );
        for (id, kind, value) in [
            ("routing.order", "list", json!(3)),
            ("routing.order", "list", json!(["a", 1])),
            ("models.recent", "list", json!(["a/b"])),
            ("providers", "json", json!({})),
        ] {
            let control = made(id, kind, value)?;
            assert!(matches!(control, Control::Other(_)), "{id}: {control:?}");
        }
        Ok(())
    }
}
