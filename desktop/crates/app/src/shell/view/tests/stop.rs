//! Esc twice in a chat's composer stops the running turn, as Esc Esc does in the terminal.

use super::*;

fn cancels(lines: &[String]) -> usize {
    let cancel = |line: &&String| line.contains("\"session/cancel\"");
    lines.iter().filter(cancel).count()
}

#[test]
fn one_esc_says_a_second_stops_the_turn_and_the_second_does() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    let lines = sent(&runtime)?;
    tap(&mut runtime, "chat-8.composer.input")?;
    // With words in the box, Esc is not the waiting card's Deny.
    strike(
        &mut runtime,
        Key::Text("and the docs".into()),
        Mods::default(),
    );
    strike(&mut runtime, Key::Escape, Mods::default());
    rest(&mut runtime);
    assert!(
        live(&runtime, "chat-8.composer.stopping"),
        "the first Esc says what a second does"
    );
    assert_eq!(cancels(&lines.borrow()), 0, "one Esc stops nothing");
    strike(&mut runtime, Key::Text("!".into()), Mods::default());
    rest(&mut runtime);
    assert!(
        !live(&runtime, "chat-8.composer.stopping"),
        "another key forgets it"
    );
    strike(&mut runtime, Key::Escape, Mods::default());
    strike(&mut runtime, Key::Escape, Mods::default());
    rest(&mut runtime);
    assert_eq!(cancels(&lines.borrow()), 1, "two in a row stop the turn");
    Ok(())
}
