use crate::scratch::Scratch;
use crate::todo_mirror::{memory_store, session, wired};

use std::error::Error;
use std::sync::Arc;

use serde_json::{Value, json};
use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_runtime::ProviderStream;
use yi_runtime::todo::coupling::{DONE_BLOCKED_TEXT, INTERCEPT_CUSTOM_TYPE, gate::LADDER_TOP};
use yi_types::message::{AgentMessage, Content, StopReason};

type TestResult = Result<(), Box<dyn Error>>;
fn stored_projections(
    store: &yi_session::SharedSession,
) -> Result<Vec<serde_json::Value>, Box<dyn Error>> {
    let stored = yi_session::lock_session(store).find_entries(&yi_session::EntryQuery::default())?;
    let mut projections: Vec<serde_json::Value> = (stored.iter())
        .filter_map(|entry| match entry {
            yi_types::entry::Entry::Message {
                message:
                    AgentMessage::Custom {
                        custom_type,
                        details,
                        ..
                    },
                ..
            } if custom_type == "answer_projection" => details.clone(),
            _ => None,
        })
        .collect();
    projections.reverse();
    Ok(projections)
}

fn call(id: &str, tool: &str, args: Value) -> Content {
    faux_tool_call(id, tool, args.as_object().cloned().unwrap_or_default())
}

fn calls(batch: Vec<Content>) -> AgentMessage {
    faux_assistant_message(batch, StopReason::ToolUse)
}

fn says(text: &str) -> AgentMessage {
    faux_assistant_message(vec![faux_text(text)], StopReason::Stop)
}

/// Runs `script` as the model's replies to one prompt in a session wired as `yi` wires one.
async fn run(
    root: &Scratch,
    script: Vec<AgentMessage>,
) -> Result<Vec<AgentMessage>, Box<dyn Error>> {
    run_capped(root, script, None, None).await
}

async fn run_capped(
    root: &Scratch,
    script: Vec<AgentMessage>,
    turns: Option<u32>,
    typed: Option<&str>,
) -> Result<Vec<AgentMessage>, Box<dyn Error>> {
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(script);
    let mut session = session(Arc::clone(&provider));
    session.attach_store(memory_store())?;
    wired(&mut session, root, provider);
    if let Some(turns) = turns {
        session.set_turn_cap(turns);
    }
    session.prompt("write the note")?;
    if let Some(typed) = typed {
        session.follow_up(typed);
    }
    session.wait_idle().await;
    Ok(session.messages())
}

/// The prose of every assistant message that is not a tool call: what the user saw as answers.
fn answers(messages: &[AgentMessage]) -> Vec<String> {
    (messages.iter())
        .filter_map(|message| match message {
            AgentMessage::Assistant { content, .. }
                if !content
                    .iter()
                    .any(|block| matches!(block, Content::ToolCall { .. })) =>
            {
                Some(yi_types::message::join_text(content, ""))
            }
            _ => None,
        })
        .collect()
}

fn notes(messages: &[AgentMessage], kind: &str) -> usize {
    (messages.iter())
        .filter(|message| {
            matches!(message, AgentMessage::Custom { custom_type, .. } if custom_type == kind)
        })
        .count()
}

/// Dies with the draft rewritten whole or shown before it passed: the refused answer must reach
/// the user once, as patched, and the model's next reply must never be asked for.
#[tokio::test]
async fn a_refused_answer_is_patched_and_shown_once() -> TestResult {
    let root = Scratch::new("yi-answer-patched")?;
    let script = vec![
        calls(vec![call(
            "c1",
            "todo",
            json!({"op": "init", "items": ["write the note"]}),
        )]),
        calls(vec![call(
            "c2",
            "answer",
            json!({"summary": "Wrote the note", "text": "Wrote the note.\nThe check is pending."}),
        )]),
        calls(vec![call(
            "c3",
            "todo",
            json!({"op": "done", "label": "write the note", "evidence": "`true` exit 0"}),
        )]),
        calls(vec![patched(
            "Wrote the note",
            "PUT 2.=2:\n+The check passed.",
        )]),
        says("A second answer nobody asked for."),
    ];
    let messages = run(&root, script).await?;
    let results: Vec<(String, bool, String)> = (messages.iter())
        .filter_map(|message| match message {
            AgentMessage::ToolResult {
                tool_name,
                is_error,
                content,
                ..
            } => Some((
                tool_name.clone(),
                *is_error,
                yi_types::message::join_text(content, ""),
            )),
            _ => None,
        })
        .collect();
    let refused = results.get(1).ok_or("no answer result")?;
    assert!(!refused.1 && refused.2.contains("held"), "{results:?}");
    assert!(
        refused.2.contains("2:The check is pending."),
        "the refusal prints the rows a patch names: {results:?}"
    );
    assert_eq!(
        answers(&messages),
        vec!["Wrote the note.\nThe check passed.".to_owned()],
        "{results:?}"
    );
    let last = messages.last().ok_or("no messages")?;
    assert!(
        matches!(last, AgentMessage::Assistant { usage, .. } if usage.unknown),
        "an appended answer reports no usage, so the next context estimate is not read as empty"
    );
    Ok(())
}

