//! Slash lines typed in a chat's composer: Yi's verbs go over `_yi/slash`, as the terminal sends them.

use yd_core::wire::event::WireEvent;

use super::*;

/// Types `words` into Everything's chat composer and presses Return.
fn typed(runtime: &mut Runtime<Win>, words: &str) -> Check {
    tap(runtime, "chat-8.composer.input")?;
    strike(runtime, Key::Text(words.into()), Mods::default());
    strike(runtime, Key::Enter, Mods::default());
    rest(runtime);
    Ok(())
}

fn slashes(lines: &[String]) -> Vec<&String> {
    lines
        .iter()
        .filter(|line| line.contains("\"_yi/slash\""))
        .collect()
}

#[test]
fn a_typed_slash_line_goes_to_yi_as_a_command_and_its_answer_shows_in_the_chat() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    let lines = sent(&runtime)?;
    typed(&mut runtime, "/goal ship the rate limiter")?;
    let line = {
        let lines = lines.borrow();
        assert!(
            !lines.iter().any(|line| line.contains("session/prompt")),
            "a command is no prompt: {lines:?}"
        );
        let found = slashes(&lines);
        let [line] = found.as_slice() else {
            return Err(format!("one slash line, not {lines:?}").into());
        };
        (*line).clone()
    };
    assert!(
        line.contains("\"line\":\"goal ship the rate limiter\""),
        "{line}"
    );
    let field = by_key(&runtime.elements(), "chat-8.composer.input").and_then(|e| e.text.clone());
    assert_eq!(field.as_deref(), Some(""), "the box is cleared");
    let id = line
        .split("\"id\":")
        .nth(1)
        .and_then(|rest| rest.split(',').next());
    // The words Yi's `/goal` answers with once it has set one.
    let reply = format!(
        r#"{{"jsonrpc":"2.0","id":{},"result":{{"text":"goal set: ship the rate limiter"}}}}"#,
        id.ok_or("no id")?
    );
    runtime.update(|win: &mut Win, _| {
        yd_ui::win::dispatch(win, yd_core::msg::Msg::Wire(WireEvent::Line(reply.clone())));
    });
    rest(&mut runtime);
    let shown: Vec<String> = runtime
        .elements()
        .iter()
        .filter_map(|e| e.text.clone())
        .collect();
    assert!(
        shown
            .iter()
            .any(|said| said.contains("goal set: ship the rate limiter")),
        "the answer is a note in the chat"
    );
    runtime.update(|win, tx| view::run(win, tx, CommandId("layout.just-chat"), Target::App));
    rest(&mut runtime);
    let doc = row_text(&runtime.elements(), "chat-8.doc")?;
    assert!(
        doc.contains("goal set: ship the rate limiter"),
        "and in Just chat: {doc:?}"
    );
    Ok(())
}

#[test]
fn the_slash_menu_lists_the_verbs_a_prefix_starts_and_return_runs_the_first() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    let lines = sent(&runtime)?;
    tap(&mut runtime, "chat-8.composer.input")?;
    strike(&mut runtime, Key::Text("/la".into()), Mods::default());
    rest(&mut runtime);
    let menu = row_text(&runtime.elements(), "chat-8.composer.commands")?;
    assert!(
        menu.contains("/lanes") && menu.contains("/land"),
        "{menu:?}"
    );
    assert!(!menu.contains("/goal"), "{menu:?}");
    strike(&mut runtime, Key::Enter, Mods::default());
    rest(&mut runtime);
    let lines = lines.borrow();
    let found = slashes(&lines);
    assert!(
        matches!(found.as_slice(), [line] if line.contains("\"line\":\"lanes\"")),
        "{lines:?}"
    );
    assert!(
        !live(&runtime, "chat-8.composer.commands"),
        "the menu closes"
    );
    Ok(())
}

#[test]
fn a_double_slash_sends_the_words_and_a_path_is_no_command() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    let lines = sent(&runtime)?;
    typed(&mut runtime, "//goal is a word here")?;
    typed(&mut runtime, "/usr/bin/env is gone")?;
    assert!(slashes(&lines.borrow()).is_empty(), "{:?}", lines.borrow());
    // The scene's thread is mid-turn, so both join its turn, as typed words do.
    let shown: Vec<String> = runtime
        .elements()
        .iter()
        .filter_map(|e| e.text.clone())
        .collect();
    for words in [
        "joins this turn · /goal is a word here",
        "joins this turn · /usr/bin/env is gone",
    ] {
        assert!(
            shown.iter().any(|said| said == words),
            "{words:?} in {shown:?}"
        );
    }
    Ok(())
}
