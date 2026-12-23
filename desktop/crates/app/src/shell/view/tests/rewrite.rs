//! The composer's rewrite control: ⌘I picks a length, Return has Yi rewrite the draft first.

use yd_core::reduce::threads::RewriteLength;
use yd_core::wire::event::WireEvent;

use super::*;

fn field(runtime: &Runtime<Win>) -> Option<String> {
    by_key(&runtime.elements(), "chat-8.composer.input").and_then(|e| e.text.clone())
}

fn marker(runtime: &Runtime<Win>) -> Result<String, Box<dyn Error>> {
    row_text(&runtime.elements(), "chat-8.composer.rewrite")
}

#[test]
fn return_rewrites_the_draft_return_again_sends_it_and_esc_puts_the_words_back() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    assert!(
        !live(&runtime, "chat-8.composer.rewrite"),
        "no rewriter, no control"
    );
    // What `_meta.yi.rewriter` says of a session with a rewriter model.
    runtime.update(|win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            for thread in hub.model.wire.threads.values_mut() {
                thread.rewriter = Some(RewriteLength::Medium);
            }
        }
    });
    rest(&mut runtime);
    assert!(
        marker(&runtime)?.contains("[medium]"),
        "{:?}",
        marker(&runtime)
    );
    let lines = sent(&runtime)?;
    tap(&mut runtime, "chat-8.composer.input")?;
    strike(&mut runtime, Key::Command('i'), cmd());
    assert!(
        marker(&runtime)?.contains("[long]"),
        "{:?}",
        marker(&runtime)
    );
    strike(&mut runtime, Key::Text("fix it".into()), Mods::default());
    {
        let lines = lines.borrow();
        let picked: Vec<&String> = lines
            .iter()
            .filter(|l| l.contains(r#""method":"_yi/rewrite_length""#))
            .collect();
        let [line] = picked.as_slice() else {
            return Err(format!("one length pick, not {lines:?}").into());
        };
        assert!(
            line.contains(r#""length":"long""#),
            "the pick reaches the server: {line}"
        );
        assert!(
            line.contains(r#""sessionId""#),
            "the length pick names the thread: {line}"
        );
    }
    strike(&mut runtime, Key::Enter, Mods::default());
    let line = {
        let lines = lines.borrow();
        let asked: Vec<&String> = lines
            .iter()
            .filter(|l| l.contains(r#""method":"_yi/rewrite""#))
            .collect();
        let [line] = asked.as_slice() else {
            return Err(format!("one rewrite, not {lines:?}").into());
        };
        assert!(
            !lines.iter().any(|l| l.contains("session/prompt")),
            "{lines:?}"
        );
        (*line).clone()
    };
    assert!(
        marker(&runtime)?.contains("improving"),
        "{:?}",
        marker(&runtime)
    );
    strike(&mut runtime, Key::Text("x".into()), Mods::default());
    assert_eq!(
        field(&runtime).as_deref(),
        Some("fix it"),
        "the draft waits unedited"
    );
    let id = line
        .split("\"id\":")
        .nth(1)
        .and_then(|rest| rest.split(',').next());
    let reply = format!(
        r#"{{"jsonrpc":"2.0","id":{},"result":{{"text":"Fix the failing upload test."}}}}"#,
        id.ok_or("no id")?
    );
    runtime.update(move |win: &mut Win, _| {
        yd_ui::win::dispatch(win, yd_core::msg::Msg::Wire(WireEvent::Line(reply.clone())));
    });
    rest(&mut runtime);
    assert_eq!(
        field(&runtime).as_deref(),
        Some("Fix the failing upload test.")
    );
    assert!(
        marker(&runtime)?.contains("improved"),
        "{:?}",
        marker(&runtime)
    );
    strike(&mut runtime, Key::Escape, Mods::default());
    assert_eq!(field(&runtime).as_deref(), Some("fix it"));
    assert!(
        marker(&runtime)?.contains("as typed"),
        "{:?}",
        marker(&runtime)
    );
    strike(&mut runtime, Key::Enter, Mods::default());
    // The scene's thread is mid-turn, so the words wait as a queued prompt.
    let shown: Vec<String> = runtime
        .elements()
        .iter()
        .filter_map(|e| e.text.clone())
        .collect();
    assert!(
        shown.iter().any(|said| said == "queued · fix it"),
        "{shown:?}"
    );
    Ok(())
}

/// Dies with a phone that cannot say a word while a turn runs: its one button was Stop.
#[test]
fn a_phones_button_sends_what_is_written_while_a_turn_runs() -> Check {
    let mut runtime = runtime("shell/narrow")?;
    rest(&mut runtime);
    let send = |runtime: &Runtime<Win>| {
        let shown = runtime.elements();
        let mut live = shown.iter().filter(|e| !e.exiting);
        let send = live.find(|e| {
            let key = e.key.as_deref();
            key.is_some_and(|key| key.ends_with(".composer.send"))
        })?;
        Some((send.key.clone()?, send.label.clone()))
    };
    let (key, label) = send(&runtime).ok_or("no button")?;
    assert_eq!(label.as_deref(), Some("Stop"), "nothing is written");
    tap(&mut runtime, &key.replace(".send", ".input"))?;
    strike(
        &mut runtime,
        Key::Text("and the tests".into()),
        Mods::default(),
    );
    rest(&mut runtime);
    let (_, label) = send(&runtime).ok_or("no button")?;
    assert_eq!(label.as_deref(), Some("Send"), "words wait to be sent");
    Ok(())
}

/// Dies with the draft sent as typed: the Send button, a phone's one way to send, skipped the
/// rewrite that Return asked for. The way back is a press, since a phone has no Esc.
#[test]
fn the_send_button_rewrites_the_draft_too_and_a_press_puts_the_words_back() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    runtime.update(|win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            for thread in hub.model.wire.threads.values_mut() {
                thread.rewriter = Some(RewriteLength::Medium);
                // The scene's turn runs, and a running turn's button is Stop.
                thread.state = yd_core::reduce::threads::Run::Idle { stop: None };
            }
        }
    });
    rest(&mut runtime);
    let lines = sent(&runtime)?;
    tap(&mut runtime, "chat-8.composer.input")?;
    strike(&mut runtime, Key::Text("fix it".into()), Mods::default());
    tap(&mut runtime, "chat-8.composer.send")?;
    let said = |method: &str| {
        let needle = format!(r#""method":"{method}""#);
        lines
            .borrow()
            .iter()
            .filter(|l| l.contains(&needle))
            .count()
    };
    assert_eq!((said("_yi/rewrite"), said("session/prompt")), (1, 0));
    assert_eq!(
        field(&runtime).as_deref(),
        Some("fix it"),
        "still in the box"
    );
    tap(&mut runtime, "chat-8.composer.rewrite.back")?;
    assert!(marker(&runtime)?.contains("as typed"));
    tap(&mut runtime, "chat-8.composer.send")?;
    assert_eq!((said("_yi/rewrite"), said("session/prompt")), (1, 1));
    Ok(())
}