/// Dies with a plain-text refusal holding no draft: the correction is a small patch, not another
/// full answer.
#[tokio::test]
async fn a_plain_text_candidate_is_patched_where_it_is_held() -> TestResult {
    let root = Scratch::new("yi-answer-candidate-plain")?;
    let script = vec![
        calls(vec![call(
            "c1",
            "todo",
            json!({"op": "init", "items": ["write the note"]}),
        )]),
        says("The note is written."),
        calls(vec![call(
            "c2",
            "todo",
            json!({"op": "done", "label": "write the note", "evidence": "`true` exit 0"}),
        )]),
        calls(vec![patched(
            "Wrote the note",
            "PUT 1.=1:\n+The note is written with evidence.",
        )]),
        says("A second answer nobody asked for."),
    ];
    let store = memory_store();
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(script);
    let mut session = session(Arc::clone(&provider));
    session.attach_store(Arc::clone(&store))?;
    wired(&mut session, &root, provider);
    session.prompt("write the note")?;
    session.wait_idle().await;
    let messages = session.messages();
    let replies = answers(&messages);
    assert_eq!(
        replies.last().map(String::as_str),
        Some("Wrote the note\n\nThe note is written with evidence.")
    );
    let projections = stored_projections(&store)?;
    let revised = projections
        .iter()
        .find(|record| record["outcome"] == "revised")
        .ok_or("no revised projection")?;
    assert_ne!(revised["target"], revised["candidate"]);
    Ok(())
}

fn patched(summary: &str, patch: &str) -> Content {
    call("p1", "answer", json!({"summary": summary, "patch": patch}))
}

/// The shape of the reply a wake replaced on 2026-12-21: a status line over several paragraphs.
const DELIVERED: &str = "Done: the compaction did not error.\n\nThe runs. Four compactions ran in the last days.\n\n- **18 Dec 02:17:00.** The summary failed twice — then the same run trimmed old messages.\n- **21 Dec 17:35:58.** One summary, no failure text.\n\nThe log scan is still running.";
const NOTE: &str =
    "Done: the background log scan finished and found nothing beyond the runs already reported.";

fn job_wake() -> AgentMessage {
    AgentMessage::host_text(
        yi_types::message::HostSource::Job,
        "<async_result job=\"3314\">job 3314 finished (exit 0): grep -rl compaction .</async_result>",
        0,
    )
}

fn watcher_wake() -> AgentMessage {
    let text = "<watcher job=\"watch-1d5395b7\" trigger=\"timed_out\">watcher completed.</watcher>";
    AgentMessage::host_note("heartbeat_prompt", text.to_owned(), 0)
}

/// Delivers [`DELIVERED`], then wakes the idle session with `wake` and plays `script`.
async fn woken(
    root: &Scratch,
    wake: AgentMessage,
    script: Vec<AgentMessage>,
) -> Result<(Vec<AgentMessage>, Vec<Value>), Box<dyn Error>> {
    let store = memory_store();
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![calls(vec![call(
        "a1",
        "answer",
        json!({"summary": "Done: the compaction did not error.", "text": DELIVERED}),
    )])]);
    provider.queue_faux(script);
    let mut session = session(Arc::clone(&provider));
    session.attach_store(Arc::clone(&store))?;
    wired(&mut session, root, provider);
    session.prompt("did the compaction fail")?;
    session.wait_idle().await;
    session.follow_up_message(wake);
    session.wait_idle().await;
    Ok((session.messages(), stored_projections(&store)?))
}

fn outcomes(projections: &[Value]) -> Vec<&str> {
    (projections.iter())
        .filter_map(|record| record["outcome"].as_str())
        .collect()
}

/// Dies with a job or a watcher that changed nothing replacing the answer: the model says so in
/// `answer`, and the user kept a 90-character note where a 4,759-character answer had been.
#[tokio::test]
async fn a_wake_that_changes_nothing_leaves_the_answer_as_delivered() -> TestResult {
    for wake in [job_wake(), watcher_wake()] {
        let root = Scratch::new("yi-answer-wake-silent")?;
        let script = vec![
            summary_only(NOTE),
            says("A second answer nobody asked for."),
        ];
        let (messages, projections) = woken(&root, wake, script).await?;
        assert_eq!(answers(&messages), vec![DELIVERED.to_owned()]);
        assert_eq!(outcomes(&projections), vec!["candidate"]);
    }
    Ok(())
}

/// Dies with the model given nothing to edit: a wake that does change the answer patches one
/// line of it, and every other line reaches the user as first delivered.
#[tokio::test]
async fn a_wake_edits_one_line_of_the_delivered_answer() -> TestResult {
    let root = Scratch::new("yi-answer-wake-edit")?;
    let script = vec![
        calls(vec![patched(
            "Done: the scan finished.",
            "PUT 8.=8:\n+The log scan found nothing more.",
        )]),
        says("A second answer nobody asked for."),
    ];
    let (messages, projections) = woken(&root, job_wake(), script).await?;
    let edited = DELIVERED.replace(
        "The log scan is still running.",
        "The log scan found nothing more.",
    );
    assert_eq!(answers(&messages), vec![DELIVERED.to_owned(), edited]);
    assert_eq!(outcomes(&projections), vec!["candidate", "revised"]);
    assert_eq!(projections[1]["target"], projections[0]["target"]);
    assert_eq!(projections[1]["edited"], true);
    Ok(())
}

