//! A real server's goal and a turn that ends on `ask_user`, drawn in process.

use std::error::Error;

use super::super::scenes::answered;
use super::{draw, texts};

type Check = Result<(), Box<dyn Error>>;

const PANE: (f32, f32) = (780.0, 900.0);

fn said<'a>(tree: &'a [rune::ElementInfo], key: &str) -> Option<&'a str> {
    let found = tree
        .iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(key));
    found.and_then(|e| e.text.as_deref())
}

#[test]
fn the_goal_heads_the_composer_with_its_state_and_budget() -> Check {
    let rt = draw(answered, PANE)?;
    let tree = rt.elements();
    let goal = said(&tree, "chat-0.goal").ok_or_else(|| format!("no goal in {}", texts(&tree)))?;
    assert_eq!(
        goal,
        "Goal Make the reader keep up with the notebook · active · 0k/200k"
    );
    Ok(())
}
