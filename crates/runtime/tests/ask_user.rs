use crate::scratch;
use scratch::Scratch;

use std::error::Error;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use yi_runtime::permission::{CallOutcome, PermissionBroker};
use yi_runtime::{AskOutcome, Asker, PermissionMode};
use yi_tools::{Tool, ToolKind};

type TestResult = Result<(), Box<dyn Error>>;

fn broker(reply: AskOutcome) -> std::io::Result<(Arc<PermissionBroker>, Arc<Mutex<u32>>, Scratch)> {
    let cwd = Scratch::new("yi-ask-user")?;
    let asked = Arc::new(Mutex::new(0));
    let counter = Arc::clone(&asked);
    let asker: Asker = Arc::new(move |_: &yi_runtime::PermissionAsk<'_>| {
        if let Ok(mut asked) = counter.lock() {
            *asked += 1;
        }
        reply
    });
    let (events, _receiver) = tokio::sync::broadcast::channel(64);
    let broker = PermissionBroker::new(
        PermissionMode::Ask,
        cwd.to_path_buf(),
        Vec::new(),
        Some(asker),
        events,
    );
    Ok((Arc::new(broker), asked, cwd))
}

fn args(command: &str) -> serde_json::Map<String, serde_json::Value> {
    let mut args = serde_json::Map::new();
    args.insert("command".to_owned(), command.into());
    args
}

/// The production call site runs the gate on a blocking thread, so the test stands there too.
async fn decide(
    broker: &Arc<PermissionBroker>,
    command: &str,
) -> Result<CallOutcome, Box<dyn Error>> {
    let (broker, args) = (Arc::clone(broker), args(command));
    Ok(tokio::task::spawn_blocking(move || {
        broker.decide_call("bash", ToolKind::Exec, true, "call-1", &args, None)
    })
    .await?)
}

/// Dies with a removed reviewer still standing between the user and an interactive ask: the
/// deterministic ladder cannot prove `rm -rf`, so with no classifier the user is asked, once.
#[tokio::test]
async fn an_auto_mode_ask_nothing_settled_goes_straight_to_the_user() -> TestResult {
    let (denying, asked, _cwd) = broker(AskOutcome::Reject)?;
    let outcome = decide(&denying, "rm -rf build").await?;
    assert!(!outcome.allowed);
    assert_eq!(
        outcome.reason,
        "The user denied this call. tool invocation is not read-only: rm -rf build"
    );
    assert_eq!(asked.lock().map(|asked| *asked).unwrap_or(0), 1);

    let (allowing, asked, _cwd) = broker(AskOutcome::AllowOnce)?;
    let outcome = decide(&allowing, "rm -rf build").await?;
    assert!(outcome.allowed);
    assert_eq!(outcome.reason, "allowed by user");
    assert_eq!(asked.lock().map(|asked| *asked).unwrap_or(0), 1);
    Ok(())
}

/// Dies with an unattended run ended by its own question, or sent on with a choice nobody gave a
/// reason for: only a recommendation is acted on, and being first is not one.
#[test]
fn a_root_nobody_attends_goes_on_with_a_recommendation_alone() -> TestResult {
    let two = |why: Value| json!([{"label": "main", "recommended": why}, {"label": "dev", "recommended": "newer"}]);
    let one =
        json!([{"label": "dev"}, {"label": "main", "recommended": "the lane forked from it"}]);
    for (unattended, options, said) in [
        (false, one.clone(), "The turn ends here"),
        (true, one, "Go on with main (the lane forked from it)"),
        (true, two(Value::Null), "Go on with dev (newer)"),
        (true, two(json!("older")), "leave it undecided"),
        (true, json!(["main", "dev"]), "leave it undecided"),
    ] {
        let dir = Scratch::new(&format!("yi-alone-{unattended}"))?;
        let ask = yi_runtime::ask_user::AskUserTool::default().unattended(unattended);
        let mut input = serde_json::Map::new();
        input.insert("question".to_owned(), json!("Which base?"));
        input.insert("options".to_owned(), options);
        let output = ask.execute(input, &yi_tools::ToolContext::new(dir.to_path_buf()));
        let text = match output.result.content.first() {
            Some(yi_types::message::Content::Text { text, .. }) => text.clone(),
            _ => String::new(),
        };
        assert_eq!(output.result.terminate == Some(true), !unattended, "{text}");
        assert!(text.contains(said), "{text}");
    }
    Ok(())
}

