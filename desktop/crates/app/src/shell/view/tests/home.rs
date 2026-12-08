//! The home view, New chat over threads that exist: its top bar and the chips that pick
//! what the next thread starts with, pressed as a person presses them.

use yd_panes::new_chat::view::PROJECT;
use yd_ui::grid_view::picker::BUTTON;

use super::*;

const MODE: &str = "new-chat.composer.mode";
const MODEL: &str = "new-chat.composer.model";
/// The shown thread's options again, its effort offered high or low.
const EFFORTS: &str = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"rate-limit-the-upload-endpoint","update":{"sessionUpdate":"_yi/config","contextWindow":200000,"configOptions":[{"configId":"mode","name":"Mode","type":"select","currentValue":"supervised","options":[{"value":"supervised","name":"Supervised"}]},{"configId":"model","name":"Model","type":"select","currentValue":"anthropic/claude-opus-5-5","options":[{"value":"anthropic/claude-opus-5-5","name":"Opus 5.5"}]},{"configId":"thought_level","name":"Effort","type":"select","currentValue":"high","options":[{"value":"high","name":"High"},{"value":"low","name":"Low"}]}]}}}"#;

#[test]
fn new_chat_keeps_the_top_bar_and_its_panes_button_at_the_right() -> Check {
    let mut runtime = runtime("shell/new-chat")?;
    rest(&mut runtime);
    let shown = runtime.elements();
    assert!(live(&runtime, "new-chat.chat-column"), "New chat shows");
    let bar = by_key(&shown, "shell.top-bar").ok_or("New chat has no top bar")?;
    let panes = by_key(&shown, BUTTON).ok_or("no Panes button")?;
    let right = |rect: [f32; 4]| rect[0] + rect[2];
    assert!(
        right(bar.rect) - right(panes.rect) < 24.0,
        "Panes sits at the bar's right end: {:?} in {:?}",
        panes.rect,
        bar.rect
    );
    let title = row_text(&shown, "shell.title")?;
    assert!(title.starts_with("atlas-api / New chat"), "{title:?}");
    drop(shown);
    tap(&mut runtime, BUTTON)?;
    assert!(
        live(&runtime, "grid.panel"),
        "a press opens the panes panel"
    );
    Ok(())
}

#[test]
fn new_chats_mode_model_and_project_chips_each_open_their_menu() -> Check {
    for (key, item) in [
        (MODE, "mode=supervised"),
        (MODEL, "model=anthropic/claude-opus-5-5"),
        (MODEL, "thought_level=high"),
    ] {
        let mut runtime = runtime("shell/new-chat")?;
        rest(&mut runtime);
        tap(&mut runtime, key)?;
        let menu = runtime
            .popup_menu()
            .ok_or(format!("{key} opened no menu"))?;
        assert!(menu.find(item).is_some(), "{key} offers {item}");
    }
    let mut runtime = runtime("shell/new-chat")?;
    rest(&mut runtime);
    tap(&mut runtime, PROJECT)?;
    assert!(runtime.popup_menu().is_some(), "the project chip's menu");
    Ok(())
}

#[test]
fn a_pick_in_new_chat_sets_the_new_thread_and_leaves_the_shown_one_alone() -> Check {
    let mut runtime = runtime("shell/new-chat")?;
    runtime.update(|win, _| {
        let line = yd_core::wire::event::WireEvent::Line(EFFORTS.to_owned());
        yd_ui::win::dispatch(win, yd_core::msg::Msg::Wire(line));
    });
    rest(&mut runtime);
    let lines = sent(&runtime)?;
    tap(&mut runtime, MODEL)?;
    runtime.resolve_popup(Some("thought_level=low"))?;
    rest(&mut runtime);
    let chip = row_text(&runtime.elements(), MODEL)?;
    assert_eq!(chip, "Opus 5.5 · Low", "the chip says what was picked");
    assert!(
        !lines
            .borrow()
            .iter()
            .any(|l| l.contains("set_config_option")),
        "the thread shown before is not changed: {:?}",
        lines.borrow()
    );
    tap(&mut runtime, "new-chat.composer.input")?;
    strike(&mut runtime, Key::Text("go".into()), Mods::default());
    strike(&mut runtime, Key::Enter, Mods::default());
    let asked = lines
        .borrow()
        .iter()
        .find(|l| l.contains("session/new"))
        .cloned();
    let asked = asked.ok_or("no session/new")?;
    let id = asked.split("\"id\":").nth(1);
    let id = id
        .and_then(|rest| rest.split([',', '}']).next())
        .ok_or("no id")?;
    let made = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"sessionId":"fresh"}}}}"#);
    runtime.update(move |win, _| {
        let line = yd_core::wire::event::WireEvent::Line(made);
        yd_ui::win::dispatch(win, yd_core::msg::Msg::Wire(line));
    });
    rest(&mut runtime);
    let after: Vec<String> = lines.borrow().iter().skip(1).cloned().collect();
    let set = after.iter().position(|l| l.contains("set_config_option"));
    let prompt = after.iter().position(|l| l.contains("session/prompt"));
    let set = set.ok_or(format!("the new thread was not set: {after:?}"))?;
    assert!(
        after[set].contains(r#""sessionId":"fresh""#),
        "{}",
        after[set]
    );
    assert!(after[set].contains(r#""value":"low""#), "{}", after[set]);
    assert!(
        prompt.is_some_and(|p| p > set),
        "set before its first prompt: {after:?}"
    );
    Ok(())
}
