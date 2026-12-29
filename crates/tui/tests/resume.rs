//! A session resumed into a pane reads as it did live: the same cards, the same context figure.
use crate::common;
use crate::common::flat;

use std::error::Error;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::{Value, json};
use yi_tui::app::{App, TuiOptions};
use yi_tui::colors::{ColorTier, Theme};
use yi_tui::port::Reply;
use yi_types::entry::Entry;
use yi_types::event::AgentEvent;
use yi_types::message::{ATTRIBUTED_SINCE_MS, AgentMessage, UserContent};

type TestResult = Result<(), Box<dyn Error>>;

fn app() -> App {
    App::new(
        TuiOptions {
            session_name: "resume".to_owned(),
            ..common::options()
        },
        Theme::new(ColorTier::TrueColor, true),
        yi_tui::keymap::default_keymap(),
        80,
    )
}

fn entry(seq: u64, message: AgentMessage) -> Entry {
    Entry::Message {
        id: format!("e{seq}"),
        message,
        terminate: None,
        parent_id: None,
        seq,
        timestamp: ATTRIBUTED_SINCE_MS + seq,
    }
}

fn typed(text: &str) -> AgentMessage {
    AgentMessage::user_input(UserContent::Text(text.to_owned()), 0)
}

fn reply(content: Value, total: i64, unknown: bool) -> Result<AgentMessage, Box<dyn Error>> {
    Ok(serde_json::from_value(json!({
        "role": "assistant", "content": content, "api": "faux", "provider": "faux",
        "model": "faux-1", "stopReason": "stop", "timestamp": 0,
        "usage": {"input": total, "output": 0, "cacheRead": 0, "cacheWrite": 0,
            "totalTokens": total, "unknown": unknown,
            "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}},
    }))?)
}

fn result(id: &str, tool: &str, text: &str) -> Result<AgentMessage, Box<dyn Error>> {
    Ok(serde_json::from_value(json!({
        "role": "toolResult", "toolCallId": id, "toolName": tool, "isError": false,
        "content": [{"type": "text", "text": text}], "timestamp": 0,
    }))?)
}
fn projection(seq: u64, target: u64, base: u64, candidate: u64, outcome: &str) -> Entry {
    entry(
        seq,
        AgentMessage::Custom {
            custom_type: "answer_projection".to_owned(),
            display: false,
            content: UserContent::Text(String::new()),
            details: Some(json!({
                "target": format!("e{target}"),
                "base": format!("e{base}"),
                "candidate": format!("e{candidate}"),
                "outcome": outcome,
            })),
            timestamp: ATTRIBUTED_SINCE_MS + seq,
        },
    )
}

#[test]
fn a_reconciled_answer_replaces_the_refused_draft_in_replay() -> TestResult {
    let mut app = app();
    app.replay_entries(&[
        entry(1, typed("check the count")),
        entry(
            2,
            reply(
                json!([{"type": "text", "text": "The count is 336."}]),
                900,
                false,
            )?,
        ),
        projection(3, 2, 2, 2, "candidate"),
        entry(
            4,
            reply(
                json!([{"type": "text", "text": "The count is 356."}]),
                430,
                false,
            )?,
        ),
        projection(5, 2, 2, 4, "revised"),
        entry(6, typed("seal the turn")),
    ]);
    let lines = flat(&app.take_commits());
    assert!(
        !lines.iter().any(|line| line.contains("336")),
        "refused draft reached scrollback: {lines:#?}"
    );
    assert_eq!(
        lines.iter().filter(|line| line.contains("356")).count(),
        1,
        "{lines:#?}"
    );
    Ok(())
}

#[test]
fn a_live_reconciliation_replaces_the_answer_once() -> TestResult {
    let first = reply(
        json!([{"type": "text", "text": "The count is 336."}]),
        900,
        false,
    )?;
    let second = reply(
        json!([{"type": "text", "text": "The count is 356."}]),
        430,
        false,
    )?;
    let candidate = match projection(3, 2, 2, 2, "candidate") {
        Entry::Message { message, .. } => message,
        _ => return Err("projection fixture is not a message".into()),
    };
    let revised = match projection(5, 2, 2, 4, "revised") {
        Entry::Message { message, .. } => message,
        _ => return Err("projection fixture is not a message".into()),
    };
    let mut app = app();
    app.reduce_agent(AgentEvent::AgentStart);
    for message in [
        typed("check the count"),
        first,
        candidate,
        second,
        revised,
        typed("seal the turn"),
    ] {
        app.reduce_agent(AgentEvent::MessageStart {
            message: message.clone(),
        });
        for event in yi_runtime::faux::stream_with_deltas(&message) {
            app.reduce_agent(AgentEvent::MessageUpdate {
                assistant_message_event: event,
            });
        }
        app.reduce_agent(AgentEvent::MessageEnd { message });
    }
    let lines = flat(&app.take_commits());
    assert!(
        !lines.iter().any(|line| line.contains("336")),
        "live refused draft reached scrollback: {lines:#?}"
    );
    assert_eq!(
        lines.iter().filter(|line| line.contains("356")).count(),
        1,
        "{lines:#?}"
    );
    Ok(())
}

fn edited(mut entry: Entry) -> Entry {
    if let Entry::Message {
        message: AgentMessage::Custom {
            details: Some(details),
            ..
        },
        ..
    } = &mut entry
    {
        details["edited"] = json!(true);
    }
    entry
}

const DELIVERED: &str = "Done: the compaction did not error.\n\nThe summary failed twice — then the run trimmed old messages.\n\nThe log scan is still running.";
const NOTE: &str = "Done: the log scan found nothing beyond the runs already reported.";

fn says(text: &str) -> Result<AgentMessage, Box<dyn Error>> {
    reply(json!([{"type": "text", "text": text}]), 900, false)
}

/// An answer, the job that woke the session after it, a read, `words`, and the record of them.
fn wake_turn(words: &str, record: Entry) -> Result<Vec<Entry>, Box<dyn Error>> {
    let read = json!([
        {"type": "toolCall", "id": "c9", "name": "read", "arguments": {"path": "late.log"}},
    ]);
    Ok(vec![
        entry(1, typed("did the compaction fail")),
        entry(2, says(DELIVERED)?),
        projection(3, 2, 2, 2, "candidate"),
        entry(4, job_wake()),
        entry(5, says(words)?),
        record,
        entry(7, reply(read, 900, false)?),
        entry(8, result("c9", "read", "1:late")?),
    ])
}

fn drawn(entries: &[Entry], live: bool) -> Vec<String> {
    let mut app = app();
    if live {
        app.reduce_agent(AgentEvent::AgentStart);
        for entry in entries {
            let Entry::Message { message, .. } = entry else {
                continue;
            };
            // The loop appends an answer inside the turn whose reply called for it.
            if matches!(message, AgentMessage::Assistant { usage, .. } if !usage.unknown) {
                app.reduce_agent(AgentEvent::TurnStart);
            }
            app.reduce_agent(AgentEvent::MessageStart {
                message: message.clone(),
            });
            if matches!(message, AgentMessage::Assistant { .. }) {
                for event in yi_runtime::faux::stream_with_deltas(message) {
                    app.reduce_agent(AgentEvent::MessageUpdate {
                        assistant_message_event: event,
                    });
                }
            }
            app.reduce_agent(AgentEvent::MessageEnd {
                message: message.clone(),
            });
        }
    } else {
        app.replay_entries(entries);
    }
    app.reduce_agent(AgentEvent::MessageStart {
        message: typed("next"),
    });
    flat(&app.take_commits())
}

/// Dies with the note a wake left drawn over the answer, live or on resume: sessions recorded
/// before the runtime took edits alone hold such notes, and the answer is what they must show.
#[test]
fn a_note_after_a_wake_never_covers_the_answer() -> TestResult {
    for live in [false, true] {
        for outcome in ["revised", "unchanged"] {
            let entries = wake_turn(NOTE, projection(6, 2, 2, 5, outcome))?;
            let lines = drawn(&entries, live);
            let has = |needle: &str| lines.iter().filter(|line| line.contains(needle)).count();
            assert_eq!(
                has("trimmed old messages"),
                1,
                "{live} {outcome}: {lines:#?}"
            );
            assert_eq!(has("still running"), 1, "{live} {outcome}: {lines:#?}");
            assert_eq!(has("nothing beyond"), 0, "{live} {outcome}: {lines:#?}");
            assert_eq!(has("late.log"), 0, "{live} {outcome}: {lines:#?}");
        }
    }
    Ok(())
}

/// Dies with an edit drawn as a second answer, or not at all: the edited answer takes the place
/// of the one it edits, with the lines the edit kept.
#[test]
fn an_edit_after_a_wake_takes_the_answers_place() -> TestResult {
    let after = DELIVERED.replace("is still running", "found nothing more");
    for live in [false, true] {
        let entries = wake_turn(&after, edited(projection(6, 2, 2, 5, "revised")))?;
        let lines = drawn(&entries, live);
        let has = |needle: &str| lines.iter().filter(|line| line.contains(needle)).count();
        assert_eq!(has("trimmed old messages"), 1, "{live}: {lines:#?}");
        assert_eq!(has("found nothing more"), 1, "{live}: {lines:#?}");
        assert_eq!(has("still running"), 0, "{live}: {lines:#?}");
    }
    Ok(())
}

fn job_wake() -> AgentMessage {
    AgentMessage::host_text(
        yi_types::message::HostSource::Job,
        "<async_result job=\"7\">job 7 finished (exit 0): grep</async_result>",
        0,
    )
}

/// Dies with a reopened chat showing the line a wake corrected: a notice or a deadline word
/// between the job and the edit ended the wake on resume, and live it did not.
#[test]
fn a_host_word_inside_a_wake_keeps_the_edit() -> TestResult {
    use yi_types::message::HostSource::{Deadline, Notice};
    let after = DELIVERED.replace("is still running", "found nothing more");
    for source in [Notice, Deadline] {
        for live in [false, true] {
            let word = AgentMessage::host_text(source, "[host] a word", 0);
            let mut entries = wake_turn(&after, edited(projection(6, 2, 2, 5, "revised")))?;
            entries.insert(4, entry(4, word));
            let lines = drawn(&entries, live);
            let has = |needle: &str| lines.iter().filter(|line| line.contains(needle)).count();
            assert_eq!(
                has("found nothing more"),
                1,
                "{source:?} {live}: {lines:#?}"
            );
            assert_eq!(has("still running"), 0, "{source:?} {live}: {lines:#?}");
            assert_eq!(has("a word"), 1, "{source:?} {live}: {lines:#?}");
        }
    }
    Ok(())
}

/// Dies with the answer covered by the reply to a worker's message, or with that message and the
/// work it started hidden on resume because a job woke the session before it; and with a message
/// that lands inside the wake opening the wake's own work to view.
#[test]
fn mail_after_a_wake_opens_a_turn_of_its_own() -> TestResult {
    let read = |id: &str, path: &str| -> Result<[Entry; 2], Box<dyn Error>> {
        let call =
            json!([{"type": "toolCall", "id": id, "name": "read", "arguments": {"path": path}}]);
        Ok([
            entry(20, reply(call, 900, false)?),
            entry(21, result(id, "read", "1:hi")?),
        ])
    };
    let mail = |text: &str| {
        entry(
            22,
            AgentMessage::host_note("agent_message", text.to_owned(), 0),
        )
    };
    let silent =
        json!([{"type": "toolCall", "id": "a2", "name": "answer", "arguments": {"summary": NOTE}}]);
    let mut accepted = entry(24, result("a2", "answer", "The delivered answer stands.")?);
    if let Entry::Message { terminate, .. } = &mut accepted {
        *terminate = Some(true);
    }
    for ending in [
        vec![entry(23, reply(silent, 900, false)?), accepted],
        vec![
            entry(23, says(NOTE)?),
            projection(24, 2, 2, 23, "unchanged"),
        ],
    ] {
        let mut entries = vec![
            entry(1, typed("did the compaction fail")),
            entry(2, says(DELIVERED)?),
            projection(3, 2, 2, 2, "candidate"),
            entry(4, job_wake()),
            mail("half way"),
        ];
        entries.extend(read("c9", "late.log")?);
        entries.extend(ending);
        entries.push(mail("The worker says hi."));
        entries.extend(read("c10", "mail.log")?);
        entries.push(entry(30, says("The worker is fine.")?));
        entries.push(projection(31, 30, 30, 30, "candidate"));
        let lines = drawn(&entries, false);
        let has = |needle: &str| lines.iter().filter(|line| line.contains(needle)).count();
        for (needle, count) in [
            ("trimmed old messages", 1),
            ("still running", 1),
            ("half way", 1),
            ("late.log", 0),
            ("nothing beyond", 0),
            ("The worker says hi.", 1),
            ("mail.log", 1),
            ("The worker is fine.", 1),
        ] {
            assert_eq!(has(needle), count, "{needle}: {lines:#?}");
        }
    }
    Ok(())
}

fn both_answers_and_the_news(kind: &str, entries: &[Entry]) {
    for live in [false, true] {
        let lines = drawn(entries, live);
        for needle in [
            "trimmed old messages",
            "still running",
            "says hi.",
            "is fine.",
        ] {
            let count = lines.iter().filter(|line| line.contains(needle)).count();
            assert_eq!(count, 1, "{kind} {live} {needle}: {lines:#?}");
        }
    }
}

/// Dies with a plain-text answer taken back as a draft: the reply to a worker's message or a goal
/// step came through `answer`, and the answer before it left the screen.
#[test]
fn a_reply_through_answer_to_other_news_keeps_the_plain_answer() -> TestResult {
    let call = json!([{"type": "toolCall", "id": "a1", "name": "answer",
        "arguments": {"summary": "Done: asked.", "text": "The worker is fine."}}]);
    let mut accepted = entry(
        6,
        result("a1", "answer", "Answer delivered; the turn ends.")?,
    );
    if let Entry::Message { terminate, .. } = &mut accepted {
        *terminate = Some(true);
    }
    for kind in ["agent_message", "goal_prompt", "discovery"] {
        let news = AgentMessage::host_note(kind, "The worker says hi.".to_owned(), 0);
        let appended = json!([{"type": "text", "text": "The worker is fine."}]);
        let entries = [
            entry(1, typed("did the compaction fail")),
            entry(2, says(DELIVERED)?),
            projection(3, 2, 2, 2, "candidate"),
            entry(4, news),
            entry(5, reply(call.clone(), 900, false)?),
            accepted.clone(),
            entry(7, reply(appended, 0, true)?),
            projection(8, 7, 7, 7, "candidate"),
        ];
        both_answers_and_the_news(kind, &entries);
    }
    Ok(())
}

/// Dies with a worker's message, a finding or a goal step hidden because a job's turn was running
/// when it landed: the user saw neither it nor what it asked.
#[test]
fn news_inside_a_wake_is_drawn_with_its_reply() -> TestResult {
    for kind in ["agent_message", "goal_prompt", "discovery", "advice"] {
        let news = AgentMessage::host_note(kind, "The worker says hi.".to_owned(), 0);
        let mut entries = wake_turn("The worker is fine.", projection(6, 5, 5, 5, "candidate"))?;
        entries.insert(4, entry(4, news));
        both_answers_and_the_news(kind, &entries);
    }
    Ok(())
}

/// Dies with what the app tells the user hidden for as long as a wake runs: a slash command's
/// output and a provider's failure drew nothing.
#[test]
fn a_wake_hides_neither_a_notice_nor_a_provider_error() -> TestResult {
    let mut app = app();
    let send = |app: &mut App, message: AgentMessage| {
        app.reduce_agent(AgentEvent::MessageStart {
            message: message.clone(),
        });
        app.reduce_agent(AgentEvent::MessageEnd { message });
    };
    let Entry::Message {
        message: record, ..
    } = projection(3, 2, 2, 2, "candidate")
    else {
        return Err("projection fixture is not a message".into());
    };
    app.reduce_agent(AgentEvent::AgentStart);
    for message in [typed("did it fail"), says(DELIVERED)?, record] {
        send(&mut app, message);
    }
    app.reduce_agent(AgentEvent::AgentStart);
    send(&mut app, job_wake());
    app.notice("3 sessions listed");
    let mut failed = serde_json::to_value(reply(json!([]), 1, false)?)?;
    failed["stopReason"] = json!("error");
    failed["errorMessage"] = json!("529 overloaded");
    send(&mut app, serde_json::from_value(failed)?);
    app.reduce_agent(serde_json::from_value(
        json!({"type": "agent_end", "messages": []}),
    )?);
    send(&mut app, typed("next"));
    let lines = flat(&app.take_commits());
    let has = |needle: &str| lines.iter().filter(|line| line.contains(needle)).count();
    for needle in ["still running", "3 sessions listed", "529 overloaded"] {
        assert_eq!(has(needle), 1, "{needle}: {lines:#?}");
    }
    Ok(())
}

fn status_row(app: &mut App) -> Result<String, Box<dyn Error>> {
    let area = Rect::new(0, 0, 100, 12);
    let mut buffer = Buffer::empty(area);
    let _ = yi_tui::render::paint_pane(app, None, &mut buffer, area, &mut 0);
    (0..area.height)
        .map(|y| {
            (0..area.width)
                .filter_map(|x| buffer.cell((x, y)).map(|cell| cell.symbol().to_owned()))
                .collect::<String>()
        })
        .find(|row| row.contains("/ 128K"))
        .ok_or_else(|| "no context figure on the status row".into())
}

/// Dies with the figure copied from the last reply: a reply with no usage object read as 0, and
/// a resumed pane showed 0 until its next reply ended.
#[test]
fn a_resumed_pane_shows_the_context_its_last_counted_reply_reported() -> TestResult {
    let mut app = app();
    app.apply(Reply::History(vec![
        entry(1, typed("look at the tools")),
        entry(
            2,
            reply(json!([{"type": "text", "text": "reading"}]), 103_212, false)?,
        ),
        entry(
            3,
            reply(json!([{"type": "text", "text": "no usage"}]), 0, true)?,
        ),
    ]));
    let row = status_row(&mut app)?;
    assert!(row.contains("80% / 128K"), "resumed: {row:?}");
    app.reduce_agent(AgentEvent::MessageEnd {
        message: reply(json!([{"type": "text", "text": "again"}]), 0, true)?,
    });
    let row = status_row(&mut app)?;
    assert!(
        row.contains("80% / 128K"),
        "after a usage-less reply: {row:?}"
    );
    Ok(())
}

/// Dies when a resumed session draws a thought above the read that came before it: a thought's
/// row leads what it led to, and on a resume only the order of the entries says which that is.
#[test]
fn a_replayed_thought_after_a_read_lands_under_that_read() -> TestResult {
    let read = json!([
        {"type": "toolCall", "id": "c1", "name": "read", "arguments": {"path": "Cargo.toml"}},
    ]);
    let after = json!([
        {"type": "thinking", "thinking": "the manifest names the crate"},
        {"type": "text", "text": "It is yi."},
    ]);
    let mut app = app();
    app.replay_entries(&[
        entry(1, typed("which crate")),
        entry(2, reply(read, 900, false)?),
        entry(3, result("c1", "read", "1:[package]\n2:name = \"yi\"")?),
        entry(4, reply(after, 900, false)?),
    ]);
    let lines = flat(&app.take_commits());
    let read = (lines.iter().find(|line| line.contains("Cargo.toml")))
        .ok_or_else(|| format!("no read row: {lines:#?}"))?;
    assert!(!read.contains('∴'), "{lines:#?}");
    let at = |needle: &str| lines.iter().position(|line| line.contains(needle));
    let (read, thought) = (at("Cargo.toml"), at("∴ thought · 28 chars"));
    assert!(
        read < thought && thought.is_some() && thought < at("── Answer ─"),
        "read {read:?}, thought {thought:?}: {lines:#?}"
    );
    Ok(())
}

/// Dies with the old replay: `→ Read` with no path, a card per todo step, and no thought or
/// divider, where the live turn had drawn all of them.
#[test]
fn a_replayed_turn_reads_as_the_live_one_did() -> TestResult {
    let calls = json!([
        {"type": "thinking", "thinking": "the manifest names the crate"},
        {"type": "toolCall", "id": "c1", "name": "read", "arguments": {"path": "Cargo.toml"}},
        {"type": "toolCall", "id": "c2", "name": "todo", "arguments": {"op": "start", "id": "t1"}},
    ]);
    let mut app = app();
    app.replay_entries(&[
        entry(1, typed("first question")),
        entry(2, reply(calls, 900, false)?),
        entry(3, result("c1", "read", "1:[package]\n2:name = \"yi\"")?),
        entry(4, result("c2", "todo", "Todos 0/2 · running: t1")?),
        entry(5, typed("second question")),
    ]);
    let lines = flat(&app.take_commits());
    let at = |needle: &str| lines.iter().position(|line| line.contains(needle));
    assert!(
        at("Cargo.toml").is_some(),
        "the read names its file: {lines:#?}"
    );
    let fold = at("  ∴ thought · 28 chars");
    assert!(
        fold.is_some() && fold < at("Cargo.toml"),
        "the thought replays as its fold, above the read it led to: {lines:#?}"
    );
    assert!(
        at("Todo").is_none(),
        "a todo step is the HUD's, not a card: {lines:#?}"
    );
    let (first, second) = (at("first question"), at("second question"));
    // The divider between turns is one blank row, directly above the next prompt's bar.
    let divided = lines.windows(2).enumerate().any(|(i, pair)| {
        let opens = pair[0].trim().is_empty() && pair[1].starts_with('┃');
        opens && Some(i) > first && Some(i) < second
    });
    assert!(divided, "a divider opens the second turn: {lines:#?}");
    Ok(())
}

/// Dies with a block a newer build wrote replayed as nothing: an assistant turn whose only words
/// sit in such a block drew no row, and the user could not tell a reply was there.
#[test]
fn a_replayed_block_this_build_cannot_read_draws_its_notice_not_its_type() -> TestResult {
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../types/tests/fixtures/v4-unknown-content.jsonl"
    );
    let mut entries = Vec::new();
    for line in std::fs::read_to_string(fixture)?.lines().skip(1) {
        let mutation: yi_types::wire::Mutation = serde_json::from_str(line)?;
        if let yi_types::wire::Mutation::Entry { entry, .. } = mutation {
            entries.push(entry);
        }
    }
    let mut app = app();
    app.replay_entries(&entries);
    let lines = flat(&app.take_commits());
    let notices = lines
        .iter()
        .filter(|line| line.contains("[… 1 content block left out: its type is newer"))
        .count();
    assert_eq!(
        notices, 4,
        "one per block: user, two in the reply, tool: {lines:#?}"
    );
    assert!(
        !lines
            .iter()
            .any(|line| line.contains("webSearchToolResult") || line.contains("audio/wav")),
        "a block's own type is file text, never drawn: {lines:#?}"
    );
    Ok(())
}

