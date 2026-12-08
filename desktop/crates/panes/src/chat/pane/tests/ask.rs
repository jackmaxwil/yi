//! A real server's goal and a turn that ends on `ask_user`, drawn in process.

use std::error::Error;

use super::super::scenes::{answered, asked};
use super::plan::{inside, sent};
use super::{draw, press, texts};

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

/// Two questions page one at a time, the second with no descriptions, and go as one prompt.
#[test]
fn a_turn_ended_on_ask_user_shows_its_questions_and_the_options_answer_them() -> Check {
    let mut rt = draw(asked, PANE)?;
    let tree = rt.elements();
    let prompt = said(&tree, "chat-0.question.prompt");
    let all = texts(&tree);
    assert_eq!(
        prompt,
        Some("Keep the reader's cache, or drop it?"),
        "{all}"
    );
    assert!(all.contains("QUESTION · 1 of 2"), "{all}");
    let first = inside(&tree, "chat-0.question.option.1")?;
    assert_eq!(first, "1  Keep the cache");
    let sent = sent(&mut rt)?;
    press(&mut rt, "chat-0.question.option.2")?;
    let tree = rt.elements();
    let prompt = said(&tree, "chat-0.question.prompt");
    assert_eq!(prompt, Some("How stale may a read be?"), "{}", texts(&tree));
    assert!(
        sent.borrow()
            .iter()
            .all(|line| !line.contains("session/prompt"))
    );
    press(&mut rt, "chat-0.question.option.1")?;
    let lines = sent.borrow();
    let reply = lines.iter().find(|line| line.contains("session/prompt"));
    let reply = reply.ok_or_else(|| format!("no reply sent: {lines:?}"))?;
    let both = r#"or drop it? → Drop the cache\nHow stale may a read be? → One second""#;
    assert!(reply.contains(both), "{reply}");
    Ok(())
}

#[test]
fn an_answered_question_leaves_no_card() -> Check {
    let rt = draw(answered, PANE)?;
    let tree = rt.elements();
    assert!(
        said(&tree, "chat-0.question.prompt").is_none(),
        "{}",
        texts(&tree)
    );
    Ok(())
}
