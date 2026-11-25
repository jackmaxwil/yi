use std::error::Error;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use yi_ai::faux::{faux_assistant_message, faux_tool_call};
use yi_types::message::{AgentMessage, Content, StopReason};

use crate::reader_e2e::{Family, Script, Setup, family_with, kwargs, reply};

type TestResult = Result<(), Box<dyn Error>>;

fn reads(windows: &[(&str, Value)]) -> AgentMessage {
    let calls = windows.iter().enumerate().map(|(n, (path, ranges))| {
        let args = kwargs(json!({"path": path, "ranges": ranges}));
        faux_tool_call(&format!("c{n}"), "read", args)
    });
    faux_assistant_message(calls.collect(), StopReason::ToolUse)
}

/// The parent's own read of `notes.txt`, shaped as a live session holds it: the call carries
/// the time, taken now, after the file was written; the result's own timestamp is zero.
fn parent_read(ranges: Value, result: &str) -> Vec<AgentMessage> {
    parent_read_at(ranges, result, yi_session::now_ms())
}

fn parent_read_at(ranges: Value, result: &str, called_ms: u64) -> Vec<AgentMessage> {
    let mut call = reads(&[("notes.txt", ranges)]);
    if let AgentMessage::Assistant { timestamp, .. } = &mut call {
        *timestamp = called_ms;
    }
    let result = AgentMessage::ToolResult {
        tool_call_id: "c0".to_owned(),
        tool_name: "read".to_owned(),
        content: vec![Content::Text {
            text: result.to_owned(),
            text_signature: None,
        }],
        details: None,
        usage: None,
        added_tool_names: None,
        is_error: false,
        timestamp: 0,
    };
    vec![call, result]
}

type Parent = yi_session::SharedSession;

/// A family whose parent keeps a live transcript, the one place a real host reads its reads.
fn briefed(script: Vec<AgentMessage>) -> Result<(Family, Script, Parent), Box<dyn Error>> {
    let script = Arc::new(Mutex::new(script));
    let parent: Parent = Arc::new(Mutex::new(yi_session::SessionStore::in_memory(
        yi_session::SessionMetadata {
            id: "brief-parent".to_owned(),
            created_at: 0,
            parent_session_id: None,
            name: None,
        },
    )));
    let setup = Setup {
        parent: Some(Arc::clone(&parent)),
        ..Setup::default()
    };
    Ok((family_with(8, Arc::clone(&script), setup)?, script, parent))
}

fn record(parent: &Parent, messages: Vec<AgentMessage>) -> TestResult {
    let mut store = yi_session::lock_session(parent);
    for message in messages {
        store.append_message("main", message)?;
    }
    Ok(())
}

/// The finish notice of the reader `name`, spawned on `script` and run to its end.
async fn notice_of(family: &Family, name: &str, extra: Value) -> Result<String, Box<dyn Error>> {
    let mut args = kwargs(json!({"name": name, "role": "reader"}));
    args.extend(kwargs(extra));
    family
        .host
        .spawn("Which line names the sky?".to_owned(), args)?;
    let head = format!("[subagent {name} ");
    let mut found = None;
    crate::support::wait_until(12_000, || {
        found = (family.notices.lock().ok())
            .and_then(|notices| notices.iter().find(|text| text.starts_with(&head)).cloned());
        found.is_some()
    })
    .await;
    found.ok_or_else(|| format!("no finish notice for {name}").into())
}

fn row<'a>(notice: &'a str, path: &str) -> Option<&'a str> {
    notice
        .lines()
        .find(|line| line.trim_start().starts_with(path))
}

