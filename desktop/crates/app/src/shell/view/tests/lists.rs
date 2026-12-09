//! The composer's emoji and address lists, read from the last word as the terminal reads it.

use super::*;

fn field(runtime: &Runtime<Win>) -> Option<String> {
    by_key(&runtime.elements(), "chat-8.composer.input").and_then(|e| e.text.clone())
}

#[test]
fn a_colon_and_two_letters_list_emoji_and_return_takes_the_first() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    tap(&mut runtime, "chat-8.composer.input")?;
    strike(
        &mut runtime,
        Key::Text("ship it :fi".into()),
        Mods::default(),
    );
    let list = row_text(&runtime.elements(), "chat-8.composer.picks")?;
    assert!(list.contains(":fire: 🔥"), "{list:?}");
    strike(&mut runtime, Key::Enter, Mods::default());
    assert_eq!(field(&runtime).as_deref(), Some("ship it 🔥"));
    assert!(!live(&runtime, "chat-8.composer.picks"), "the list closes");
    Ok(())
}

#[test]
fn a_closed_shortcode_becomes_its_emoji_and_a_scheme_lists_its_address() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    tap(&mut runtime, "chat-8.composer.input")?;
    strike(
        &mut runtime,
        Key::Text("nice :tada:".into()),
        Mods::default(),
    );
    assert_eq!(field(&runtime).as_deref(), Some("nice 🎉"));
    strike(&mut runtime, Key::Text(" read yi:".into()), Mods::default());
    let list = row_text(&runtime.elements(), "chat-8.composer.picks")?;
    assert_eq!(list.trim(), "yi://");
    tap(&mut runtime, "chat-8.composer.picks.0")?;
    assert_eq!(field(&runtime).as_deref(), Some("nice 🎉 read yi://"));
    Ok(())
}
