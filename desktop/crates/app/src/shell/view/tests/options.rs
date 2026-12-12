//! The terminal's model and effort keys in a chat's composer: Ctrl-P steps the model, Shift-Tab
//! and Option-Tab the effort, Option-M opens the picker.

use super::*;

const BOX: &str = "chat-8.composer.input";
/// A real server's options (`openrelay` models, effort `off` to `high`, at `high`), told for
/// the scene's thread: the recording's own session id swapped for the scene's.
const RECORDED: &str = include_str!("../../../../../../fixtures/wire/child-turn.jsonl");
/// Two models, the one the scene's thread answered with first and another in front.
const TWO: &str = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"rate-limit-uploads","update":{"sessionUpdate":"_yi/config","configOptions":[{"configId":"model","name":"Model","type":"select","currentValue":"anthropic/claude-sonnet-5","options":[{"value":"anthropic/claude-opus-5-5","name":"Opus 5.5"},{"value":"anthropic/claude-sonnet-5","name":"Sonnet 5"}]}]}}}"#;

fn told(runtime: &mut Runtime<Win>, line: String) {
    runtime.update(move |win, _| {
        let line = yd_core::wire::event::WireEvent::Line(line);
        yd_ui::win::dispatch(win, yd_core::msg::Msg::Wire(line));
    });
    rest(runtime);
}

fn recorded() -> Result<String, Box<dyn Error>> {
    let line = RECORDED
        .lines()
        .find(|line| line.contains("\"_yi/config\""));
    let line = line.ok_or("the recording tells its options")?;
    let frame = line.strip_prefix(r#"{"dir":"recv","frame":"#);
    let frame = frame
        .and_then(|f| f.strip_suffix('}'))
        .ok_or("a received frame")?;
    Ok(frame.replace("01a1e61c-346d-7d30-bc3c-4fd4950d0f87", "rate-limit-uploads"))
}

fn sets(lines: &[String]) -> Vec<&String> {
    lines
        .iter()
        .filter(|l| l.contains("set_config_option"))
        .collect()
}

fn ctrl() -> Mods {
    Mods {
        ctrl: true,
        cmd: !cfg!(target_os = "macos"),
        ..Mods::default()
    }
}

fn alt() -> Mods {
    Mods {
        alt: true,
        ..Mods::default()
    }
}

#[test]
fn shift_tab_raises_the_effort_and_option_tab_lowers_it() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    told(&mut runtime, recorded()?);
    let lines = sent(&runtime)?;
    tap(&mut runtime, BOX)?;
    strike(&mut runtime, Key::Tab, alt());
    let lowered = sets(&lines.borrow())
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    let [line] = lowered.as_slice() else {
        return Err(format!("one option set, not {lowered:?}").into());
    };
    assert!(
        line.contains("thought_level") && line.contains("\"medium\""),
        "{line}"
    );
    strike(
        &mut runtime,
        Key::Tab,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(
        sets(&lines.borrow()).len(),
        1,
        "high is the top: nothing more is set"
    );
    assert!(
        by_key(&runtime.elements(), BOX).is_some_and(|e| e.focused),
        "Shift-Tab with an effort to set keeps the keyboard in the box"
    );
    Ok(())
}

#[test]
fn ctrl_p_steps_to_another_model_answered_with_and_option_m_opens_the_picker() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    told(&mut runtime, TWO.to_owned());
    let lines = sent(&runtime)?;
    tap(&mut runtime, BOX)?;
    strike(&mut runtime, Key::Text("p".into()), ctrl());
    let stepped = sets(&lines.borrow())
        .into_iter()
        .cloned()
        .collect::<Vec<_>>();
    let [line] = stepped.as_slice() else {
        return Err(format!("one option set, not {stepped:?}").into());
    };
    assert!(line.contains("\"anthropic/claude-opus-5-5\""), "{line}");
    assert!(runtime.popup_menu().is_none(), "a step opens no menu");
    strike(&mut runtime, Key::Text("m".into()), alt());
    assert!(
        runtime.popup_menu().is_some(),
        "Option-M opens the model picker"
    );
    Ok(())
}

#[test]
fn ctrl_p_with_one_model_answered_with_opens_the_picker_instead() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    told(&mut runtime, recorded()?);
    let lines = sent(&runtime)?;
    tap(&mut runtime, BOX)?;
    strike(&mut runtime, Key::Text("p".into()), ctrl());
    assert!(sets(&lines.borrow()).is_empty(), "no model to step to");
    let menu = runtime.popup_menu().ok_or("Ctrl-P opened no menu")?;
    assert!(
        menu.find("thought_level=medium").is_some(),
        "the model picker's own items"
    );
    Ok(())
}

#[test]
fn shift_tab_with_no_effort_to_set_still_moves_the_keyboard_back() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    told(&mut runtime, TWO.to_owned());
    let lines = sent(&runtime)?;
    tap(&mut runtime, BOX)?;
    strike(
        &mut runtime,
        Key::Tab,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert!(sets(&lines.borrow()).is_empty(), "no effort is set");
    let held = by_key(&runtime.elements(), BOX).is_some_and(|e| e.focused);
    assert!(
        !held,
        "the box gives the keyboard back, as Shift-Tab does in any field"
    );
    Ok(())
}
