//! A large paste in a chat's composer folds to one marker and goes out whole, as the
//! terminal's composer folds it.

use rune::ClipboardContent;

use super::*;

const BOX: &str = "chat-8.composer.input";

#[test]
fn a_long_paste_folds_to_a_marker_and_the_prompt_carries_it_whole() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    tap(&mut runtime, BOX)?;
    strike(&mut runtime, Key::Text("look: ".into()), Mods::default());
    // A real panic's backtrace: eleven lines, the shape a person pastes into a chat.
    let trace = (0..11)
        .map(|n| format!("  {n}: yd_core::reduce::step::request at crates/core/src/step.rs:{n}"))
        .collect::<Vec<_>>()
        .join("\r\n");
    runtime.paste_content(ClipboardContent::new(trace.clone()));
    rest(&mut runtime);
    let field = by_key(&runtime.elements(), BOX).and_then(|e| e.text.clone());
    assert_eq!(field.as_deref(), Some("look: [Paste #1, +11 lines]"));
    runtime.paste_content(ClipboardContent::new("short"));
    rest(&mut runtime);
    let field = by_key(&runtime.elements(), BOX).and_then(|e| e.text.clone());
    let typed = field.unwrap_or_default();
    assert!(
        typed.ends_with("lines]short"),
        "a short paste goes in as typed: {typed:?}"
    );
    strike(&mut runtime, Key::Enter, Mods::default());
    let held = runtime.state.hub.try_borrow()?;
    let id = yd_core::ids::ThreadId::new("rate-limit-uploads");
    let queued: Vec<String> = held.model.wire.queued(&id).map(str::to_owned).collect();
    let want = format!("look: {}short", trace.replace("\r\n", "\n"));
    assert_eq!(queued, vec![want], "the paste goes out whole");
    Ok(())
}
