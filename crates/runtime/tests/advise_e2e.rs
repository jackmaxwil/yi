//! `advise` through a real root session and its real reader child, on scripted replies.
use crate::scratch;

use std::error::Error;
use std::sync::Arc;

use crate::faux_model::faux_model;
use scratch::Scratch;
use serde_json::{Map, Value, json};
use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_runtime::advise::Advisor;
use yi_runtime::{AgentSession, ProviderStream, SessionConfig, SubagentHost};
use yi_session::{CreateOptions, JsonlRepo, SessionRepo};
use yi_types::message::{AgentMessage, StopReason, join_text};

type TestResult = Result<(), Box<dyn Error>>;

struct Asking {
    root: Scratch,
    session: AgentSession,
    host: Arc<SubagentHost>,
    provider: Arc<ProviderStream>,
}

fn asking(tag: &str, advisor: Option<Advisor>) -> Result<Asking, Box<dyn Error>> {
    let root = Scratch::new(tag)?;
    let provider = Arc::new(ProviderStream::new(None));
    let mut session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: faux_model(400_000),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        },
        Arc::clone(&provider),
    );
    let mut wiring = crate::wiring::root_wiring(Arc::clone(&provider), &root);
    wiring.advisor = advisor;
    let host = yi_runtime::attach_runtime(&mut session, wiring);
    let mut repo = JsonlRepo::new(root.join("sessions"), root.display().to_string());
    session.attach_store(repo.create(CreateOptions::default())?)?;
    Ok(Asking {
        root,
        session,
        host,
        provider,
    })
}

fn says(text: &str) -> AgentMessage {
    faux_assistant_message(vec![faux_text(text)], StopReason::Stop)
}

fn calls(name: &str, input: Value) -> AgentMessage {
    let input: Map<String, Value> = input.as_object().cloned().unwrap_or_default();
    faux_assistant_message(
        vec![faux_tool_call(&format!("call-{name}"), name, input)],
        StopReason::ToolUse,
    )
}

/// Every advice result in the session: its text and whether it failed.
fn advice(session: &AgentSession) -> Vec<(String, bool)> {
    (session.messages().iter())
        .filter_map(|message| match message {
            AgentMessage::ToolResult {
                tool_name,
                content,
                is_error,
                ..
            } if tool_name == "advise" => Some((join_text(content, "\n"), *is_error)),
            _ => None,
        })
        .collect()
}

/// What the advisor read: its whole transcript, from the record the host keeps by name.
fn shown(asking: &Asking) -> Result<String, Box<dyn Error>> {
    let (text, _) = advice(&asking.session).pop().ok_or("no advice")?;
    let (_, rest) = text.split_once("history://").ok_or("no address")?;
    let name = rest.split_whitespace().next().ok_or("no name")?;
    let store = (asking.host.kept_transcript(name)).ok_or("the transcript is gone")?;
    let entries = yi_session::lock_session(&store).find_entries_on_branch(
        "main",
        &yi_session::EntryQuery {
            order: yi_session::EntryOrder::OldestFirst,
            ..yi_session::EntryQuery::default()
        },
        &yi_session::BranchBounds::default(),
    )?;
    let texts = entries.iter().filter_map(|entry| match entry {
        yi_types::entry::Entry::Message { message, .. } => Some(message.plain_text()),
        _ => None,
    });
    Ok(texts.collect::<Vec<_>>().join("\n"))
}

/// Dies with the child announced beside its answer: without the claim the session is woken by a
/// 240-character preview of advice it already holds whole.
#[tokio::test]
async fn an_answer_arrives_whole_and_once() -> TestResult {
    let asking = asking("yi-advise-once", None)?;
    let long = format!(
        "change course. {} the very last word",
        "Reason. ".repeat(120)
    );
    asking.provider.queue_faux(vec![
        calls("advise", json!({"question": "Cache in memory or on disk?"})),
        says(&long),
        says("Taking the disk cache."),
        says("an extra turn"),
    ]);
    asking.session.prompt("Build a cache for the parser")?;
    asking.session.wait_idle().await;
    let answers = advice(&asking.session);
    let [(text, false)] = answers.as_slice() else {
        return Err(format!("one good answer: {answers:?}").into());
    };
    assert!(text.ends_with("the very last word"), "{text}");
    assert!(text.contains("the same model as this session"), "{text}");
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    asking.session.wait_idle().await;
    let all: Vec<String> = (asking.session.messages().iter())
        .map(AgentMessage::plain_text)
        .collect();
    let told: Vec<&String> = (all.iter())
        .filter(|text| text.contains("change course"))
        .collect();
    assert_eq!(told.len(), 1, "{told:#?}");
    assert!(!all.iter().any(|text| text == "an extra turn"), "{all:#?}");
    assert!(
        asking.host.children_view().is_empty(),
        "the child is let go"
    );
    Ok(())
}

