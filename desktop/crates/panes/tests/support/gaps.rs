//! What the terminal does that the apps once did not, done in the app's own window over a real
//! server's recording. Desktop's tests and the phone's run it: both do all of it.

use std::error::Error;

use rune::{ElementInfo, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use yd_core::pane::PaneKind;
use yd_core::wire::replay::play;
use yd_ui::grid_view::view;
use yd_ui::win::Win;

use super::does::{App, Sent, ending, playing, says, settle, tap};

type Fault = Box<dyn Error>;
type Check = Result<(), Fault>;

/// A server's answers to the lists an app reads, its settings' last.
const LISTS: &str = include_str!("../../../../fixtures/wire/lists.jsonl");
const SETTINGS: usize = 41;

/// The last request the app made of `method`, taken off the ones it sent.
fn asked(sent: &Sent, method: &str) -> Result<Value, Fault> {
    let mut sent = sent.borrow_mut();
    let named = format!("\"method\":\"{method}\"");
    let at = sent.iter().rposition(|line| line.contains(&named));
    let at = at.ok_or_else(|| format!("{method} was not asked: {sent:?}"))?;
    Ok(serde_json::from_str(&sent.remove(at))?)
}

/// The server's answer to `request`: `result` or `error`, and what it holds.
fn answer(runtime: &mut Runtime<Win>, request: &Value, part: &str, holds: &Value) -> Check {
    let frame =
        json!({"dir": "recv", "frame": {"jsonrpc": "2.0", "id": request["id"], part: holds}});
    play(
        &mut runtime.state.hub.try_borrow_mut()?.model,
        &frame.to_string(),
    )?;
    settle(runtime);
    Ok(())
}

fn write(runtime: &mut Runtime<Win>, words: &str) {
    runtime.key(KeyEvent {
        key: Key::Text(words.into()),
        mods: Mods::default(),
    });
    settle(runtime);
}

fn press(runtime: &mut Runtime<Win>, key: Key) {
    runtime.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    settle(runtime);
}

/// Every pressed part whose key holds `within`, and how tall it is on the glass.
fn heights(runtime: &Runtime<Win>, within: &str) -> Vec<(String, f32)> {
    let zoom = runtime.zoom();
    let all = runtime.elements();
    let pressed = |e: &&ElementInfo| {
        let role = matches!(e.role, "button" | "textbox" | "textfield" | "input");
        !e.exiting && role && e.key.as_deref().is_some_and(|key| key.contains(within))
    };
    let tall = |e: &ElementInfo| (e.key.clone().unwrap_or_default(), e.rect[3] * zoom);
    all.iter().filter(pressed).map(tall).collect()
}

/// The app's settings, with `words` typed in the search over them.
fn settings(app: &App, runtime: &mut Runtime<Win>, words: &str) -> Check {
    // A Mac draws them in a window of their own, as wide as this pane beside the chat alone.
    let mac = app.size.0 > 1000.0;
    if mac {
        runtime.set_viewport((2000.0, 900.0), 1.0);
    }
    runtime.update(move |win, tx| {
        if mac {
            view::act(win, tx, view::Act::Show("just-chat"));
        }
        view::show_pane(win, tx, PaneKind::Settings);
    });
    settle(runtime);
    tap(runtime, ".search.input")?;
    write(runtime, words);
    Ok(())
}

/// The recorded rows with `values` in place of what the server's own machine held.
fn rows_with(values: &[(&str, Value)]) -> Result<Value, Fault> {
    let recorded = LISTS.lines().take(SETTINGS);
    let read = recorded.last().ok_or("no settings recorded")?;
    let mut read: Value = serde_json::from_str(read)?;
    let mut rows = read["frame"]["result"]["rows"].take();
    for row in rows.as_array_mut().ok_or("no rows")? {
        let held = values.iter().find(|(id, _)| row["id"] == *id);
        if let Some((_, value)) = held {
            row["value"] = value.clone();
        }
    }
    Ok(json!({ "rows": rows }))
}

/// A list setting is added to, put in another order and taken from, each change sent whole; the
/// row follows at once, and goes back to what Yi holds when Yi refuses.
pub fn a_list_setting_is_edited_in_place(app: &App, least: f32) -> Check {
    let (mut runtime, sent) = playing(app, LISTS, SETTINGS)?;
    settings(app, &mut runtime, "routing.order")?;
    let row = ".control.routing.order";
    tap(&mut runtime, row)?;
    // Opening reads the list again: another app may have changed it since.
    let read = asked(&sent, "_yi/settings")?;
    let held = |list: &Value| rows_with(&[("routing.order", list.clone())]);
    answer(&mut runtime, &read, "result", &held(&json!(["Größe AG"]))?)?;
    assert!(says(&runtime, "Größe AG"));
    let small: Vec<_> = heights(&runtime, row)
        .into_iter()
        .filter(|(key, tall)| !key.ends_with(row) && *tall < least)
        .collect();
    assert!(small.is_empty(), "too small to press: {small:?}");

    tap(&mut runtime, &format!("{row}.add"))?;
    write(&mut runtime, "  DeepInfra ");
    let typed = ending(&runtime, &format!("{row}.add"))?.text;
    assert_eq!(typed.as_deref(), Some("  DeepInfra "), "drawn as typed");
    press(&mut runtime, Key::Enter);
    let set = asked(&sent, "_yi/set_default")?;
    assert_eq!(
        set["params"],
        json!({"id": "routing.order", "value": ["Größe AG", "DeepInfra"]})
    );
    // A second change before the answer is made to the list as it is drawn, not to the old one.
    tap(&mut runtime, &format!("{row}.raise.1"))?;
    let raised = asked(&sent, "_yi/set_default")?;
    let both = json!(["DeepInfra", "Größe AG"]);
    assert_eq!(raised["params"]["value"], both);
    answer(
        &mut runtime,
        &set,
        "result",
        &held(&json!(["Größe AG", "DeepInfra"]))?,
    )?;
    answer(&mut runtime, &raised, "result", &held(&both)?)?;

    tap(&mut runtime, &format!("{row}.remove.0"))?;
    let cut = asked(&sent, "_yi/set_default")?;
    assert_eq!(cut["params"]["value"], json!(["Größe AG"]));
    let why = json!({"code": -32602, "message": "routing.order: the file is locked"});
    answer(&mut runtime, &cut, "error", &why)?;
    assert!(says(&runtime, "the file is locked"), "the refusal is said");
    ending(&runtime, &format!("{row}.remove.1"))?;

    for _ in 0..2 {
        tap(&mut runtime, &format!("{row}.remove.0"))?;
        let cut = asked(&sent, "_yi/set_default")?;
        let left = cut["params"]["value"].clone();
        answer(&mut runtime, &cut, "result", &held(&left)?)?;
        if left.is_null() {
            break;
        }
    }
    assert!(ending(&runtime, &format!("{row}.remove.0")).is_err());
    // An empty entry is not sent, and the pane says why nothing happened.
    tap(&mut runtime, &format!("{row}.go"))?;
    assert!(says(&runtime, "Type an entry first, then Add"));
    assert!(asked(&sent, "_yi/set_default").is_err());
    tap(&mut runtime, &format!("{row}.done"))?;
    assert!(ending(&runtime, &format!("{row}.add")).is_err(), "it shuts");
    Ok(())
}

/// A server from before the lists were sent whole says how many it holds: nothing to edit.
pub fn a_counted_list_is_only_read(app: &App) -> Check {
    let (mut runtime, sent) = playing(app, LISTS, SETTINGS)?;
    settings(app, &mut runtime, "routing.order")?;
    tap(&mut runtime, ".control.routing.order")?;
    let read = asked(&sent, "_yi/settings")?;
    let counted = rows_with(&[("routing.order", json!(3))])?;
    answer(&mut runtime, &read, "result", &counted)?;
    assert!(ending(&runtime, ".control.routing.order.add").is_err());
    Ok(())
}