#[tokio::test]
async fn a_child_that_rereads_its_parents_lines_is_told_apart_from_one_that_reads_others()
-> TestResult {
    let (family, script, history) = briefed(vec![
        reads(&[("notes.txt", json!([[1, 2]]))]),
        reply("line 2"),
    ])?;
    record(
        &history,
        parent_read(json!([[1, 2]]), "1:red sun\n2:blue sky"),
    )?;
    let again = notice_of(&family, "again", json!({})).await?;
    assert_eq!(
        row(&again, "notes.txt"),
        Some("  notes.txt: you already held L1-2"),
        "{again}"
    );
    *script.lock().map_err(|_| "poisoned")? =
        vec![reads(&[("notes.txt", json!([[3, 3]]))]), reply("line 3")];
    let other = notice_of(&family, "other", json!({})).await?;
    assert_eq!(row(&other, "notes.txt"), Some("  notes.txt"), "{other}");
    let result = family.host.result("again", None)?;
    let brief = result
        .get("brief")
        .and_then(Value::as_str)
        .ok_or("no brief in the result")?;
    assert!(brief.contains("you already held L1-2"), "{brief}");
    // The remedy the report and the skill name, run as the parent would: those lines, handed over.
    *script.lock().map_err(|_| "poisoned")? = vec![reply("line 2")];
    let handed = json!({"partition": ["local://notes.txt#L1-2"], "tools": []});
    let given = notice_of(&family, "given", handed).await?;
    let rows = crate::reader_e2e::child_rows(&family, "given").await?;
    let sent = rows
        .iter()
        .find(|(role, text)| role == "user" && text.contains("1:red sun"));
    let (_, sent) = sent.ok_or("the partition did not carry line 1")?;
    assert!(
        sent.contains("2:blue sky") && !sent.contains("green sea"),
        "{sent}"
    );
    assert!(!given.contains("It looked up"), "{given}");
    Ok(())
}

#[tokio::test]
async fn a_file_changed_since_the_parent_read_it_is_not_called_held() -> TestResult {
    let (family, _script, history) = briefed(vec![
        reads(&[("notes.txt", json!([[1, 2]]))]),
        reply("line 2"),
    ])?;
    record(
        &history,
        parent_read(json!([[1, 2]]), "1:red sun\n2:blue sky"),
    )?;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    std::fs::write(family.root.join("ws/notes.txt"), "grey sun\nblue sky\n")?;
    let notice = notice_of(&family, "stale", json!({})).await?;
    assert_eq!(row(&notice, "notes.txt"), Some("  notes.txt"), "{notice}");
    Ok(())
}

#[tokio::test]
async fn a_read_the_parent_made_after_the_spawn_was_never_the_briefs_to_carry() -> TestResult {
    let (family, _script, history) = briefed(vec![
        reads(&[("notes.txt", json!([[1, 2]]))]),
        reply("line 2"),
    ])?;
    let later = yi_session::now_ms().saturating_add(60_000);
    record(
        &history,
        parent_read_at(json!([[1, 2]]), "1:red sun\n2:blue sky", later),
    )?;
    let notice = notice_of(&family, "late", json!({})).await?;
    assert_eq!(row(&notice, "notes.txt"), Some("  notes.txt"), "{notice}");
    Ok(())
}

#[tokio::test]
async fn a_forked_childs_inherited_calls_are_not_its_own_lookups() -> TestResult {
    let script = Arc::new(Mutex::new(vec![reply("line 2")]));
    let seeded = parent_read(json!([[1, 2]]), "1:red sun\n2:blue sky");
    let setup = Setup {
        history: Arc::new(Mutex::new(seeded)),
        ..Setup::default()
    };
    let family = family_with(8, script, setup)?;
    let forked = notice_of(&family, "forked", json!({"role": "root", "fork": "all"})).await?;
    assert!(
        forked.contains("it pulled 0 bytes of tool results."),
        "{forked}"
    );
    assert!(!forked.contains("It looked up"), "{forked}");
    Ok(())
}

#[tokio::test]
async fn a_parents_cut_read_holds_no_lines() -> TestResult {
    let (family, _script, history) = briefed(vec![
        reads(&[("notes.txt", json!([[1, 2]]))]),
        reply("line 2"),
    ])?;
    let cut = "1:red sun\n[\u{2026} 1 of 3 lines (LIMIT 1); the rest: read offset=2]";
    record(&history, parent_read(json!([[1, 3]]), cut))?;
    let notice = notice_of(&family, "cut", json!({})).await?;
    assert_eq!(row(&notice, "notes.txt"), Some("  notes.txt"), "{notice}");
    Ok(())
}

