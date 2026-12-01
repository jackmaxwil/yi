//! A supervisor child: a session that owns a plan one level down and is held open by its rows.

use crate::scratch::Scratch;

use std::error::Error;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use yi_ai::faux::{faux_assistant_message, faux_text, faux_tool_call};
use yi_runtime::{AgentSession, ProviderStream, SessionConfig, SubagentHost};
use yi_types::message::{AgentMessage, StopReason};

type TestResult = Result<(), Box<dyn Error>>;
type Family = (AgentSession, Arc<SubagentHost>, Arc<ProviderStream>);

const BRIEF: &str = "Which line of notes.txt names the sky? Hand it to a reader.";
const ANSWER: &str = r#"{"outcome": "line 2 names the sky", "evidence": ["local://notes.txt#L2"], "warnings": [], "not_done": []}"#;

/// A root wired as `yi` wires one, at the default depth of one, over one scripted stream.
fn family(root: &Scratch) -> Result<Family, Box<dyn Error>> {
    std::fs::write(root.join("notes.txt"), "red sun\nblue sky\ngreen sea\n")?;
    let provider = Arc::new(ProviderStream::new(None));
    let mut session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: crate::support::faux_model(128_000),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        },
        Arc::clone(&provider),
    );
    let cwd = root.to_string_lossy();
    session.attach_store(yi_session::create_flat_session(
        root.join("root"),
        cwd,
        None,
    )?)?;
    let wiring = crate::wiring::root_wiring(Arc::clone(&provider), root);
    let host = yi_runtime::attach_runtime(&mut session, wiring);
    Ok((session, host, provider))
}

fn kwargs(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

fn calls(calls: &[(&str, &str, Value)]) -> AgentMessage {
    let content = calls
        .iter()
        .map(|(id, name, args)| faux_tool_call(id, name, kwargs(args.clone())))
        .collect();
    faux_assistant_message(content, StopReason::ToolUse)
}

fn said(text: &str) -> AgentMessage {
    faux_assistant_message(vec![faux_text(text)], StopReason::Stop)
}

/// Every entry of a store as the JSON its file holds, oldest first.
fn entries(store: &yi_session::SharedSession) -> Result<Vec<Value>, Box<dyn Error>> {
    let query = yi_session::EntryQuery {
        order: yi_session::EntryOrder::OldestFirst,
        ..Default::default()
    };
    let found = yi_session::lock_session(store).find_entries(&query)?;
    Ok(found
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<_, _>>()?)
}

fn trail(rows: &[Value], event: &str) -> Vec<Value> {
    rows.iter()
        .filter(|row| row["customType"] == "child" && row["data"]["event"] == event)
        .map(|row| row["data"].clone())
        .collect()
}

/// The supervisor's first reply writes one reader row. Every later reply
/// on the family's one stream is the same text: the reader and the supervisor race for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_supervisors_row_runs_a_level_down_and_its_ending_wakes_the_supervisor() -> TestResult {
    let root = Scratch::new("yi-supervisor-row")?;
    let (session, host, provider) = family(&root)?;
    let plan = json!({"op": "set", "goal": "name the sky line", "todos": [{
        "label": "find the sky line",
        "delegation": {"spec": {"role": "reader"},
            "accept": {"stated": "quotes the line that names the sky"},
            "context": ["local://notes.txt#L1-3"]}}]});
    provider.queue_faux(vec![
        calls(&[("s1", "plan", plan)]),
        said(ANSWER),
        said(ANSWER),
        said(ANSWER),
    ]);
    let spawn = json!({"role": "supervisor", "name": "area", "partition": ["local://notes.txt"]});
    host.spawn(BRIEF.to_owned(), kwargs(spawn))?;
    let mut result = Err(String::new());
    crate::support::wait_until(20_000, || {
        result = host.result("area", None);
        result.is_ok()
    })
    .await;
    let result = result?;
    assert_eq!(result["text"], ANSWER);
    assert_eq!(
        host.children_view().len(),
        1,
        "the row's child is the supervisor's, not the root's"
    );

    let own = host
        .transcript("area")
        .ok_or("the supervisor kept no transcript")?;
    let rows = entries(&own)?;
    let spawned = trail(&rows, "spawned");
    let [row] = spawned.as_slice() else {
        return Err(format!("one row, one child: {spawned:?}").into());
    };
    assert_eq!(row["name"], "name-the-sky-line/find-the-sky-line");
    assert_eq!(row["role"], "reader");
    let texts: Vec<String> = rows
        .iter()
        .filter(|row| row["type"] == "message")
        .map(|row| row["message"].to_string())
        .collect();
    let told = texts
        .iter()
        .position(|text| text.contains("plan: not accepted"));
    let told = told.ok_or_else(|| format!("the row's ending never reached it: {texts:?}"))?;
    let line = &texts[told];
    assert!(
        line.contains("its product is plan://name-the-sky-line/artifacts/"),
        "an owner with no one to ask is told where the product is: {line}"
    );
    assert!(
        line.contains("Its brief: ") && line.contains("bytes sent"),
        "the row's brief report rides the engine's line: {line}"
    );
    let last = texts
        .iter()
        .rposition(|text| text.contains("\"role\":\"assistant\""));
    assert!(
        last > Some(told),
        "its answer follows what its row brought back, {told} then {last:?}"
    );

    let store = session.store().ok_or("the root has no store")?;
    let mine = entries(&store)?;
    let role = |event: &str, key: &str| (trail(&mine, event).first()).map(|row| row[key].clone());
    assert_eq!(role("spawned", "role"), Some(json!("supervisor")));
    assert_eq!(role("ended", "exit"), Some(json!({"kind": "completed"})));
    // Its ending is journaled after its row's: a run that ended at its first idle is earlier.
    let at = |rows: &[Value], kind: &str, key: &str, value: &str| {
        let found =
            (rows.iter()).find(|row| row["customType"] == kind && row["data"][key] == value);
        found.and_then(|row| row["timestamp"].as_u64())
    };
    let (left, ended) = (
        at(&rows, "plan_op", "op", "left"),
        at(&mine, "child", "event", "ended"),
    );
    assert!(
        left.is_some() && ended >= left,
        "row left at {left:?}, supervisor ended at {ended:?}"
    );
    Ok(())
}

