//! Watch panes: a background job read a slice at a time, and the one a backgrounded command opens.

use serde_json::{Value, json};
use yi_types::acp::JOB_OUTPUT_METHOD;

use super::pointed::{THREAD, ask, drawn, viewer, watches, window};
use super::{Check, feed, sent, update};
use crate::ids::{Millis, SettingKey, ThreadId};
use crate::model::Model;
use crate::msg::{Msg, step};
use crate::reduce::jobs::watch::{self, POLL, Watch};
use crate::reduce::threads::Thread;
use crate::settings::schema::SettingValue;
use crate::settings::store::SettingsMsg;
use crate::wire::event::{Down, WireEvent};
use crate::wire::replay::Sync;

/// The reads a tick at `at` sends.
fn tick(model: &mut Model, at: u64) -> Result<Vec<Value>, Box<dyn std::error::Error>> {
    let effects = step(model, Msg::Tick(Millis(at)));
    let frames = sent(&effects)?.into_iter();
    Ok(frames
        .filter(|frame| frame["method"] == JOB_OUTPUT_METHOD)
        .collect())
}

fn up(model: &mut Model, at: u64) {
    let (at, server, latency) = (Millis(at), "0.0.0".to_owned(), None);
    step(
        model,
        Msg::Wire(WireEvent::Up {
            at,
            server,
            latency,
        }),
    );
}

/// The server's answer to the one read in `asked`, as a frame carrying `answer`'s fields.
fn reply(model: &mut Model, asked: &[Value], answer: Value) -> Check {
    let [read] = asked else {
        return Err(format!("{} reads to answer", asked.len()).into());
    };
    let mut frame = json!({"jsonrpc": "2.0", "id": read["id"]});
    if let (Some(frame), Some(answer)) = (frame.as_object_mut(), answer.as_object()) {
        frame.extend(answer.clone());
    }
    step(model, Msg::Wire(WireEvent::Line(frame.to_string())));
    Ok(())
}

fn since(asked: &[Value]) -> Vec<Value> {
    asked.iter().map(|read| read["params"].clone()).collect()
}

fn read(model: &Model, job: u64) -> Result<&Watch, String> {
    let watched = (ThreadId::new(THREAD), job);
    model
        .wire
        .watches
        .get(&watched)
        .ok_or(format!("no watch of job {job}"))
}

/// A window showing job 3's watch, connected to the server since `at`.
fn watching(at: u64) -> Result<Model, Box<dyn std::error::Error>> {
    let mut model = window("code");
    ask(&mut model, at, "job://3", "tab")?;
    up(&mut model, at);
    Ok(model)
}

/// Dies with a job that redraws one line with `\r` growing the pane's text without bound.
#[test]
fn output_with_no_line_break_is_cut_at_the_byte_cap() -> Check {
    let mut model = watching(1_000)?;
    let first = tick(&mut model, 1_000)?;
    let text = "é".repeat(watch::MAX_BYTES);
    let output = json!({"command": "build", "text": text, "next": 9, "dropped": 0, "done": false});
    reply(&mut model, &first, json!({"result": output}))?;
    let kept = read(&model, 3)?;
    assert!(kept.text.len() <= watch::MAX_BYTES, "{}", kept.text.len());
    assert_eq!(
        kept.dropped,
        u64::try_from(2 * watch::MAX_BYTES - kept.text.len())?,
        "the cut bytes are not counted"
    );
    Ok(())
}

#[test]
fn dropped_bytes_remain_visible_across_reads() -> Check {
    let mut model = watching(1_000)?;
    let first = tick(&mut model, 1_000)?;
    let output = json!({"command": "cargo build", "text": "one\n", "next": 104,
        "dropped": 100, "done": false});
    reply(&mut model, &first, json!({"result": output}))?;
    let second = tick(&mut model, 1_000 + POLL.0)?;
    let output = json!({"command": "cargo build", "text": "two\n", "next": 108,
        "dropped": 0, "done": false});
    reply(&mut model, &second, json!({"result": output}))?;
    assert_eq!(
        read(&model, 3)?.dropped,
        100,
        "a later read erased the cut notice"
    );
    let third = tick(&mut model, 1_000 + 2 * POLL.0)?;
    let output = json!({"command": "cargo build", "text": "three\n", "next": 164,
        "dropped": 50, "done": false});
    reply(&mut model, &third, json!({"result": output}))?;
    assert_eq!(read(&model, 3)?.dropped, 150, "both gaps must be counted");
    Ok(())
}