/// Dies with one budget shared by the parts: a long paste then leaves the advisor no diff to judge.
#[tokio::test]
async fn a_flood_in_one_part_starves_no_other() -> TestResult {
    let asking = asking("yi-advise-packet", None)?;
    std::fs::write(asking.root.join("cache.rs"), "fn old_cache() {}\n")?;
    let paste = "pasted log line\n".repeat(4_000);
    let code = format!("fn new_cache() {{}}\n{}", "// é filler\n".repeat(3_000));
    asking.provider.queue_faux(vec![
        says("Noted."),
        calls("write", json!({"path": "cache.rs", "content": code})),
        says(&format!(
            "I chose a disk cache. {}",
            "Because. ".repeat(3_000)
        )),
        calls(
            "bash",
            json!({"command": "echo boom-from-the-check; exit 3"}),
        ),
        calls("advise", json!({"question": "Is the disk cache right?"})),
        says("go ahead."),
        says("Done."),
    ]);
    for prompt in [
        "Never add a dependency",
        &format!("Here is the log\n{paste}"),
        "Now check it",
    ] {
        asking.session.prompt(prompt)?;
        asking.session.wait_idle().await;
    }
    let shown = shown(&asking)?;
    for part in [
        "Never add a dependency",
        "Now check it",
        "Yi said: I chose a disk cache.",
        "exit 3: boom-from-the-check",
        "-fn old_cache() {}",
        "+fn new_cache() {}",
        "Is the disk cache right?",
    ] {
        assert!(shown.contains(part), "missing {part:?} in {shown}");
    }
    let cuts = [
        "the advisor's per-message cap is 4096",
        "source budget 16384",
    ];
    for cut in cuts {
        assert!(shown.contains(cut), "a cut that says nothing: {cut}");
    }
    assert!(shown.chars().count() < 90_000, "{}", shown.chars().count());
    Ok(())
}

/// Dies with a key sent to the second model from any part of what it is shown, half a key left by a
/// cut, or a file whose text is held back left out as if it had not changed.
#[tokio::test]
async fn no_key_reaches_the_advisor_and_a_held_file_is_named() -> TestResult {
    let token = |fill: &str| format!("ghp_{}", fill.repeat(36));
    let (typed, ran, coded, planned) = (token("a"), token("b"), token("c"), token("d"));
    let rows: String = (0..130).map(|n| format!("MIIEvQIBADA{n:021}\n")).collect();
    let armor = |end: &str| format!("-----{end} PRIVATE KEY-----\n");
    let pem = [armor("BEGIN"), rows, armor("END")].concat();
    let moved = |more: &str| format!("PIN=hunter2\n{}{more}", "# é a setting\n".repeat(20));
    let write = |path: &str, text: &str| calls("write", json!({"path": path, "content": text}));
    let ask = || calls("advise", json!({"question": "Right?"}));

    let asking_files = asking("yi-advise-keys", None)?;
    std::fs::write(asking_files.root.join("old.txt"), &pem)?;
    std::fs::write(asking_files.root.join("old.env"), moved(""))?;
    asking_files.provider.queue_faux(vec![
        write("config.py", &format!("port = 8080\nhub = '{coded}'\n")),
        calls("bash", json!({"command": "cat old.txt; exit 3"})),
        write("old.txt", "no key here\n"),
        write("deploy/.env", "PIN=hunter2\n"),
        calls("bash", json!({"command": "mv old.env plain.txt"})),
        write("plain.txt", &moved("more\n")),
        calls("bash", json!({"command": format!("echo {ran} >/dev/null")})),
        ask(),
        says("go ahead."),
        says("Done."),
    ]);
    (asking_files.session).prompt(&format!("Deploy with {typed}\n{pem}"))?;
    asking_files.session.wait_idle().await;
    let files = shown(&asking_files)?;

    let asking_plan = asking("yi-advise-keys-plan", None)?;
    let list = format!("- [ ] Send {planned}\n- [ ] Check it");
    asking_plan.provider.queue_faux(vec![
        calls("plan", json!({"op": "set", "goal": "Ship", "list": list})),
        ask(),
        says("go ahead."),
        says("Done."),
    ]);
    asking_plan.session.prompt("Ship it")?;
    asking_plan.session.wait_idle().await;
    let plan = shown(&asking_plan)?;

    for key in [&typed, &ran, &coded, &planned, "hunter2", "MIIEvQIBADA"] {
        assert!(!files.contains(key), "{key} is in {files}");
        assert!(!plan.contains(key), "{key} is in {plan}");
    }
    for part in [
        "+port = 8080",
        "+hub = '[redacted: github-token, 40 chars]'",
        "since that work began",
        "[… deploy/.env changed; its text is not shown, since keys are kept in it]",
        "[… plain.txt changed; its text is not shown, since keys are kept in it]",
    ] {
        assert!(files.contains(part), "missing {part:?} in {files}");
    }
    assert!(plan.contains("Send [redacted: github-token"), "{plan}");
    Ok(())
}

