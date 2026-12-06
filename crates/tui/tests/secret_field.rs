use std::error::Error;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use yi_tui::composer::Composer;

const VALUE: &str = "ghp_averysecretvalue";

fn drawn(composer: &Composer) -> String {
    let mut buffer = Buffer::empty(Rect::new(0, 0, 100, 12));
    composer.render(Rect::new(0, 2, 100, 8), &mut buffer);
    buffer.content().iter().map(|cell| cell.symbol()).collect()
}

#[test]
fn a_masked_field_draws_one_glyph_per_character_and_none_of_the_text() -> Result<(), Box<dyn Error>>
{
    let mut composer = Composer::default();
    composer.set_text(VALUE);
    composer.set_masked(true);
    let shown = drawn(&composer);
    assert!(!shown.contains("ghp_"), "{shown}");
    assert!(!shown.contains("secret"), "{shown}");
    assert_eq!(shown.matches('•').count(), VALUE.chars().count(), "{shown}");
    Ok(())
}

#[test]
fn the_mask_goes_off_and_the_text_comes_back() {
    let mut composer = Composer::default();
    composer.set_text("hello");
    composer.set_masked(true);
    let masked = drawn(&composer);
    composer.set_masked(false);
    let plain = drawn(&composer);
    assert!(masked.contains('•'), "{masked}");
    assert!(!plain.contains('•'), "{plain}");
    assert!(plain.contains("hello"), "{plain}");
}