/// Dies with a watch that reads from the wrong offset, asks again before its answer or its
/// poll, loses a line break, or keeps asking after its job settled.
#[test]
fn a_watch_reads_its_job_from_next_until_it_settles() -> Check {
    let mut model = window("code");
    ask(&mut model, 1_000, "job://3", "tab")?;
    assert!(tick(&mut model, 1_000)?.is_empty(), "no server, no read");
    up(&mut model, 2_000);
    let first = tick(&mut model, 2_000)?;
    let params = json!({"sessionId": THREAD, "job": 3, "since": 0});
    assert_eq!(since(&first), [params]);
    let waited = 2_000 + POLL.0;
    assert!(
        tick(&mut model, waited)?.is_empty(),
        "a slow answer is waited for"
    );
    let output = json!({"command": "cargo build", "text": "one\r\ntwo\n", "next": 8,
        "dropped": 0, "done": false});
    reply(&mut model, &first, json!({"result": output}))?;
    let watch = read(&model, 3)?;
    assert_eq!(watch.text.lines().collect::<Vec<_>>(), ["one", "two"]);
    assert_eq!(
        (watch.command.as_str(), &watch.ended),
        ("cargo build", &None)
    );
    assert!(
        tick(&mut model, waited + POLL.0 - 1)?.is_empty(),
        "not before the poll"
    );
    let second = tick(&mut model, waited + POLL.0)?;
    assert_eq!(
        since(&second)[0]["since"],
        8,
        "from where the last read ended"
    );

    let done = json!({"command": "cargo build", "text": "three\n", "next": 14, "dropped": 0,
        "done": true, "exitCode": 0});
    reply(&mut model, &second, json!({"result": done}))?;
    let watch = read(&model, 3)?;
    assert_eq!(watch.text, "one\ntwo\nthree\n");
    assert_eq!(watch.ended.as_deref(), Some("exited 0"));
    assert!(
        tick(&mut model, waited + 9 * POLL.0)?.is_empty(),
        "a settled job is done"
    );
    Ok(())
}

/// Dies with a watch left waiting on an answer the dropped connection took with it, or one
/// that asks a server it is not connected to.
#[test]
fn a_read_the_connection_lost_is_asked_again_once_it_is_back() -> Check {
    let mut model = watching(1_000)?;
    let first = tick(&mut model, 1_000)?;
    assert_eq!(first.len(), 1);
    let why = Down::Closed("gone".to_owned());
    step(
        &mut model,
        Msg::Wire(WireEvent::Down {
            at: Millis(1_100),
            why,
        }),
    );
    assert!(
        tick(&mut model, 5_000)?.is_empty(),
        "nothing is asked while down"
    );
    up(&mut model, 6_000);
    let again = tick(&mut model, 6_000)?;
    assert_eq!(since(&again), since(&first), "the same slice, asked again");
    Ok(())
}

/// Dies with a watch that keeps asking a worker that no longer holds its job, or that does
/// not say why it stopped.
#[test]
fn a_job_the_worker_no_longer_holds_ends_its_watch() -> Check {
    let mut model = watching(1_000)?;
    let first = tick(&mut model, 1_000)?;
    let refusal = json!({"error": {"code": -32602, "message": "no job 3"}});
    reply(&mut model, &first, refusal)?;
    assert_eq!(read(&model, 3)?.ended.as_deref(), Some("no job 3"));
    assert!(tick(&mut model, 9_000)?.is_empty());
    Ok(())
}

/// `tool_execution_end` for a `bash` call that moved to the background, as the tool writes its
/// details; `job` none for one that ran to its end.
fn ended(seq: u64, call: &str, job: Option<u64>) -> Value {
    let details = match job {
        Some(job) => json!({"job": job, "backgrounded": true, "timeoutSecs": 600,
            "afterMs": 60_000}),
        None => json!({"exitCode": 0, "durationMs": 73}),
    };
    let result = json!({"content": [{"type": "text", "text": "cargo test"}], "details": details});
    let event = json!({"type": "tool_execution_end", "toolCallId": call, "toolName": "bash",
        "result": result, "isError": false});
    update(
        THREAD,
        json!({"sessionUpdate": "_yi/event", "event": event, "seq": seq}),
    )
}

/// Dies with the setting off opening a pane for every backgrounded command, on opening none,
/// a command that finished in the foreground opening one, or a watch taking the person's tab.
#[test]
fn a_backgrounded_command_opens_a_quiet_watch_only_with_the_setting_on() -> Check {
    let mut model = window("code");
    let viewer = viewer(&model)?;
    let declare = SettingsMsg::Declare(vec![watch::ROW]);
    step(&mut model, Msg::Settings(declare));
    let id = ThreadId::new(THREAD);
    let mut thread = Thread::new(id.clone());
    thread.sync = Sync::Live(None);
    model.wire.threads.insert(id, thread);
    feed(&mut model, 1_000, &ended(1, "c1", Some(4)));
    assert!(watches(&model, 4).is_empty(), "off by default");
    let on = Some(SettingValue::Flag(true));
    let set = SettingsMsg::Set(SettingKey::fixed(watch::AUTO), on);
    step(&mut model, Msg::Settings(set));
    let panes = |model: &Model| model.grid.panes.len();
    let before = panes(&model);
    feed(&mut model, 2_000, &ended(2, "c2", None));
    assert_eq!(panes(&model), before, "a command that ran to its end");
    feed(&mut model, 3_000, &ended(3, "c3", Some(5)));
    let [five] = watches(&model, 5)[..] else {
        return Err("not one watch of job 5".into());
    };
    assert_eq!(panes(&model), before + 1, "that one alone");
    assert!(
        drawn(&model, viewer) && !drawn(&model, five),
        "the person's tab stays"
    );
    Ok(())
}