/// Dies with a key in the question sent as it was typed.
#[tokio::test]
async fn a_key_in_the_question_is_marked_out() -> TestResult {
    let asking = asking("yi-advise-asked-key", None)?;
    let token = format!("ghp_{}", "a1B2".repeat(9));
    let question = format!("Why does {token} get a 401?");
    asking.provider.queue_faux(vec![
        calls("advise", json!({"question": question})),
        says("go ahead."),
        says("Done."),
    ]);
    asking.session.prompt("Fix the login")?;
    asking.session.wait_idle().await;
    let shown = shown(&asking)?;
    assert!(!shown.contains(&token), "{shown}");
    let marked = "Why does [redacted: github-token, 40 chars] get a 401?";
    assert!(shown.contains(marked), "{shown}");
    Ok(())
}

/// Dies with half a key sent: a plan cut at its cap, or a line that git itself cuts to put it in a
/// hunk's header.
#[tokio::test]
async fn no_cut_leaves_half_a_key() -> TestResult {
    let token = format!("ghp_{}", "a1B2".repeat(9));
    // The goal's length puts the plan's cap 20 characters into a key.
    let long = |n| format!("- [ ] {n} ghp_{}", "a1B2".repeat(18));
    let list: Vec<String> = (0..180).map(long).collect();
    let named = "deployment_client_for_continuous_integration";
    let code = |last: &str| {
        let body = "    step()\n".repeat(8);
        format!("{named} = Client(\"{token}\")\n{body}    {last}()\n")
    };
    let plan = json!({"op": "set", "goal": "Ship".repeat(12), "list": list.join("\n")});
    let edit = json!({"path": "deploy.py", "content": code("after")});
    for (tool, input, part) in [
        ("plan", plan, "source budget 16384"),
        ("write", edit, "+    after()"),
    ] {
        let asking = asking("yi-advise-half", None)?;
        std::fs::write(asking.root.join("deploy.py"), code("before"))?;
        asking.provider.queue_faux(vec![
            calls(tool, input),
            calls("advise", json!({"question": "Right?"})),
            says("go ahead."),
            says("Done."),
        ]);
        asking.session.prompt("Ship it")?;
        asking.session.wait_idle().await;
        let shown = shown(&asking)?;
        assert!(shown.contains(part), "missing {part:?} in {shown}");
        let half = shown.split_once("ghp_").map(|(_, rest)| rest.get(..40));
        assert!(half.is_none(), "{tool}: {half:?}");
        if tool == "plan" {
            let url = format!("plan://{}", "ship".repeat(10)).parse()?;
            let drawn = asking.host.resolver().ok_or("no resolver")?.fetch(&url)?;
            let kept = drawn.text.get(..16_384).ok_or("a plan under its cap")?;
            let (_, half) = kept.rsplit_once("ghp_").ok_or("no key before the cap")?;
            let inside = (1..36).contains(&half.len()) && !half.contains('"');
            assert!(inside, "move the cap back into a key: {half:?}");
        }
    }
    Ok(())
}