fn priced(text: &str, cost: f64, unknown: bool) -> Result<AgentMessage, Box<dyn Error>> {
    Ok(serde_json::from_value(json!({
        "role": "assistant", "content": [{"type": "text", "text": text}], "api": "faux",
        "provider": "faux", "model": "faux-1", "stopReason": "stop", "timestamp": 0,
        "usage": {"input": 400, "output": 20, "cacheRead": 9_600, "cacheWrite": 0,
            "totalTokens": 10_020, "unknown": unknown,
            "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": cost}},
    }))?)
}

/// Dies with a restarted `yi` showing $0 for a session that had spent: the row's dollars were a
/// sum of live replies. A second load (a rewind, a reconnect) must set the figure, not add to it.
#[test]
fn a_resumed_session_shows_its_stored_spend_and_cache_rate_once() -> TestResult {
    use std::sync::Arc;
    use yi_runtime::session_store::{CreateOptions, JsonlRepo, SessionRepo, lock_session};
    let dir = crate::scratch::Scratch::new("yi-tui-resume-spend")?;
    let mut repo = JsonlRepo::new(dir.to_path_buf(), "/tmp".to_owned());
    let store = repo.create(CreateOptions::default())?;
    {
        let mut ledger = lock_session(&store);
        ledger.append_message("main", typed("price the build"))?;
        ledger.append_message("main", priced("costed", 0.1, false)?)?;
        ledger.append_message("main", priced("unreported", 0.0, true)?)?;
        let record = crate::usage_record::child_usage(ledger.next_id(), 100, 0.05)?;
        ledger.append_record(record)?;
    }
    let session = Arc::new(yi_runtime::AgentSession::new(
        yi_runtime::SessionConfig {
            system_prompt: String::new(),
            model: common::test_model("faux-1"),
            thinking_level: None,
            tool_execution: yi_runtime::ExecutionMode::Sequential,
        },
        Arc::new(yi_runtime::ProviderStream::new(None)),
    ));
    session.attach_store(store)?;
    let mut port = Arc::clone(&session);
    let mut app = app();
    for load in ["first", "second"] {
        app.load_history(&mut port);
        let row = status_row(&mut app)?;
        assert!(
            row.contains("≥$0.150") && row.contains("95% cached"),
            "{load} load: {row:?}"
        );
    }
    Ok(())
}