/// Dies with the plan wiring a supervisor shares with a root: with no finish hook on its host
/// the first row's ending is never taken, and the row waiting on it never starts.
#[tokio::test(flavor = "multi_thread")]
async fn a_row_waiting_on_another_starts_once_the_first_rows_check_passes() -> TestResult {
    let root = Scratch::new("yi-supervisor-after")?;
    let (_session, host, provider) = family(&root)?;
    let plan = json!({"op": "set", "goal": "note then read", "todos": [
        {"label": "write the note",
         "delegation": {"spec": {"role": "writer"}, "accept": {"command": "true"}}},
        {"label": "find the sky line", "after": ["write the note"],
         "delegation": {"spec": {"role": "reader"},
            "accept": {"stated": "quotes the line that names the sky"},
            "context": ["local://notes.txt#L1-3"]}}]});
    let mut script = vec![calls(&[("s1", "plan", plan)])];
    script.extend((0..6).map(|_| said(ANSWER)));
    provider.queue_faux(script);
    host.spawn(
        BRIEF.to_owned(),
        kwargs(json!({"role": "supervisor", "name": "area"})),
    )?;
    let mut result = Err(String::new());
    crate::support::wait_until(30_000, || {
        result = host.result("area", None);
        result.is_ok()
    })
    .await;
    result?;
    let own = host
        .transcript("area")
        .ok_or("the supervisor kept no transcript")?;
    let rows = entries(&own)?;
    let names: Vec<Value> = (trail(&rows, "spawned").iter())
        .map(|row| row["name"].clone())
        .collect();
    assert_eq!(
        names,
        [
            json!("note-then-read/write-the-note"),
            json!("note-then-read/find-the-sky-line")
        ],
        "the second row starts only after the first"
    );
    let told = rows.iter().map(|row| row["message"].to_string());
    let accepted: Vec<String> = told
        .filter(|text| text.contains("plan: accepted"))
        .collect();
    assert!(
        matches!(accepted.as_slice(), [line] if line.contains("write the note")),
        "a row a command judged is accepted by Yi alone: {accepted:?}"
    );
    Ok(())
}

