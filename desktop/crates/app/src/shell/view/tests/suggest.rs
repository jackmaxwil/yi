//! The next prompt Yi offers, in the empty composer: the keys the terminal gives it.

use yd_core::reduce::threads::Suggestion;

use super::*;

/// Every thread offers `text`, as once `_yi/suggest` answered with it.
fn offer(runtime: &mut Runtime<Win>, text: &str) {
    let shown = Suggestion::Showing(text.to_owned());
    runtime.update(move |win, _| {
        if let Ok(mut hub) = win.hub.try_borrow_mut() {
            for thread in hub.model.wire.threads.values_mut() {
                thread.suggestion = shown.clone();
            }
        }
    });
    rest(runtime);
}

/// Whether the chat's own thread dropped its offer: every other thread still holds one.
fn dropped(runtime: &Runtime<Win>) -> Result<bool, Box<dyn Error>> {
    let hub = runtime.state.hub.try_borrow()?;
    let threads = hub.model.wire.threads.values();
    let quiet = threads
        .filter(|t| t.suggestion == Suggestion::Quiet)
        .count();
    Ok(quiet == 1)
}

fn field(runtime: &Runtime<Win>) -> Option<String> {
    by_key(&runtime.elements(), "chat-8.composer.input").and_then(|e| e.text.clone())
}

#[test]
fn return_sends_the_offered_prompt_and_space_takes_it_to_edit() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    tap(&mut runtime, "chat-8.composer.input")?;
    offer(&mut runtime, "Run the upload tests.");
    strike(&mut runtime, Key::Text(" ".into()), Mods::default());
    assert_eq!(field(&runtime).as_deref(), Some("Run the upload tests "));
    assert!(dropped(&runtime)?, "the chat's thread offers nothing now");
    strike(&mut runtime, Key::Text("now".into()), Mods::default());
    strike(&mut runtime, Key::Enter, Mods::default());
    offer(&mut runtime, "Commit the change");
    strike(&mut runtime, Key::Enter, Mods::default());
    // The scene's thread is mid-turn, so both join its turn, as typed words do.
    let shown: Vec<String> = runtime
        .elements()
        .iter()
        .filter_map(|e| e.text.clone())
        .collect();
    for words in [
        "joins this turn · Run the upload tests now",
        "joins this turn · Commit the change",
    ] {
        assert!(
            shown.iter().any(|said| said == words),
            "{words:?} in {shown:?}"
        );
    }
    assert_eq!(field(&runtime).as_deref(), Some(""));
    Ok(())
}

#[test]
fn esc_drops_the_offer_and_any_other_key_drops_it_and_types() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    tap(&mut runtime, "chat-8.composer.input")?;
    offer(&mut runtime, "Run the upload tests");
    strike(&mut runtime, Key::Escape, Mods::default());
    assert!(dropped(&runtime)?, "the chat's thread offers nothing now");
    assert_eq!(field(&runtime).as_deref(), Some(""));
    offer(&mut runtime, "Run the upload tests");
    strike(&mut runtime, Key::Text("w".into()), Mods::default());
    assert!(dropped(&runtime)?, "the chat's thread offers nothing now");
    assert_eq!(field(&runtime).as_deref(), Some("w"));
    Ok(())
}