const PLANNED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/sessions/01a2388e.jsonl"
);

/// The words of each line the transcript draws for the plan and the answer, with the durations
/// cut off: a live turn and a resumed one run on different clocks.
fn plan_marks(lines: &[String]) -> Vec<String> {
    let ruled = |c: char| matches!(c, '─' | '━' | ' ');
    let mut marks = Vec::new();
    for line in lines {
        let words = line.trim_matches(ruled);
        if words.starts_with('▶') {
            marks.push(words.split(" ━").next().unwrap_or_default().to_owned());
        } else if words.starts_with('✓') {
            let said = words.rsplit_once(" · ").map_or(words, |(said, _)| said);
            marks.push(said.to_owned());
        } else if let Some(note) = words.strip_prefix("Answer") {
            let calls = note.split(" · ").find(|part| part.contains("call"));
            marks.push(format!(
                "Answer {}",
                calls.unwrap_or_default().trim_matches(ruled)
            ));
        }
    }
    marks
}

/// Dies if a step's lines are drawn from the list instead of the calls, or only on one path:
/// a resumed session then shows a plan the live one never drew, or none.
///
/// The session is a real turn `yi serve` played from a three-call script on 2026-12-02, written
/// by `evals/record.py --scrub-only`: the stderr noise under the commit is the machine's own.
#[test]
fn a_recorded_planned_turn_draws_the_same_step_lines_live_and_resumed() -> TestResult {
    let text = std::fs::read_to_string(PLANNED)?;
    let mut entries = Vec::new();
    for line in text.lines() {
        let row: Value = serde_json::from_str(line)?;
        let field = |key: &str| row.get(key).and_then(Value::as_str);
        if (field("kind"), field("lane")) == (Some("entry"), Some("main")) {
            entries.push(serde_json::from_value::<Entry>(row.clone())?);
        }
    }
    let mut resumed = app();
    resumed.replay_entries(&entries);
    let resumed = flat(&resumed.take_commits());
    let mut live = app();
    common::replay_stream(&mut live, std::path::Path::new(PLANNED))?;
    let live = flat(&live.take_commits());
    let want = [
        "▶ 1 of 3  Write the note",
        "✓ 1 Write the note · wrote note.txt",
        "▶ 2 of 4  Commit the note",
        "✓ 2 Commit the note",
        "▶ 3 of 4  Report what landed",
        "✓ 3 Report what landed",
        "Answer 4 calls",
    ];
    assert_eq!(plan_marks(&live), want, "live: {live:#?}");
    assert_eq!(plan_marks(&resumed), want, "resumed: {resumed:#?}");
    for rows in [&live, &resumed] {
        assert!(
            !rows.iter().any(|row| row.contains("[todo:")),
            "the row the lines were read from is drawn again: {rows:#?}"
        );
        let open = rows.iter().position(|row| row.contains("▶ 2 of 4"));
        let card = rows
            .iter()
            .position(|row| row.contains("$ git add note.txt"));
        assert!(
            open < card && open.is_some(),
            "a step's line is above its first call: {rows:#?}"
        );
    }
    // A resumed step is timed on the session's own clock: the commit step ran from the write's
    // result to the status check's, which the entries put seconds apart.
    let landed = |call: &str| {
        entries.iter().find_map(|entry| match entry {
            Entry::Message {
                message: AgentMessage::ToolResult { tool_call_id, .. },
                timestamp,
                ..
            } if tool_call_id == call => Some(*timestamp),
            _ => None,
        })
    };
    let took = landed("p4")
        .zip(landed("p2"))
        .map(|(end, start)| end - start);
    let took = yi_tui::cell::elapsed_label(took.ok_or("the session lost its calls")?);
    let close = resumed
        .iter()
        .find(|row| row.contains("✓ 2 Commit the note"));
    assert!(
        close.is_some_and(|row| row.trim_end().ends_with(&format!(" · {took} ──"))),
        "step 2 took {took}: {close:?}"
    );
    Ok(())
}