/// Dies with the plan left out because opening it wrote its own file, or older edits passed off as
/// the latest work.
#[tokio::test]
async fn an_open_plan_is_shown_and_the_diff_says_how_old_it_is() -> TestResult {
    let list = "- [ ] Keep one table\n- [ ] Add the column\n- [ ] Backfill\n- [ ] Drop the old";
    let asking = asking("yi-advise-planned", None)?;
    let write = |path: &str, text: &str| calls("write", json!({"path": path, "content": text}));
    let ask = || calls("advise", json!({"question": "Right?", "turns": 1}));
    let turns = [
        vec![write("old.rs", "fn older() {}\n"), says("Wrote it.")],
        vec![
            calls(
                "plan",
                json!({"op": "set", "goal": "Tenants", "list": list}),
            ),
            calls("bash", json!({"command": "echo by-hand > stray.txt"})),
            ask(),
            says("go ahead."),
            says("Done."),
        ],
        vec![
            write("new.rs", "fn newer() {}\n"),
            ask(),
            says("go ahead."),
            says("Done."),
        ],
    ];
    let mut seen = Vec::new();
    for turn in turns {
        let asks = turn.len() > 2;
        asking.provider.queue_faux(turn);
        asking.session.prompt("Go on")?;
        asking.session.wait_idle().await;
        if asks {
            seen.push(shown(&asking)?);
        }
    }
    let [planned, edited] = seen.as_slice() else {
        return Err(format!("two asks: {seen:#?}").into());
    };
    for part in [
        "Yi edited no file in that work.",
        "+fn older() {}",
        "stray.txt",
        "The plan Yi has open.",
        "Backfill",
    ] {
        assert!(planned.contains(part), "missing {part:?} in {planned}");
    }
    assert!(!planned.contains("journal.jsonl"), "{planned}");
    assert!(edited.contains("since that work began"), "{edited}");
    assert!(edited.contains("+fn newer() {}"), "{edited}");
    assert!(!edited.contains("+fn older() {}"), "{edited}");
    assert!(!edited.contains("The plan Yi has open."), "{edited}");
    Ok(())
}

/// Dies with the configured model ignored, or one that does not resolve passed over in silence.
#[tokio::test]
async fn the_answer_names_who_gave_it() -> TestResult {
    let mut other = faux_model(128_000);
    other.id = "faux-2".to_owned();
    let named = Advisor {
        model: Some(other),
        ..Advisor::default()
    };
    let lost = Advisor {
        missing: Some("openrouter/gone".to_owned()),
        ..Advisor::default()
    };
    for (advisor, wanted) in [
        (named, "faux/faux-2 · "),
        (
            lost,
            "models.advisor names openrouter/gone, which did not resolve",
        ),
    ] {
        let asking = asking("yi-advise-who", Some(advisor))?;
        asking.provider.queue_faux(vec![
            calls("advise", json!({})),
            says("go ahead."),
            says("Done."),
        ]);
        asking.session.prompt("Build a cache")?;
        asking.session.wait_idle().await;
        let answers = advice(&asking.session);
        assert!(answers[0].0.contains(wanted), "{answers:?}");
        let shown = shown(&asking)?;
        assert!(shown.contains("What is wrong or missing in it"), "{shown}");
    }
    Ok(())
}

/// What the session's own model was told by each call of one tool, in order.
fn told(session: &AgentSession, tool: &str) -> Vec<String> {
    (session.messages().iter())
        .filter_map(|message| match message {
            AgentMessage::ToolResult {
                tool_name, content, ..
            } if tool_name == tool => Some(join_text(content, "\n")),
            _ => None,
        })
        .collect()
}

/// Dies with the reminders wired to nothing: a real plan, a real list and a real red command
/// each reach the model with the call to make, and a small list says nothing.
#[tokio::test]
async fn a_plan_a_list_and_a_stubborn_check_name_the_call_to_make() -> TestResult {
    let list = |rows: usize| -> String {
        let rows = (0..rows).map(|n| format!("- [ ] step {n}"));
        rows.collect::<Vec<_>>().join("\n")
    };
    let small = asking("yi-advise-small", None)?;
    small.provider.queue_faux(vec![
        calls("todo", json!({"op": "set", "list": list(5)})),
        says("Listed."),
    ]);
    small.session.prompt("Build a cache")?;
    small.session.wait_idle().await;
    assert!(!told(&small.session, "todo")[0].contains("[advise:"));

    let asking = asking("yi-advise-remind", None)?;
    let check = || calls("bash", json!({"command": "make -f gone.mk"}));
    let write = |text: &str| calls("write", json!({"path": "notes.txt", "content": text}));
    asking.provider.queue_faux(vec![
        calls("todo", json!({"op": "set", "list": list(6)})),
        calls(
            "plan",
            json!({"op": "set", "goal": "A cache", "list": list(4)}),
        ),
        check(),
        write("one"),
        check(),
        write("two"),
        check(),
        says("Stuck."),
    ]);
    asking.session.prompt("Build a cache")?;
    asking.session.wait_idle().await;
    let todo = told(&asking.session, "todo");
    assert!(
        todo[0].contains("[advise: this list opens with 6 items"),
        "{todo:?}"
    );
    let plan = told(&asking.session, "plan");
    assert!(
        plan[0].contains("[advise: this plan opens with 4 steps"),
        "{plan:?}"
    );
    let checks = told(&asking.session, "bash");
    let said: Vec<bool> = checks
        .iter()
        .map(|text| text.contains("[advise:"))
        .collect();
    assert_eq!(said, [false, false, true], "{checks:?}");
    Ok(())
}