/// Dies with words that are no edit drawn over the answer: a plain reply is sent back once, a
/// `text` is refused, and whichever way the turn then ends the delivered answer stands.
#[tokio::test]
async fn a_wake_can_only_edit_the_answer_never_rewrite_it() -> TestResult {
    let rewrites = [
        vec![says(NOTE), says(NOTE)],
        vec![answered(NOTE, "The scan is finished."), summary_only(NOTE)],
    ];
    for mut script in rewrites {
        script.push(says("A reply nobody asked for."));
        for wake in [job_wake(), watcher_wake()] {
            let root = Scratch::new("yi-answer-wake-rewrite")?;
            let (messages, projections) = woken(&root, wake, script.clone()).await?;
            let told = answers(&messages);
            assert_eq!(told.first().map(String::as_str), Some(DELIVERED));
            assert!(
                !told.contains(&"A reply nobody asked for.".to_owned()),
                "{told:?}"
            );
            assert!(
                !outcomes(&projections).contains(&"revised"),
                "{projections:?}"
            );
        }
    }
    Ok(())
}

/// Dies with trouble the wake brings lost: a Problem line shows only inside the answer, so one
/// that heads nothing is sent back for the model to edit in.
#[tokio::test]
async fn a_problem_line_does_not_end_a_wake_silently() -> TestResult {
    let root = Scratch::new("yi-answer-wake-problem")?;
    let script = vec![
        summary_only("Problem: the log scan failed."),
        summary_only(NOTE),
    ];
    let (messages, _) = woken(&root, job_wake(), script).await?;
    let held = (messages.iter())
        .filter(|message| {
            matches!(message, AgentMessage::ToolResult { tool_name, details: Some(details), .. }
                if tool_name == "answer" && details["outcome"] == "held")
        })
        .count();
    assert_eq!(held, 1);
    Ok(())
}

/// Dies with a worker's message, a goal step or a finding after the answer taken for an edit of
/// it: the reply was recorded over the delivered answer, and the user lost that answer.
#[tokio::test]
async fn other_news_after_the_answer_is_answered_below_it() -> TestResult {
    for kind in ["agent_message", "goal_prompt", "discovery"] {
        let root = Scratch::new("yi-answer-other-news")?;
        let news = AgentMessage::host_note(kind, "The worker says hi.".to_owned(), 0);
        let (messages, projections) = woken(&root, news, vec![says(NOTE)]).await?;
        assert_eq!(
            answers(&messages),
            vec![DELIVERED.to_owned(), NOTE.to_owned()]
        );
        assert_eq!(
            outcomes(&projections),
            vec!["candidate", "candidate"],
            "{kind}: {projections:?}"
        );
    }
    Ok(())
}

/// Dies with a worker's message, a goal step or a finding that lands inside a job's turn, or just
/// behind the job, answered into the delivered answer: Yi was told nothing it wrote would show.
#[tokio::test]
async fn news_inside_a_wake_is_answered_below_the_answer() -> TestResult {
    for (kind, behind) in [
        ("agent_message", false),
        ("goal_prompt", false),
        ("discovery", false),
        ("agent_message", true),
    ] {
        let root = Scratch::new("yi-answer-news-in-wake")?;
        let go = root.join("go");
        let wait = format!("until [ -e '{}' ]; do sleep 0.05; done", go.display());
        let bash = call("b1", "bash", json!({"command": wait, "wait": 60}));
        let done = json!({"summary": "Done: built.", "text": "The build passed."});
        let answer = call("a1", "answer", done);
        let mut script = match behind {
            true => vec![calls(vec![bash, answer])],
            false => vec![calls(vec![answer]), calls(vec![bash])],
        };
        script.extend(["The worker is fine."; 3].map(says));
        let store = memory_store();
        let provider = Arc::new(ProviderStream::new(None));
        provider.queue_faux(script);
        let mut session = session(Arc::clone(&provider));
        session.attach_store(Arc::clone(&store))?;
        wired(&mut session, &root, provider);
        let mut events = session.subscribe();
        session.prompt("build it")?;
        if !behind {
            session.wait_idle().await;
            session.deliver(job_wake(), true);
        }
        while !matches!(events.recv().await?,
            yi_types::event::AgentEvent::ToolExecutionStart { tool_name, .. } if tool_name == "bash")
        {
        }
        if behind {
            session.deliver(job_wake(), true);
        }
        let news = AgentMessage::host_note(kind, "The worker says hi.".to_owned(), 0);
        session.deliver(news, true);
        std::fs::write(&go, "")?;
        session.wait_idle().await;
        let messages = session.messages();
        assert_eq!(
            answers(&messages),
            vec!["Done: built.\n\nThe build passed.", "The worker is fine."],
            "{kind} {behind}: {messages:#?}"
        );
        let projections = stored_projections(&store)?;
        assert_eq!(
            outcomes(&projections),
            vec!["candidate", "candidate"],
            "{kind} {behind}: {projections:?}"
        );
    }
    Ok(())
}