#[tokio::test]
async fn a_parents_failed_read_holds_no_lines() -> TestResult {
    let (family, _script, history) = briefed(vec![
        reads(&[("notes.txt", json!([[1, 2]]))]),
        reply("line 2"),
    ])?;
    let mut failed = parent_read(json!([[1, 3]]), "notes.txt: permission denied");
    if let Some(AgentMessage::ToolResult { is_error, .. }) = failed.last_mut() {
        *is_error = true;
    }
    record(&history, failed)?;
    let notice = notice_of(&family, "refused", json!({})).await?;
    assert_eq!(row(&notice, "notes.txt"), Some("  notes.txt"), "{notice}");
    Ok(())
}

#[tokio::test]
async fn a_file_three_children_each_looked_up_is_named_to_the_third() -> TestResult {
    let turn = || vec![reads(&[("notes.txt", json!([[1, 1]]))]), reply("red")];
    let (family, script, _history) = briefed(turn())?;
    let first = notice_of(&family, "one", json!({})).await?;
    *script.lock().map_err(|_| "poisoned")? = turn();
    let second = notice_of(&family, "two", json!({})).await?;
    *script.lock().map_err(|_| "poisoned")? = turn();
    let third = notice_of(&family, "three", json!({})).await?;
    for early in [&first, &second] {
        assert_eq!(row(early, "notes.txt"), Some("  notes.txt"), "{early}");
    }
    assert_eq!(
        row(&third, "notes.txt"),
        Some("  notes.txt: 3 of your children looked it up"),
        "{third}"
    );
    Ok(())
}

#[tokio::test]
async fn a_thirteenth_looked_up_file_is_cut_with_a_row_and_twelve_are_whole() -> TestResult {
    let names =
        |count: usize| -> Vec<String> { (0..count).map(|n| format!("f{n:02}.txt")).collect() };
    let turn = |count: usize| {
        let files = names(count);
        let windows: Vec<(&str, Value)> = files
            .iter()
            .map(|file| (file.as_str(), json!([[1, 1]])))
            .collect();
        vec![reads(&windows), reply("done")]
    };
    let (family, script, _history) = briefed(turn(12))?;
    for file in names(13) {
        std::fs::write(family.root.join("ws").join(file), "x\n")?;
    }
    let whole = notice_of(&family, "twelve", json!({})).await?;
    assert!(whole.contains("It looked up 12 files itself:"), "{whole}");
    assert!(!whole.contains("REPORT_ROWS"), "{whole}");
    *script.lock().map_err(|_| "poisoned")? = turn(13);
    let cut = notice_of(&family, "thirteen", json!({})).await?;
    let want =
        "  [\u{2026} 12 of 13 looked-up files (REPORT_ROWS 12); the rest: read history://thirteen]";
    assert!(cut.lines().any(|line| line == want), "{cut}");
    Ok(())
}

#[tokio::test]
async fn a_brief_at_its_cap_and_what_a_reader_lacked_are_reported() -> TestResult {
    let (family, script, _history) = briefed(vec![reply(
        "Nothing here decides it.\nMissing: the caller of sky()",
    )])?;
    std::fs::write(family.root.join("ws/big.txt"), "x".repeat(70_000))?;
    let partition = json!({"partition": ["local://big.txt"], "tools": []});
    let lacked = notice_of(&family, "lacked", partition).await?;
    let sizes = lacked
        .lines()
        .find(|line| line.starts_with("Its brief:"))
        .ok_or("no sizes line")?;
    assert!(
        sizes.contains("1 cut row in it (it hit its size cap)"),
        "{lacked}"
    );
    assert!(
        sizes.ends_with("it pulled 0 bytes of tool results."),
        "{lacked}"
    );
    assert!(
        lacked
            .lines()
            .any(|line| line == "Missing, in its words: \"the caller of sky()\""),
        "{lacked}"
    );
    let long = format!("{{\"line\": 2, \"missing\": \"{}\"}}", "y".repeat(241));
    *script.lock().map_err(|_| "poisoned")? = vec![reply(&long)];
    let clamped = notice_of(&family, "clamped", json!({"tools": []})).await?;
    let missing = clamped
        .lines()
        .find(|line| line.starts_with("Missing,"))
        .ok_or("no missing line")?;
    assert!(
        missing.ends_with(
            "y\"\u{2026} [kept 240 of 241 chars · cap MISSING_CHARS = 240 · read history://clamped]"
        ),
        "the cut row is the host's, outside the reader's quoted words: {clamped}"
    );
    Ok(())
}