/// A supervisor run to its end on one `plan` call and identical replies; its own entries.
async fn supervised(tag: &str, plan: Value) -> Result<Vec<Value>, Box<dyn Error>> {
    let root = Scratch::new(tag)?;
    let (_session, host, provider) = family(&root)?;
    let mut script = vec![calls(&[("s1", "plan", plan)])];
    script.extend((0..6).map(|_| said(ANSWER)));
    provider.queue_faux(script);
    let spawn = json!({"role": "supervisor", "name": "area"});
    host.spawn(BRIEF.to_owned(), kwargs(spawn))?;
    let mut result = Err(String::new());
    crate::support::wait_until(30_000, || {
        result = host.result("area", None);
        result.is_ok()
    })
    .await;
    result?;
    let own = host
        .transcript("area")
        .ok_or("the supervisor kept no transcript")?;
    entries(&own)
}

/// The engine's line for the row `label`, as the supervisor's transcript holds it.
fn ending(rows: &[Value], label: &str) -> Result<String, Box<dyn Error>> {
    let mut told = rows.iter().map(|row| row["message"].to_string());
    let line = told.find(|text| text.contains(label) && text.contains("plan: "));
    line.ok_or_else(|| format!("the ending of {label} never reached the supervisor").into())
}

fn written(check: &str) -> Value {
    json!({"label": "write the note",
        "delegation": {"spec": {"role": "writer"}, "accept": {"command": check}}})
}

/// Dies with the warning arm of the engine's finish: under a supervisor a red command would
/// fail its row, withhold the result and leave the row waiting on it unstarted.
#[tokio::test(flavor = "multi_thread")]
async fn a_red_check_under_a_supervisor_is_a_warning_beside_the_rows_result() -> TestResult {
    let reader = json!({"label": "find the sky line", "after": ["write the note"],
        "delegation": {"spec": {"role": "reader"},
            "accept": {"stated": "quotes the line that names the sky"},
            "context": ["local://notes.txt#L1-3"]}});
    let red = written("sh -c 'echo the seam is loose; exit 1'");
    let plan = json!({"op": "set", "goal": "note then read", "todos": [red, reader]});
    let rows = supervised("yi-supervisor-red", plan).await?;
    let line = ending(&rows, "write the note")?;
    assert!(
        line.contains("plan: accepted") && line.contains("its product is plan://"),
        "the result still arrives: {line}"
    );
    assert!(
        line.contains("warning: its check is red: ") && line.contains("the seam is loose"),
        "beside it, the warning with the command's output: {line}"
    );
    let started = trail(&rows, "spawned").len();
    assert_eq!(
        started, 2,
        "the row waiting on it starts: a warning blocks nothing"
    );
    Ok(())
}

/// A warning past the cause cap is cut where a failure's cause is, and says where the rest is.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_red_output_is_cut_with_a_row_naming_where_the_rest_is() -> TestResult {
    let loud = "sh -c 'for n in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do echo the seam is loose at joint $n of the frame; done; exit 1'";
    let plan = json!({"op": "set", "goal": "note then read", "todos": [written(loud)]});
    let rows = supervised("yi-supervisor-loud", plan).await?;
    let line = ending(&rows, "write the note")?;
    assert!(
        line.contains("(CAUSE_CHARS 500)")
            && line.contains("read plan://note-then-read/artifacts/"),
        "kept of total, the cap and the call that gets the rest: {line}"
    );
    assert!(!line.contains("joint 20"), "the cut is real: {line}");
    Ok(())
}

