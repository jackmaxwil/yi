use std::error::Error;

use yi_context::{Charge, FitRules, Tokens, budget_for, excerpt_text, fit_window};
use yi_types::message::{AgentMessage, UserContent};

type TestResult = Result<(), Box<dyn Error>>;

fn user(text: &str) -> AgentMessage {
    AgentMessage::user_input(UserContent::Text(text.to_owned()), 1)
}

#[test]
fn budget_is_exact_at_the_floor_and_errors_one_token_below() -> TestResult {
    let window = Tokens(100);
    let cap = Tokens(20);
    let scaffold = Tokens(30);
    assert_eq!(budget_for(window, cap, scaffold, Tokens(50))?, Tokens(50));
    let error = budget_for(window, cap, scaffold, Tokens(51))
        .err()
        .ok_or("expected OverheadTooLarge")?;
    assert_eq!(error.window, window);
    assert_eq!(error.output_cap, cap);
    assert_eq!(error.scaffold, scaffold);
    assert_eq!(error.minimum, Tokens(51));
    Ok(())
}

#[test]
fn excerpt_keeps_head_and_tail_within_the_limit() -> TestResult {
    let text = format!("start {} end", "m".repeat(4000));
    let limit = Tokens(60);
    let out = excerpt_text(&text, limit, Charge::default()).ok_or("expected an excerpt")?;
    assert!(Charge::default().text(&out) <= limit);
    assert!(out.starts_with("start"));
    assert!(out.ends_with("end"));
    assert!(out.contains("chars kept (cap 60 tokens)"));
    assert!(out.contains("history://self/since/0"));
    Ok(())
}

#[test]
fn one_oversized_message_is_excerpted_rather_than_dropped() -> TestResult {
    let messages = vec![user(&"x".repeat(12_000))];
    let budget = Tokens(600);
    let fitted = fit_window(&messages, budget, Charge::default(), &FitRules::default());
    assert_eq!(fitted.kept.len(), 1);
    assert_eq!(fitted.truncated, 1);
    assert_eq!(fitted.dropped, 0);
    assert!(Charge::default().messages(&fitted.kept) <= budget);
    Ok(())
}

#[test]
fn fit_keeps_newest_messages_and_drops_the_oldest() -> TestResult {
    let messages = vec![
        user(&"a".repeat(1200)),
        user(&"b".repeat(1200)),
        user(&"c".repeat(1200)),
        user(&"d".repeat(1200)),
    ];
    let budget = Tokens(700);
    let fitted = fit_window(&messages, budget, Charge::default(), &FitRules::default());
    assert!(fitted.dropped >= 2);
    assert!(Charge::default().messages(&fitted.kept) <= budget);
    let joined: String = fitted
        .kept
        .iter()
        .filter_map(|message| match message {
            AgentMessage::User {
                content: UserContent::Text(text),
                ..
            } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(joined.contains("c") || joined.contains("d"));
    assert!(!joined.contains(&"a".repeat(100)));
    Ok(())
}

#[test]
fn an_exact_budget_keeps_every_message_whole() -> TestResult {
    let messages = vec![user("first"), user("second")];
    let exact = Charge::default().messages(&messages);
    let fitted = fit_window(&messages, exact, Charge::default(), &FitRules::default());
    assert_eq!(fitted.kept.len(), messages.len());
    assert_eq!(fitted.dropped, 0);
    assert_eq!(fitted.truncated, 0);
    Ok(())
}

#[test]
fn kept_size_is_monotone_in_budget() -> TestResult {
    let messages = vec![
        user(&"a".repeat(900)),
        user(&"b".repeat(900)),
        user(&"c".repeat(900)),
    ];
    let mut previous = 0usize;
    for budget in [200u64, 400, 700, 1000, 1500, 2500] {
        let fitted = fit_window(
            &messages,
            Tokens(budget),
            Charge::default(),
            &FitRules::default(),
        );
        assert!(Charge::default().messages(&fitted.kept) <= Tokens(budget));
        assert!(fitted.kept.len() >= previous);
        previous = fitted.kept.len();
    }
    Ok(())
}