/// Dies with a refused edit kept: the same patch sent again cut a second row, one the user had,
/// and a summary alone then put the refused edit in the answer's place.
#[tokio::test]
async fn a_refused_edit_leaves_the_delivered_rows_as_they_were() -> TestResult {
    let cut = "CUT 6.=6";
    let row = "- **21 Dec 17:35:58.** One summary, no failure text.\n";
    for (then, shown) in [
        (
            calls(vec![patched("Done: edited.", cut)]),
            vec![DELIVERED.to_owned(), DELIVERED.replace(row, "")],
        ),
        (summary_only(NOTE), vec![DELIVERED.to_owned()]),
    ] {
        let root = Scratch::new("yi-answer-wake-refused-edit")?;
        let script = vec![
            calls(vec![patched("Problem: the scan failed.", cut)]),
            then,
            says("A second answer nobody asked for."),
        ];
        let (messages, _) = woken(&root, job_wake(), script).await?;
        let refused = (messages.iter())
            .find(|message| {
                matches!(message, AgentMessage::ToolResult { tool_name, details: Some(details), .. }
                    if tool_name == "answer" && details["outcome"] == "held")
            })
            .ok_or("the Problem line was not refused")?
            .plain_text();
        assert!(
            refused.contains(&format!("6:{}", row.trim_end())),
            "{refused}"
        );
        assert_eq!(answers(&messages), shown);
    }
    Ok(())
}

/// Dies with a corrected answer recorded as if a watcher had replaced it: one that arrives
/// between a refused reply and its correction made every client keep the refused reply.
#[tokio::test]
async fn a_correction_after_a_watcher_in_the_same_turn_is_marked_an_edit() -> TestResult {
    let root = Scratch::new("yi-answer-steered-watcher")?;
    let go = root.join("go");
    let wait = format!("until [ -e '{}' ]; do sleep 0.05; done", go.display());
    let store = memory_store();
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![
        calls(vec![call(
            "c1",
            "todo",
            json!({"op": "init", "items": ["write the note"]}),
        )]),
        says("The count is 336."),
        calls(vec![call(
            "c2",
            "bash",
            json!({"command": wait, "wait": 60}),
        )]),
        calls(vec![call(
            "c3",
            "todo",
            json!({"op": "done", "label": "write the note", "evidence": "`true` exit 0"}),
        )]),
        // The command above changed files as far as the list knows, so it asked for a look.
        calls(vec![call(
            "c4",
            "todo",
            json!({"op": "drop", "label": "t2", "reason": "nothing to draw"}),
        )]),
        answered("Done: counted.", "The count is 356."),
    ]);
    let mut session = session(Arc::clone(&provider));
    session.attach_store(Arc::clone(&store))?;
    wired(&mut session, &root, provider);
    let mut events = session.subscribe();
    session.prompt("count")?;
    while !matches!(events.recv().await?,
        yi_types::event::AgentEvent::ToolExecutionStart { tool_name, .. } if tool_name == "bash")
    {
    }
    session.deliver(watcher_wake(), true);
    std::fs::write(&go, "")?;
    session.wait_idle().await;
    let messages = session.messages();
    let steered = (messages.iter())
        .position(|message| notes(std::slice::from_ref(message), "heartbeat_prompt") == 1);
    let corrected = (messages.iter()).position(|message| message.plain_text().contains("356"));
    assert!(steered.is_some() && steered < corrected, "{messages:#?}");
    let projections = stored_projections(&store)?;
    assert_eq!(outcomes(&projections), vec!["candidate", "revised"]);
    assert_eq!(projections[1]["edited"], true, "{projections:?}");
    Ok(())
}

/// Dies with the next prompt answered into the old reply: what the user types after a wake, or
/// while one runs, opens an answer of its own.
#[tokio::test]
async fn a_prompt_after_a_wake_opens_its_own_answer() -> TestResult {
    let root = Scratch::new("yi-answer-wake-typed")?;
    let store = memory_store();
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![
        answered("Done: built.", "The build passed."),
        summary_only(NOTE),
        answered("Done: tested.", "The tests passed."),
    ]);
    let mut session = session(Arc::clone(&provider));
    session.attach_store(Arc::clone(&store))?;
    wired(&mut session, &root, provider);
    session.prompt("build it")?;
    session.wait_idle().await;
    session.follow_up_message(job_wake());
    session.follow_up_message(AgentMessage::user_input(
        yi_types::message::UserContent::Text("now test it".to_owned()),
        0,
    ));
    session.wait_idle().await;
    assert_eq!(
        answers(&session.messages()),
        vec![
            "Done: built.\n\nThe build passed.".to_owned(),
            "Done: tested.\n\nThe tests passed.".to_owned(),
        ]
    );
    let projections = stored_projections(&store)?;
    assert_eq!(outcomes(&projections), vec!["candidate", "candidate"]);
    Ok(())
}