/// Both replies after the row are slow, so the supervisor and its row's child are both mid
/// reply when it is deleted. Dies with the close in `released`: the child would run on.
#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_supervisor_closes_its_rows_children() -> TestResult {
    let root = Scratch::new("yi-supervisor-deleted")?;
    let (_session, host, provider) = family(&root)?;
    let plan = json!({"op": "set", "goal": "name the sky line", "todos": [{
        "label": "find the sky line",
        "delegation": {"spec": {"role": "reader"},
            "accept": {"stated": "quotes the line that names the sky"},
            "context": ["local://notes.txt#L1-3"]}}]});
    let slow = std::time::Duration::from_secs(60);
    provider.queue_faux_timed(vec![
        (calls(&[("s1", "plan", plan)]), std::time::Duration::ZERO),
        (said(ANSWER), slow),
        (said(ANSWER), slow),
    ]);
    host.spawn(
        BRIEF.to_owned(),
        kwargs(json!({"role": "supervisor", "name": "area"})),
    )?;
    let own = host
        .transcript("area")
        .ok_or("the supervisor kept no transcript")?;
    let started = crate::support::wait_until(20_000, || {
        entries(&own).is_ok_and(|rows| !trail(&rows, "spawned").is_empty())
    })
    .await;
    assert!(started, "the row's child never started");
    host.delete("area")?;
    let revoked = |rows: &[Value]| {
        rows.iter().any(|row| {
            row["customType"] == "lease" && row["data"].to_string().contains("the parent closed")
        })
    };
    let closed =
        crate::support::wait_until(20_000, || entries(&own).is_ok_and(|rows| revoked(&rows))).await;
    assert!(
        closed,
        "the row's child was left running: {:?}",
        entries(&own)?
    );
    Ok(())
}

/// Dies with the request shape left off a supervisor: `schema` would be taken and never checked.
#[tokio::test(flavor = "multi_thread")]
async fn a_supervisors_answer_is_held_to_the_schema_it_was_given() -> TestResult {
    let root = Scratch::new("yi-supervisor-schema")?;
    let (_session, host, provider) = family(&root)?;
    provider.queue_faux(vec![said("the sky is on line 2"), said(ANSWER)]);
    let schema = json!({"type": "object", "required": ["outcome"]});
    let spawn = json!({"role": "supervisor", "name": "area", "schema": schema});
    host.spawn(BRIEF.to_owned(), kwargs(spawn))?;
    let mut result = Err(String::new());
    crate::support::wait_until(20_000, || {
        result = host.result("area", None);
        result.is_ok()
    })
    .await;
    assert_eq!(
        result?["text"], ANSWER,
        "prose is sent back once for the object"
    );
    Ok(())
}

#[tokio::test]
async fn a_supervisor_refuses_what_only_a_full_child_takes() -> TestResult {
    let root = Scratch::new("yi-supervisor-refusals")?;
    let (_session, host, _provider) = family(&root)?;
    for (extra, said) in [
        (
            json!({"fork": "all"}),
            "a supervisor gets a partition, not a fork, and writes nothing to isolate; role=\"root\" spawns a full child",
        ),
        (
            json!({"isolation": "worktree"}),
            "a supervisor gets a partition, not a fork, and writes nothing to isolate; role=\"root\" spawns a full child",
        ),
        (
            json!({"check": "true"}),
            "a supervisor runs no check itself; put it on a row",
        ),
        (
            json!({"tools": ["read"]}),
            "a supervisor's tools are read, grep, get_context and plan; drop tools",
        ),
    ] {
        let mut args = kwargs(json!({"role": "supervisor"}));
        args.extend(kwargs(extra.clone()));
        let refused = host.spawn(BRIEF.to_owned(), args).err();
        assert_eq!(refused.as_deref(), Some(said), "{extra}");
    }
    let unknown = host
        .spawn(BRIEF.to_owned(), kwargs(json!({"role": "captain"})))
        .err();
    assert_eq!(
        unknown.as_deref(),
        Some(
            "rlm.run role must be \"reader\", \"worker\", \"supervisor\" or \"root\", got captain"
        )
    );
    assert!(host.children_view().is_empty(), "a refusal spawns nothing");
    Ok(())
}