/// A question to the user ends the turn on its own: the model does not have to
/// guess at a stopping sentence, and the todo interception reads the call, not the prose.
#[test]
fn a_question_ends_the_turn_and_lists_its_options() -> TestResult {
    let tool = yi_runtime::ask_user::AskUserTool::default();
    let mut input = serde_json::Map::new();
    input.insert(
        "question".to_owned(),
        serde_json::json!("Which base branch should the lane land on?"),
    );
    input.insert(
        "options".to_owned(),
        json!([{"label": "main", "recommended": "every lane lands there"}, "release/1.2"]),
    );
    tool.validate(&input)?;
    let output = tool.execute(input, &yi_tools::ToolContext::new(std::env::temp_dir()));
    assert!(!output.is_error);
    assert_eq!(output.result.terminate, Some(true));
    let text = match output.result.content.first() {
        Some(yi_types::message::Content::Text { text, .. }) => text.clone(),
        _ => String::new(),
    };
    assert!(
        text.starts_with("Question for the user: Which base branch"),
        "{text}"
    );
    assert!(text.contains("  1. main\n  2. release/1.2"), "{text}");
    assert!(
        text.contains("Recommended: main, because every lane lands there"),
        "{text}"
    );
    let mut request = serde_json::Map::new();
    request.insert("request".to_owned(), serde_json::json!(1));
    assert!(
        tool.validate(&request).is_err(),
        "an old denial's request number is no question"
    );
    Ok(())
}

/// Dies with an object option read as nothing: a child's parent saw no choices when options
/// carried `label` and `description`, and the user a card with no trade-off.
#[test]
fn an_option_with_a_description_lists_both_and_one_without_a_label_is_skipped() -> TestResult {
    let tool = yi_runtime::ask_user::AskUserTool::default();
    let mut input = serde_json::Map::new();
    input.insert("question".to_owned(), serde_json::json!("Which look?"));
    input.insert(
        "options".to_owned(),
        serde_json::json!([
            {"label": "Quiet", "description": "One dim line."},
            {"description": "no label"},
            "Loud"
        ]),
    );
    tool.validate(&input)?;
    let output = tool.execute(input, &yi_tools::ToolContext::new(std::env::temp_dir()));
    let text = match output.result.content.first() {
        Some(yi_types::message::Content::Text { text, .. }) => text.clone(),
        _ => String::new(),
    };
    assert!(text.contains("  1. Quiet: One dim line."), "{text}");
    assert!(
        text.contains("  2. Loud"),
        "the card's key 2 is Loud: {text}"
    );
    Ok(())
}

/// Dies with a session going on with a choice nobody made a case for, going on over an answer that
/// came, or waiting forever on one that never does.
#[tokio::test(start_paused = true)]
async fn an_unanswered_question_goes_on_with_its_recommendation() -> TestResult {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let why = json!([{"label": "main", "recommended": "every lane lands there"}, "dev"]);
    for (options, answered, woken) in [
        (why.clone(), false, 1),
        (why, true, 0),
        (json!(["main", "dev"]), false, 0),
    ] {
        let (typed, notes) = (
            Arc::new(AtomicUsize::new(3)),
            Arc::new(Mutex::new(Vec::new())),
        );
        let (count, into) = (Arc::clone(&typed), Arc::clone(&notes));
        let timer = yi_runtime::ask_user::Timer {
            wait: std::time::Duration::from_secs(300),
            typed: Arc::new(move || count.load(Ordering::Relaxed)),
            wake: Arc::new(move |note| {
                if let Ok(mut notes) = into.lock() {
                    notes.push(note);
                }
            }),
        };
        let ask = yi_runtime::ask_user::AskUserTool::default().with_timer(Some(timer));
        let input = json!({"question": "Which base?", "options": options});
        let input = input.as_object().cloned().unwrap_or_default();
        ask.execute(input, &yi_tools::ToolContext::new(std::env::temp_dir()));
        let heard = || notes.lock().map(|notes| notes.clone()).unwrap_or_default();
        tokio::time::sleep(std::time::Duration::from_secs(299)).await;
        assert!(heard().is_empty(), "not before its time");
        if answered {
            typed.fetch_add(1, Ordering::Relaxed);
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let heard = heard();
        assert_eq!(heard.len(), woken, "{heard:?}");
        assert!(
            heard
                .iter()
                .all(|note| note.contains("main (every lane lands there)")),
            "{heard:?}"
        );
    }
    Ok(())
}
