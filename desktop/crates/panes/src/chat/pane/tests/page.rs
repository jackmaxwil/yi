//! A reply's Markdown as a reader tells its parts apart.

use std::error::Error;

use rune::ElementInfo;
use yd_ui::theme::scale::phone;
use yd_ui::win::Hub;

use super::super::scenes;
use super::draw;

fn of<'a>(tree: &'a [ElementInfo], words: &str) -> Result<&'a ElementInfo, Box<dyn Error>> {
    let mut found = tree.iter().filter(|e| {
        let text = e.text.as_deref().unwrap_or_default();
        text.starts_with(words) && text != "What changed?"
    });
    Ok(found.next().ok_or_else(|| format!("no {words:?}"))?)
}

/// Dies with two heading levels set at one size, a bold line over its section run into the text,
/// a heading as near the block over it as the one it heads, or a list pushed far off the edge.
#[test]
fn a_replys_headings_step_down_and_its_lists_stay_near_the_edge() -> Result<(), Box<dyn Error>> {
    let finger: fn(&mut Hub) = |hub| {
        scenes::page(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.35);
    };
    for (setup, size) in [
        (scenes::page as fn(&mut Hub), (560.0, 1_100.0)),
        (finger, (390.0, 1_330.0)),
    ] {
        let rt = draw(setup, size)?;
        let tree = rt.elements();
        let levels = ["Upload limits", "What changed", "How it was", "One thing"];
        let mut last = f32::MAX;
        for level in levels {
            let tall = of(&tree, level)?.rect[3];
            assert!(tall < last, "{level}: {tall} under {last}");
            last = tall;
        }
        let bold = of(&tree, "Next step")?.rect;
        assert_eq!(bold[3], last, "a bold line is the smallest heading");
        for (over, head, under) in [
            ("Each API key", "What changed", "Limit per key"),
            ("Ran the full", "One thing", "A restart"),
            ("let left", "Next step", "Say the word"),
        ] {
            let [over, head, under] = [of(&tree, over)?, of(&tree, head)?, of(&tree, under)?];
            let above = head.rect[1] - (over.rect[1] + over.rect[3]);
            let below = under.rect[1] - (head.rect[1] + head.rect[3]);
            assert!(above > 2.0 * below, "{above} over, {below} under");
        }
        let edge = of(&tree, "Each API key")?.rect[0];
        let steps =
            ["Limit per key", "The web app"].map(|w| of(&tree, w).map(|e| e.rect[0] - edge));
        for (depth, step) in (1u8..).zip(steps) {
            let step = step?;
            assert!(step <= 20.0 * f32::from(depth), "depth {depth}: {step}");
        }
    }
    Ok(())
}
