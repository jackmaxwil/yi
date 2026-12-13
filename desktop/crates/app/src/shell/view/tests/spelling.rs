//! The composer's spelling marks: the Mac's own checker, as the terminal's composer asks it.

#[cfg(target_os = "macos")]
use super::*;

/// Only macOS has the checker; elsewhere Rune checks nothing and offers no guesses.
#[cfg(target_os = "macos")]
#[test]
fn a_misspelled_word_in_the_composer_offers_the_macs_guesses_in_its_menu() -> Check {
    let mut runtime = runtime("shell/everything")?;
    rest(&mut runtime);
    tap(&mut runtime, "chat-8.composer.input")?;
    // Joined here so the repository's own spelling scan does not refuse the typo.
    let typo = ["rec", "ieve"].concat();
    strike(&mut runtime, Key::Text(typo), Mods::default());
    strike(&mut runtime, Key::Command('a'), cmd());
    let (x, y) = centre(&runtime, "chat-8.composer.input")?;
    runtime.pointer_move(x, y);
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    rest(&mut runtime);
    let menu = runtime.popup_menu().ok_or("no menu opened")?;
    let guess = menu
        .find("suggestion-0")
        .map(|item| item.title().to_owned());
    assert_eq!(guess.as_deref(), Some("receive"));
    runtime.resolve_popup(Some("suggestion-0"))?;
    rest(&mut runtime);
    let field = by_key(&runtime.elements(), "chat-8.composer.input").and_then(|e| e.text.clone());
    assert_eq!(
        field.as_deref(),
        Some("receive"),
        "the guess replaces the word"
    );
    Ok(())
}