/// Dies with "Answer" over words that are not one: prose in a message that goes on to call a
/// tool is talk on the way, and only the block that ends the work gets the rule, live or resumed.
#[test]
fn only_the_prose_that_ends_the_work_gets_the_answers_rule() -> TestResult {
    let call = |id: &str, command: &str| json!({"type": "toolCall", "id": id, "name": "bash", "arguments": {"command": command}});
    let talk = json!([{"type": "text", "text": "Checking the manifest next."}, call("c2", "cat Cargo.toml")]);
    let messages = [
        typed("which crate is this"),
        reply(json!([call("c1", "ls")]), 10, false)?,
        result("c1", "bash", "Cargo.toml\nsrc")?,
        reply(talk, 10, false)?,
        result("c2", "bash", "[package]\nname = \"yi\"")?,
        reply(
            json!([{"type": "text", "text": "The crate is yi."}]),
            10,
            false,
        )?,
    ];
    let mut resumed = app();
    let entries: Vec<Entry> = (1..)
        .zip(&messages)
        .map(|(seq, m)| entry(seq, m.clone()))
        .collect();
    resumed.replay_entries(&entries);
    let mut live = app();
    live.reduce_agent(AgentEvent::AgentStart);
    for message in &messages {
        match message {
            AgentMessage::ToolResult {
                tool_call_id,
                tool_name,
                content,
                ..
            } => {
                live.reduce_agent(AgentEvent::ToolExecutionStart {
                    tool_call_id: tool_call_id.clone(),
                    tool_name: tool_name.clone(),
                    args: Value::Null,
                });
                live.reduce_agent(AgentEvent::ToolExecutionEnd {
                    tool_call_id: tool_call_id.clone(),
                    tool_name: tool_name.clone(),
                    result: yi_types::event::ToolResult {
                        content: content.clone(),
                        details: Value::Null,
                        usage: None,
                        added_tool_names: None,
                        terminate: None,
                    },
                    is_error: false,
                });
            }
            _ => {
                live.reduce_agent(AgentEvent::MessageStart {
                    message: message.clone(),
                });
                for event in yi_runtime::faux::stream_with_deltas(message) {
                    live.reduce_agent(AgentEvent::MessageUpdate {
                        assistant_message_event: event,
                    });
                }
                live.reduce_agent(AgentEvent::MessageEnd {
                    message: message.clone(),
                });
            }
        }
    }
    for (path, rows) in [
        ("resumed", flat(&resumed.take_commits())),
        ("live", flat(&live.take_commits())),
    ] {
        let at = |needle: &str| rows.iter().position(|row| row.contains(needle));
        let ruled: Vec<usize> = (0..rows.len())
            .filter(|at| rows.get(*at).is_some_and(|row| row.contains("── Answer ─")))
            .collect();
        let [answer] = ruled.as_slice() else {
            return Err(
                format!("{path}: one answer rule, found {}: {rows:#?}", ruled.len()).into(),
            );
        };
        assert!(
            at("Checking the manifest next.") < Some(*answer)
                && Some(*answer) < at("The crate is yi."),
            "{path}: the rule sits over the last block only: {rows:#?}"
        );
        let rule = rows.get(*answer).map(String::as_str).unwrap_or_default();
        assert!(
            rule.contains("2 calls"),
            "{path}: it counts the turn's calls: {rule}"
        );
    }
    Ok(())
}