#[tokio::test]
async fn valid_answer_calls_do_not_fail_when_the_gate_holds() -> TestResult {
    let script = vec![
        calls(vec![call(
            "c1",
            "todo",
            json!({"op": "init", "items": ["write the note"]}),
        )]),
        answered("Wrote the note", "The note is written."),
        calls(vec![call(
            "c3",
            "todo",
            json!({"op": "done", "label": "write the note", "evidence": "`true` exit 0"}),
        )]),
        answered("Wrote the note", "The note is written."),
        says("A second answer nobody asked for."),
    ];
    let messages = run(&Scratch::new("yi-answer-valid-outcomes")?, script).await?;
    let outcomes: Vec<(bool, serde_json::Value, String)> = (messages.iter())
        .filter_map(|message| match message {
            AgentMessage::ToolResult {
                tool_name,
                is_error,
                details,
                content,
                ..
            } if tool_name == "answer" => Some((
                *is_error,
                details.clone().unwrap_or_default(),
                yi_types::message::join_text(content, ""),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(outcomes.len(), 2);
    assert!(
        !outcomes[0].0,
        "a valid held answer was returned as a tool error"
    );
    assert_eq!(outcomes[0].1["outcome"], "held");
    assert!(
        !outcomes[1].0,
        "an accepted answer was returned as a tool error"
    );
    assert_eq!(outcomes[1].1["outcome"], "accepted", "{}", outcomes[1].2);
    Ok(())
}
/// Dies with a resumed session forgetting what it delivered: the job that ends after a restart
/// edits the answer the last process gave.
#[tokio::test]
async fn a_restored_answer_is_edited_after_a_job() -> TestResult {
    let root = Scratch::new("yi-answer-restored-reconcile")?;
    let store = memory_store();
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![says("The build passed.")]);
    let mut first = session(Arc::clone(&provider));
    first.attach_store(Arc::clone(&store))?;
    wired(&mut first, &root, provider);
    first.prompt("report the build")?;
    first.wait_idle().await;

    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![calls(vec![patched(
        "Done: the build ended.",
        "PUT 1.=1:\n+The build failed.",
    )])]);
    let mut second = session(Arc::clone(&provider));
    second.attach_store(Arc::clone(&store))?;
    wired(&mut second, &root, provider);
    assert!(
        !second.messages().iter().any(|message| matches!(
            message,
            AgentMessage::Custom { custom_type, .. } if custom_type == "answer_projection"
        )),
        "projection records leaked into model context"
    );
    second.follow_up_message(AgentMessage::host_text(
        yi_types::message::HostSource::Job,
        "job finished",
        0,
    ));
    second.wait_idle().await;
    assert_eq!(
        answers(&second.messages()).last().map(String::as_str),
        Some("The build failed.")
    );
    let projections = stored_projections(&store)?;
    assert_eq!(outcomes(&projections), vec!["candidate", "revised"]);
    Ok(())
}

/// Dies with the stop ladder re-driving every text stop: a reply with open work is sent back
/// once, and the reply after that ends the turn.
#[tokio::test]
async fn a_text_stop_with_open_work_is_sent_back_once() -> TestResult {
    let script = vec![
        calls(vec![call(
            "c1",
            "todo",
            json!({"op": "init", "items": ["write the note"]}),
        )]),
        says("Done."),
        says("Really done."),
        says("A third reply nobody asked for."),
    ];
    let messages = run(&Scratch::new("yi-answer-text-stop")?, script).await?;
    assert_eq!(notes(&messages, INTERCEPT_CUSTOM_TYPE), 1);
    assert_eq!(
        answers(&messages),
        vec!["Done.".to_owned(), "Really done.".to_owned()]
    );
    Ok(())
}

/// Dies with a host note queued on the answer's own turn reopening it: three writes with no
/// list earn a nudge in the batch that answers, and the answer must still be the last word.
#[tokio::test]
async fn a_host_note_queued_on_the_answer_turn_is_dropped() -> TestResult {
    let write = |id: &str, path: &str| call(id, "write", json!({"path": path, "content": "x\n"}));
    let script = vec![
        calls(vec![
            write("c1", "a.txt"),
            write("c2", "b.txt"),
            write("c3", "c.txt"),
            call(
                "c4",
                "answer",
                json!({"summary": "Wrote three files", "text": "Wrote three files."}),
            ),
        ]),
        says("A second answer nobody asked for."),
    ];
    assert!(
        yi_runtime::levers::get().todo_first_list_work <= 3,
        "three writes earn the nudge"
    );
    let messages = run(&Scratch::new("yi-answer-quiet")?, script).await?;
    assert_eq!(answers(&messages), vec!["Wrote three files.".to_owned()]);
    assert_eq!(notes(&messages, "todo_nudge"), 0);
    Ok(())
}

/// Dies with a sent-back reply printed twice, cut to a status line for its parent, or a turn
/// that runs on after it: a reply on screen that passes once the work is done stands as written.
#[tokio::test]
async fn a_sent_back_reply_that_passes_stands_without_a_second_copy() -> TestResult {
    let script = vec![
        calls(vec![call(
            "c1",
            "todo",
            json!({"op": "init", "items": ["write the note"]}),
        )]),
        says("Done."),
        calls(vec![
            call(
                "c2",
                "todo",
                json!({"op": "done", "label": "write the note", "evidence": "`true` exit 0"}),
            ),
            call("c3", "answer", json!({"summary": "Wrote the note"})),
        ]),
        says("A second answer nobody asked for."),
    ];
    let messages = run(&Scratch::new("yi-answer-stands")?, script).await?;
    assert_eq!(answers(&messages), vec!["Done.".to_owned()]);
    Ok(())
}

/// Dies with a Problem or Ready line dropped unseen: a reply on screen stands as written, so a
/// status line that would head it is refused and comes back over new text.
#[tokio::test]
async fn a_problem_or_ready_line_over_a_reply_on_screen_comes_back_as_new_text() -> TestResult {
    for line in [
        "Ready: Pick the note's title.",
        "Problem: The note has no title.",
    ] {
        let script = vec![
            calls(vec![call(
                "c1",
                "todo",
                json!({"op": "init", "items": ["write the note"]}),
            )]),
            says("Wrote the note."),
            calls(vec![
                call(
                    "c2",
                    "todo",
                    json!({"op": "done", "label": "write the note", "evidence": "`true` exit 0"}),
                ),
                call("c3", "answer", json!({"summary": line})),
            ]),
            answered(line, "The note is written and waits for its title."),
            says("A third answer nobody asked for."),
        ];
        let messages = run(&Scratch::new("yi-answer-lost-line")?, script).await?;
        let edit_failed = (messages.iter()).any(|message| matches!(message, AgentMessage::ToolResult { tool_name, is_error: true, .. } if tool_name == "edit"));
        assert!(!edit_failed, "the held draft edit failed");
        let reply = format!("{line}\n\nThe note is written and waits for its title.");
        let expected = vec!["Wrote the note.".to_owned(), reply];
        assert_eq!(answers(&messages), expected);
    }
    Ok(())
}

/// Dies with a reply on screen printed twice: a summary refused while work is open leaves the
/// reply standing, so the summary sent after the fix keeps it as written.
#[tokio::test]
async fn a_refused_stand_keeps_the_reply_on_screen_without_a_second_copy() -> TestResult {
    let script = vec![
        calls(vec![call(
            "c1",
            "todo",
            json!({"op": "init", "items": ["write the note"]}),
        )]),
        says("Done."),
        summary_only("Wrote the note"),
        calls(vec![
            call(
                "c2",
                "todo",
                json!({"op": "done", "label": "write the note", "evidence": "`true` exit 0"}),
            ),
            call("c3", "answer", json!({"summary": "Wrote the note"})),
        ]),
        says("A second answer nobody asked for."),
    ];
    let messages = run(&Scratch::new("yi-answer-refused-stand")?, script).await?;
    let refused = (messages.iter())
        .filter(|message| {
            matches!(message, AgentMessage::ToolResult { tool_name, is_error: false, details: Some(details), .. }
                if tool_name == "answer" && details["outcome"] == "held")
        })
        .count();
    assert_eq!(
        refused, 1,
        "the summary sent over open work was not refused"
    );
    assert_eq!(answers(&messages), vec!["Done.".to_owned()]);
    Ok(())
}

/// Dies with the last word refusing the answer or dropping its status line: under the turn cap
/// the `answer` call is still the answer, so the run neither ends empty nor asks again.
#[tokio::test]
async fn an_answer_on_the_last_word_is_still_the_answer() -> TestResult {
    let script = vec![
        calls(vec![call(
            "c1",
            "todo",
            json!({"op": "init", "items": ["write the note"]}),
        )]),
        answered("Problem: Out of turns.", "The note is unwritten."),
        says("A second answer nobody asked for."),
    ];
    let messages = run_capped(&Scratch::new("yi-answer-capped")?, script, Some(2), None).await?;
    let reply = "Problem: Out of turns.\n\nThe note is unwritten.".to_owned();
    assert_eq!(answers(&messages), vec![reply]);
    Ok(())
}

/// Dies with a draft held over to the last word losing its status line: the summary that
/// resubmits it under the turn cap heads the draft the earlier refusal kept.
#[tokio::test]
async fn a_draft_resubmitted_on_the_last_word_keeps_its_status_line() -> TestResult {
    let script = vec![
        calls(vec![call(
            "c1",
            "todo",
            json!({"op": "init", "items": ["write the note"]}),
        )]),
        answered("Problem: The note is open.", "The note is unwritten."),
        summary_only("Problem: Out of turns."),
        says("A second answer nobody asked for."),
    ];
    let root = Scratch::new("yi-answer-capped-held")?;
    let messages = run_capped(&root, script, Some(3), None).await?;
    let reply = "Problem: Out of turns.\n\nThe note is unwritten.".to_owned();
    assert_eq!(answers(&messages), vec![reply]);
    Ok(())
}

/// Dies with an answered turn swallowing what the user typed while it ran: input queued
/// behind the answer still opens the next turn, which answers it.
#[tokio::test]
async fn input_typed_during_the_turn_opens_the_next_one() -> TestResult {
    let answer = |id: &str, text: &str| {
        calls(vec![call(
            id,
            "answer",
            json!({"summary": text, "text": text}),
        )])
    };
    let script = vec![answer("c1", "First."), answer("c2", "Second.")];
    let root = Scratch::new("yi-answer-typed")?;
    let messages = run_capped(&root, script, None, Some("and the next")).await?;
    assert_eq!(
        answers(&messages),
        vec!["First.".to_owned(), "Second.".to_owned()]
    );
    Ok(())
}

fn answered(summary: &str, text: &str) -> AgentMessage {
    calls(vec![call(
        "c1",
        "answer",
        json!({"summary": summary, "text": text}),
    )])
}

/// Dies with the summary dropped before anyone reads it: the status line the user scans first
/// must head the reply, above the detail.
#[tokio::test]
async fn the_summary_heads_the_reply_the_user_reads() -> TestResult {
    let text = "The parser read every date as UTC.\n\n- It reads the zone from the file now.\n- The full check passes.";
    let script = vec![answered("Done: Fixed the date bug.", text)];
    let messages = run(&Scratch::new("yi-answer-headed")?, script).await?;
    assert_eq!(
        answers(&messages),
        vec![format!("Done: Fixed the date bug.\n\n{text}")]
    );
    Ok(())
}

/// Dies with a status line glued onto data: a structured child's JSON answer must reach the
/// parent bare, or the parse picks up a bracket from the summary instead of the value.
#[tokio::test]
async fn a_json_answer_reaches_its_reader_bare() -> TestResult {
    let data = r#"{"files": ["src/a.rs", "src/b.rs"]}"#;
    let script = vec![answered("Done: Read [both] files.", data)];
    let messages = run(&Scratch::new("yi-answer-json")?, script).await?;
    assert_eq!(answers(&messages), vec![data.to_owned()]);
    Ok(())
}

/// Dies with a bracket in the summary parsed as the data: prose around inline JSON is what a
/// `--schema` reader falls back to, so the line must not put a bracket ahead of the value.
#[tokio::test]
async fn a_bracket_in_the_summary_never_becomes_the_parsed_answer() -> TestResult {
    let data = r#"The review found two issues: {"issues": 2}"#;
    let script = vec![answered("Done: Found [2] issues.", data)];
    let replies = answers(&run(&Scratch::new("yi-answer-inline-json")?, script).await?);
    let parsed = yi_runtime::schema::extract(replies.first().map_or("", String::as_str))?;
    assert_eq!(parsed, json!({"issues": 2}));
    Ok(())
}

fn refused_done(message: &AgentMessage) -> bool {
    matches!(message, AgentMessage::ToolResult { tool_name, is_error: false, details: Some(details), content, .. }
        if tool_name == "answer"
            && details["outcome"] == "held"
            && yi_types::message::join_text(content, "").contains(DONE_BLOCKED_TEXT))
}

/// Dies with Done passing over an item that waits on the user: that reply is sent back, and
/// the status that names the wait heads what the user reads.
#[tokio::test]
async fn done_is_refused_while_an_item_is_blocked() -> TestResult {
    let mut script = blocked_note();
    script.extend([
        answered("Done: Wrote the note.", "The note waits for its title."),
        summary_only("Ready: Pick the note's title."),
        says("A second answer nobody asked for."),
    ]);
    let messages = run(&Scratch::new("yi-answer-done-blocked")?, script).await?;
    let refused = messages.iter().any(refused_done);
    assert!(refused, "the Done reply was not sent back");
    assert_eq!(
        answers(&messages),
        vec!["Ready: Pick the note's title.\n\nThe note waits for its title.".to_owned()]
    );
    Ok(())
}

fn blocked_note() -> Vec<AgentMessage> {
    let block =
        json!({"op": "block", "label": "write the note", "on": "user", "note": "which title?"});
    vec![
        calls(vec![call(
            "c1",
            "todo",
            json!({"op": "init", "items": ["write the note"]}),
        )]),
        calls(vec![call("c2", "todo", block)]),
    ]
}

fn summary_only(summary: &str) -> AgentMessage {
    calls(vec![call("c4", "answer", json!({"summary": summary}))])
}

/// Dies with a refused plain Done kept as the answer: a summary alone cannot keep a reply on
/// screen that claims Done over an item waiting on the user, so the fix comes as new text.
#[tokio::test]
async fn a_plain_done_over_a_blocked_item_cannot_stand_on_a_summary() -> TestResult {
    let ready = "Ready: Pick the note's title.";
    let mut script = blocked_note();
    script.extend([
        says("Done."),
        summary_only(ready),
        answered(ready, "The note waits for its title."),
        says("A second answer nobody asked for."),
    ]);
    let messages = run(&Scratch::new("yi-answer-plain-done")?, script).await?;
    let edit_failed = (messages.iter()).any(|message| matches!(message, AgentMessage::ToolResult { tool_name, is_error: true, .. } if tool_name == "edit"));
    assert!(!edit_failed, "the held draft edit failed");
    assert_eq!(notes(&messages, INTERCEPT_CUSTOM_TYPE), 1);
    let reply = format!("{ready}\n\nThe note waits for its title.");
    assert_eq!(answers(&messages), vec!["Done.".to_owned(), reply]);
    Ok(())
}

/// Dies with a repeated Done let through on its second try, or held for good: the claim is
/// sent back while the list stands still, and let go once the send-back ladder tops out.
#[tokio::test]
async fn a_repeated_done_over_a_blocked_item_is_let_go_at_the_ladder_top() -> TestResult {
    let done = || answered("Done: Wrote the note.", "The note waits for its title.");
    let mut script = blocked_note();
    script.extend((0..=LADDER_TOP).map(|_| done()));
    script.push(says("A second answer nobody asked for."));
    let messages = run(&Scratch::new("yi-answer-done-ladder")?, script).await?;
    let refusals = messages
        .iter()
        .filter(|message| refused_done(message))
        .count();
    assert_eq!(refusals, usize::from(LADDER_TOP));
    let reply = "Done: Wrote the note.\n\nThe note waits for its title.".to_owned();
    assert_eq!(answers(&messages), vec![reply]);
    Ok(())
}

/// Dies with data read as a status: a blocked child's JSON whose first key is `done` is no
/// Done line, so it passes as written.
#[tokio::test]
async fn a_json_answer_with_a_done_key_is_not_a_status_line() -> TestResult {
    let data = r#"{"done": false, "waits_on": "the note's title"}"#;
    let mut script = blocked_note();
    script.extend([
        answered("Ready: Pick the note's title.", data),
        says("A second answer."),
    ]);
    let messages = run(&Scratch::new("yi-answer-done-key")?, script).await?;
    assert_eq!(answers(&messages), vec![data.to_owned()]);
    Ok(())
}

/// Dies with a one-line reply refused for having no `text`: the summary alone is the reply.
#[tokio::test]
async fn a_summary_alone_is_the_whole_reply() -> TestResult {
    let script = vec![
        summary_only("Done: Said hello back."),
        says("A second answer."),
    ];
    let messages = run(&Scratch::new("yi-answer-summary-only")?, script).await?;
    assert_eq!(
        answers(&messages),
        vec!["Done: Said hello back.".to_owned()]
    );
    Ok(())
}

/// Dies with the status line dropped from a reply that opens on a link: only text that
/// parses whole as JSON is data, and Markdown is not.
#[tokio::test]
async fn a_reply_that_opens_on_a_link_keeps_its_status_line() -> TestResult {
    let text = "[The pull request](https://git.example.test/pulls/voice) is green.";
    let script = vec![answered("Ready: Merge the pull request.", text)];
    let messages = run(&Scratch::new("yi-answer-link")?, script).await?;
    let reply = format!("Ready: Merge the pull request.\n\n{text}");
    assert_eq!(answers(&messages), vec![reply]);
    Ok(())
}

/// Dies with a status line glued onto a scalar: `42` under a summary holds no JSON value, so
/// an integer `--schema` answer exits 3.
#[tokio::test]
async fn a_scalar_answer_reaches_its_reader_bare() -> TestResult {
    let script = vec![answered("Done: Counted the files.", "42")];
    let messages = run(&Scratch::new("yi-answer-scalar")?, script).await?;
    assert_eq!(answers(&messages), vec!["42".to_owned()]);
    Ok(())
}

/// Dies with a status line inventing data: a prose reply holds no JSON, so a reader looking
/// for some must not find the summary's `[2]`.
#[tokio::test]
async fn a_status_line_never_invents_json_in_a_prose_reply() -> TestResult {
    let script = vec![answered(
        "Problem: [2] checks fail.",
        "Two checks fail on the parser.",
    )];
    let replies = answers(&run(&Scratch::new("yi-answer-no-json")?, script).await?);
    let reply = replies.first().map_or("", String::as_str);
    assert!(yi_runtime::schema::extract(reply).is_err(), "{reply}");
    Ok(())
}
/// Dies with a persisted turn losing its terminate decision on resume: the entry the store
/// holds for a turn-ending `answer` call carries the flag, so a resumed session reads the turn as ended.
#[tokio::test]
async fn a_turn_ending_answer_persists_its_terminate_flag() -> TestResult {
    let root = Scratch::new("yi-answer-persist-terminate")?;
    let store = memory_store();
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![
        calls(vec![call(
            "c1",
            "todo",
            json!({"op": "init", "items": ["write the note"]}),
        )]),
        says("Done."),
        calls(vec![
            call(
                "c2",
                "todo",
                json!({"op": "done", "label": "write the note", "evidence": "`true` exit 0"}),
            ),
            call("c3", "answer", json!({"summary": "Wrote the note"})),
        ]),
        says("A second answer nobody asked for."),
    ]);
    let mut session = session(Arc::clone(&provider));
    session.attach_store(Arc::clone(&store))?;
    wired(&mut session, &root, provider);
    session.prompt("write the note")?;
    session.wait_idle().await;
    let stored =
        yi_session::lock_session(&store).find_entries(&yi_session::EntryQuery::default())?;
    let flag = (stored.iter()).find_map(|entry| match entry {
        yi_types::entry::Entry::Message {
            message: AgentMessage::ToolResult { tool_call_id, .. },
            terminate,
            ..
        } if tool_call_id == "c3" => Some(*terminate),
        _ => None,
    });
    assert_eq!(
        flag,
        Some(Some(true)),
        "the persisted answer entry must carry terminate: Some(true), got {flag:?} in {} entries",
        stored.len()
    );
    Ok(())
}
