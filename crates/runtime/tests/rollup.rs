//! The cross-session fold, over a root session and a child recorded by the real session writer
//! (scrubbed of text, in `fixtures/rollup`) laid out as `yi` lays them out on disk.

use std::error::Error;
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use yi_runtime::rollup::{SkillUptake, scan};
use yi_types::entry::Entry;

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

const ROOT: &str = include_str!("fixtures/rollup/root_glm_with_child_usage.jsonl");
const CHILD: &str = include_str!("fixtures/rollup/child_bedrock.jsonl");
const POINTED: &str = include_str!("../../tui/tests/fixtures/sessions/01a14278.jsonl");
const CHILD_REPLY: f64 = 0.010216;
/// The root fixture's two replies, summed by hand from its file: 0.0004671 + 0.000159415.
const ROOT_REPLIES: f64 = 0.000626515;

fn put(root: &Path, relative: &str, text: &str) -> std::io::Result<()> {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)
}

/// A root, its child under `children/`, and a legacy `rlm-*/sub-*` child with its own reply id.
fn laid_out(name: &str) -> Result<Scratch, Box<dyn Error>> {
    let dir = Scratch::new(name)?;
    let stem = "--proj--/1787905015970_01a04771-80a2-727b-a35d-9a0bfe11023b";
    put(&dir, &format!("{stem}.jsonl"), ROOT)?;
    put(&dir, &format!("{stem}/children/sub-aa/c.jsonl"), CHILD)?;
    let legacy = CHILD
        .replace("R8jG4wschDCyIUWXZMx1", "legacyReplyId00000000")
        .replace("01a0faa8-5f44", "01a0faa8-aaaa");
    put(&dir, "rlm-2/sub-bb/c.jsonl", &legacy)?;
    Ok(dir)
}

/// Dies when a parent's `child_usage_attributed` records are folded in beside the children's
/// own files (the root fixture holds two worth $0.00022), or a legacy `rlm-*/sub-*` file is missed.
#[test]
fn each_reply_counts_once_across_root_child_and_legacy_files() -> TestResult {
    let dir = laid_out("yi-rollup-layout")?;
    let found = scan(&dir, 0);
    assert_eq!((found.unreadable, found.bad_lines), (0, 0));
    assert_eq!(found.requests.len(), 4);
    let billed: f64 = found.requests.iter().map(|r| r.billed()).sum();
    let want = ROOT_REPLIES + 2.0 * CHILD_REPLY;
    assert!((billed - want).abs() < 1e-9, "{billed} vs {want}");
    assert_eq!(found.requests.iter().filter(|r| r.child).count(), 2);
    let child = found.requests.iter().find(|r| r.child).ok_or("no child")?;
    assert_eq!(child.upstream.as_deref(), Some("Amazon Bedrock"));
    assert_eq!(child.model, "anthropic/claude-opus-5.5");
    Ok(())
}

/// Dies when a copy of a session under a second path doubles its dollars.
#[test]
fn a_reply_copied_into_a_second_file_is_counted_once() -> TestResult {
    let dir = laid_out("yi-rollup-dedupe")?;
    put(&dir, "pr-rounds/x/c.jsonl", CHILD)?;
    assert_eq!(scan(&dir, 0).requests.len(), 4);
    Ok(())
}

/// Dies when `--since` keeps a reply stamped before the window because its file was touched
/// after it: the root file's mtime is now, its replies are from August.
#[test]
fn a_window_keeps_replies_by_their_own_timestamp() -> TestResult {
    let dir = laid_out("yi-rollup-window")?;
    let found = scan(&dir, 1_790_000_000_000);
    assert_eq!(found.requests.len(), 2);
    assert!(found.requests.iter().all(|r| r.child));
    Ok(())
}

#[test]
fn every_tool_usage_record_reaches_the_rollup_inside_its_time_window() -> TestResult {
    use yi_types::message::Usage;
    use yi_types::record::LaneRecord;
    use yi_types::wire::Mutation;

    let dir = laid_out("yi-rollup-tool-usage")?;
    let usage_line =
        |id: &str, cause: &str, at: u64, cost: f64| -> Result<String, Box<dyn Error>> {
            let mut usage = Usage::zero();
            usage.cost.total = serde_json::Number::from_f64(cost).ok_or("invalid fixture cost")?;
            let record = LaneRecord::Usage {
                id: id.to_owned(),
                lane: "main".to_owned(),
                usage,
                cause: cause.to_owned(),
                run_id: None,
                entry_id: None,
                attempt: None,
                stop_reason: None,
                tool_call_id: None,
                details: Some(
                    serde_json::json!({"provider": "openrouter", "model": "search-model"}),
                ),
                seq: 0,
                timestamp: at,
            };
            Ok(serde_json::to_string(&Mutation::Record { record })?)
        };
    let root = format!(
        "{ROOT}\n{}\n{}\n",
        usage_line("search-usage", "tool:web_search", 2_000, 0.0075)?,
        usage_line("other-usage", "tool:other", 1_000, 0.002)?
    );
    put(&dir, "tool-usage.jsonl", &root)?;
    let all = scan(&dir, 0);
    assert!(all.requests.iter().any(|request| {
        request.at_ms == 1_000 && request.provider == "openrouter" && request.billed() == 0.002
    }));
    let recent = scan(&dir, 1_500);
    let search = recent
        .requests
        .iter()
        .find(|request| request.at_ms == 2_000)
        .ok_or("web search usage missing from the window")?;
    assert_eq!(search.model, "search-model");
    assert_eq!(search.billed(), 0.0075);
    assert!(!recent.requests.iter().any(|request| request.at_ms == 1_000));
    Ok(())
}

/// One bad part among good ones: an empty file with no header and a torn assistant line are
/// named, and the rest still count.
#[test]
fn an_unreadable_file_and_a_torn_line_are_counted_not_swallowed() -> TestResult {
    let dir = laid_out("yi-rollup-bad")?;
    put(&dir, "--proj--/empty.jsonl", "")?;
    let torn =
        format!("{CHILD}{{\"kind\":\"entry\",\"message\":{{\"role\":\"assistant\",\"model\":\n");
    put(
        &dir,
        "rlm-3/sub-cc/c.jsonl",
        &torn.replace("R8jG4wschDCyIUWXZMx1", "tornCopy"),
    )?;
    let found = scan(&dir, 0);
    assert_eq!((found.unreadable, found.bad_lines), (1, 1));
    assert_eq!(found.requests.len(), 5);
    Ok(())
}

/// Dies when an out-of-window line is fully parsed before it is dropped: a line stamped before
/// the window and torn past repair counts as a bad line only if the window did not drop it first.
#[test]
fn a_line_before_the_window_is_dropped_without_being_parsed() -> TestResult {
    let dir = Scratch::new("yi-rollup-cheap")?;
    let torn = "{\"kind\":\"entry\",\"message\":{\"role\":\"assistant\",\"model\":,\"seq\":9,\"timestamp\":5}\n";
    put(
        &dir,
        "a.jsonl",
        &format!(
            "{}{torn}",
            CHILD
                .lines()
                .next()
                .map_or_else(String::new, |h| format!("{h}\n"))
        ),
    )?;
    assert_eq!(scan(&dir, 1_000).bad_lines, 0);
    assert_eq!(scan(&dir, 0).bad_lines, 1);
    Ok(())
}

/// `init` in the plan tool's own wire shape, which is how a delegation is written.
fn open_plan(
    engine: &yi_runtime::plan::ops::PlanEngine,
    todos: serde_json::Value,
) -> Result<(), Box<dyn Error>> {
    let args = serde_json::json!({"op": "init", "goal": "report the run", "todos": todos});
    let submission = yi_runtime::plan::authority::Submission {
        args: args.as_object().cloned().unwrap_or_default(),
        request_id: None,
        expected_revision: None,
    };
    yi_runtime::plan::authority::submit(
        engine,
        &yi_runtime::plan::ops::Actor::Owner,
        None,
        submission,
    )
    .map(|_applied| ())
    .map_err(|error| error.to_string().into())
}

/// Dies when the journal is not folded (`spawn_intent` is never mirrored into a session), when an
/// engine, child or user record reads as the owner's, or when a refusal counts as the op it
/// refused. The journal is written by the real engine; the tally below is the ops applied.
#[test]
fn a_plan_journal_folds_by_kind_and_actor_and_a_refusal_is_not_its_op() -> TestResult {
    use yi_runtime::plan::ops::{Actor, Op, OpRequest, PlanEngine};
    use yi_runtime::plan::store::PlanStore;
    use yi_runtime::rollup::{ActorClass, Scan, fold_journals};
    use yi_types::plan::doc::{AgentId, AttemptId, BlockedOn, TodoLabel};
    let dir = Scratch::new("yi-rollup-journal")?;
    let engine = PlanEngine::new(
        PlanStore::open(dir.to_path_buf())?,
        Arc::new(crate::plan_ops::Stub::default()),
    );
    let apply = |actor: Actor, op: Op| {
        engine.apply(OpRequest {
            plan: None,
            actor,
            op,
            request_id: None,
            expected_revision: None,
        })
    };
    let job = TodoLabel::new("write the report")?;
    let delegated = serde_json::json!({
        "label": "write the report",
        "delegation": {"spec": {"role": "worker"}, "accept": {"command": "true"}}
    });
    open_plan(&engine, serde_json::json!([delegated]))?;
    apply(
        Actor::Child(AgentId::new("child-0")?),
        Op::Submit {
            label: job.clone(),
            attempt: AttemptId::FIRST,
            output: "local://out/report.json".parse()?,
        },
    )?;
    apply(
        Actor::Owner,
        Op::Block {
            label: job.clone(),
            on: BlockedOn::User,
            note: "needs a decision".to_owned(),
            ask: None,
        },
    )?;
    let refused = apply(
        Actor::Owner,
        Op::Done {
            label: job.clone(),
            output: None,
        },
    );
    assert!(refused.is_err(), "a blocked todo cannot be done");
    apply(
        Actor::User("user://3".parse()?),
        Op::Unblock {
            label: job.clone(),
            answer: None,
        },
    )?;

    let mut found = Scan::default();
    fold_journals(&mut found, &dir, 0);
    let tally: Vec<_> = found
        .plan_ops
        .iter()
        .map(|(kind, count)| (kind.0.as_str(), kind.1, *count))
        .collect();
    assert_eq!(
        tally,
        [
            ("block", ActorClass::Owner, 1),
            ("done (rejected)", ActorClass::Owner, 1),
            ("init", ActorClass::Owner, 1),
            ("spawn_intent", ActorClass::Engine, 2),
            ("spawn_result", ActorClass::Engine, 2),
            ("start", ActorClass::Engine, 2),
            ("submit", ActorClass::Child, 1),
            ("unblock", ActorClass::Other, 1),
        ]
    );
    assert_eq!(
        (found.journals, found.bad_lines, found.unreadable),
        (1, 0, 0)
    );
    Ok(())
}

/// Dies when `--since` keeps a plan op stamped before the window because its journal was touched
/// after it, or drops one stamped inside. The engine's clock is pinned; the file's mtime is now.
#[test]
fn a_window_keeps_plan_ops_by_their_own_stamp() -> TestResult {
    use yi_runtime::plan::ops::PlanEngine;
    use yi_runtime::plan::store::PlanStore;
    use yi_runtime::rollup::{Scan, fold_journals};
    let dir = Scratch::new("yi-rollup-journal-window")?;
    let store = PlanStore::open(dir.to_path_buf())?.with_clock(Arc::new(|| 5_000));
    open_plan(
        &PlanEngine::new(store, Arc::new(crate::plan_ops::Stub::default())),
        serde_json::json!([{"label": "cut"}]),
    )?;
    for (since, ops, journals) in [(5_000, 1, 1), (5_001, 0, 1), (u64::MAX, 0, 0)] {
        let mut found = Scan::default();
        fold_journals(&mut found, &dir, since);
        assert_eq!(
            (found.plan_ops.values().sum::<u64>(), found.journals),
            (ops, journals),
            "since {since}"
        );
    }
    Ok(())
}

/// Dies when the tally counts an op the engine would refuse: a repeated or over-cap record makes
/// the journal unreadable whole, as plan recovery does, and a torn tail is one bad line.
#[test]
fn a_journal_the_engine_refuses_counts_no_op_and_a_torn_tail_is_one_bad_line() -> TestResult {
    use yi_runtime::journal::RECORD_CAP;
    use yi_runtime::plan::ops::PlanEngine;
    use yi_runtime::plan::store::{JOURNAL_NAME, PlanStore};
    use yi_runtime::rollup::{Scan, fold_journals};
    for (case, ops, bad, unreadable) in [
        ("repeated", 0, 0, 1),
        ("capped", 0, 0, 1),
        ("torn", 1, 1, 0),
    ] {
        let dir = Scratch::new("yi-rollup-journal-damage")?;
        open_plan(
            &PlanEngine::new(
                PlanStore::open(dir.to_path_buf())?,
                Arc::new(crate::plan_ops::Stub::default()),
            ),
            serde_json::json!([{"label": "pad"}]),
        )?;
        let journal = std::fs::read_dir(&*dir)?
            .flatten()
            .map(|entry| entry.path().join(JOURNAL_NAME))
            .find(|path| path.is_file())
            .ok_or("the engine wrote no journal")?;
        let text = std::fs::read_to_string(&journal)?;
        let record = text.lines().next().ok_or("the journal holds no record")?;
        let tail = match case {
            "repeated" => format!("{record}\n"),
            "capped" => format!("{}\n", "x".repeat(RECORD_CAP + 1)),
            _ => record.chars().take(record.len() / 2).collect(),
        };
        std::fs::write(&journal, format!("{text}{tail}"))?;
        let mut found = Scan::default();
        fold_journals(&mut found, &dir, 0);
        let got = (
            found.plan_ops.values().sum::<u64>(),
            found.bad_lines,
            found.unreadable,
        );
        assert_eq!(got, (ops, bad, unreadable), "{case}");
    }
    Ok(())
}

/// Dies when the scan drops a tool's booked usage record, by its line filter or its cause guard.
#[test]
fn a_tool_usage_record_is_one_request_inside_its_window() -> TestResult {
    let dir = Scratch::new("rollup-tool-usage")?;
    let header = ROOT.lines().next().ok_or("empty fixture")?;
    let record = r#"{"kind":"record","type":"usage","id":"u1","lane":"main","usage":{"input":10,"output":5,"cacheRead":0,"cacheWrite":0,"totalTokens":15,"cost":{"input":0.001,"output":0.002,"cacheRead":0,"cacheWrite":0,"total":0.003}},"cause":"tool:read","details":{"provider":"openrouter","model":"deepseek/deepseek-v4-flash"},"seq":3,"timestamp":1790000000500}"#;
    put(
        &dir,
        "--proj--/1787905015970_01a04771-80a2-727b-a35d-9a0bfe11023b.jsonl",
        &format!("{header}\n{record}\n"),
    )?;
    let found = scan(&dir, 1_790_000_000_000);
    assert_eq!(
        (found.bad_lines, found.unreadable, found.requests.len()),
        (0, 0, 1)
    );
    let request = found.requests.first().ok_or("no request")?;
    assert_eq!(request.provider, "openrouter");
    assert_eq!(request.model, "deepseek/deepseek-v4-flash");
    assert!((request.usage.cost.total.as_f64().unwrap_or(0.0) - 0.003).abs() < 1e-12);
    assert!(scan(&dir, 1_790_000_001_000).requests.is_empty());
    Ok(())
}

fn skill_counts(skills: &Value) -> Value {
    json!([skills["skillReads"], skills["pointers"], skills["followed"],])
}

/// Dies when the scan drops a `Relevant:` pointer or the read that followed it: the recorded
/// session reads `yi://skills/debug` one turn after the pointer; the root fixture has neither.
#[test]
fn a_recorded_pointer_and_its_read_count_as_followed_and_a_plain_session_counts_zeros() -> TestResult
{
    let dir = Scratch::new("rollup-skills")?;
    put(&dir, "--proj--/1_pointed.jsonl", POINTED)?;
    let skills = scan(&dir, 0).skills.json();
    assert_eq!(skill_counts(&skills), json!([1, 1, 1]), "{skills}");
    let plain = Scratch::new("rollup-skills-none")?;
    put(&plain, "--proj--/1_plain.jsonl", ROOT)?;
    let skills = scan(&plain, 0).skills.json();
    assert_eq!(skill_counts(&skills), json!([0, 0, 0]), "{skills}");
    Ok(())
}

fn message(value: Value) -> Result<Entry, Box<dyn Error>> {
    Ok(serde_json::from_value(json!({
        "type": "message", "id": "m", "message": value, "parentId": null, "seq": 1,
        "timestamp": 1_790_000_000_000_u64,
    }))?)
}

fn pointer(name: &str) -> Result<Entry, Box<dyn Error>> {
    message(json!({
        "role": "custom", "customType": "reminder", "display": true, "timestamp": 0,
        "content": format!("Relevant: yi://skills/{name} (matched \"{name}\")"),
    }))
}

fn turn(paths: &[&str]) -> Result<Entry, Box<dyn Error>> {
    let calls: Vec<Value> = paths
        .iter()
        .map(|path| json!({"type": "toolCall", "id": "c", "name": "read", "arguments": {"path": path}}))
        .collect();
    message(json!({
        "role": "assistant", "content": calls, "api": "faux", "provider": "faux",
        "model": "faux-1", "stopReason": "toolUse", "timestamp": 0,
        "usage": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 0,
            "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}},
    }))
}
fn fetched(path: &str) -> Result<Entry, Box<dyn Error>> {
    let served_by = if path.starts_with("local://") {
        "workspace-file"
    } else {
        "skill"
    };
    Ok(serde_json::from_value(json!({
        "type": "custom", "id": "f", "customType": "fetch",
        "data": {"url": path, "hash": "deadbeef", "servedBy": served_by},
        "parentId": null, "seq": 1, "timestamp": 1_790_000_000_000_u64,
    }))?)
}

fn session_file(header: &str, entry: Entry) -> Result<String, Box<dyn Error>> {
    let mut line = serde_json::to_value(entry)?;
    line["kind"] = json!("entry");
    line["lane"] = json!("main");
    Ok(format!("{header}\n{line}\n"))
}

/// Dies when an attempted read counts before the resolver served it, or a bare catalog address
/// counts although the resolver refuses it.
#[test]
fn a_skill_read_counts_only_when_its_fetch_record_arrives() -> TestResult {
    let mut uptake = SkillUptake::default();
    uptake.observe(&turn(&["yi://skills", "yi://skills/debug"])?);
    assert_eq!(
        uptake.json(),
        json!({"skillReads": 0, "pointers": 0, "followed": 0, "followWindow": 3})
    );
    uptake.observe(&fetched("yi://skills/debug")?);
    assert_eq!(
        uptake.json(),
        json!({"skillReads": 1, "pointers": 0, "followed": 0, "followWindow": 3})
    );
    Ok(())
}

/// Dies when the follow window is off by one either way, a served skill file does not clear its
/// pointer, or a local `SKILL.md` fetch stops counting: `a` is served on the last turn, `b` late.
#[test]
fn a_read_on_the_windows_last_turn_follows_and_one_past_it_does_not() -> TestResult {
    let mut uptake = SkillUptake::default();
    for name in ["a", "b", "c"] {
        uptake.observe(&pointer(name)?);
    }
    assert_eq!(uptake.json()["followWindow"], 3);
    uptake.observe(&turn(&["crates/a/SKILL.rs"])?);
    uptake.observe(&turn(&[])?);
    uptake.observe(&turn(&["yi://skills/a/references/x.md"])?);
    uptake.observe(&fetched("yi://skills/a/references/x.md")?);
    uptake.observe(&turn(&[
        "/home/me/.claude/skills/b/SKILL.md",
        "yi://skills/c",
    ])?);
    uptake.observe(&fetched("local:///home/me/.claude/skills/b/SKILL.md")?);
    let skills = uptake.json();
    assert_eq!(skill_counts(&skills), json!([2, 3, 1]), "{skills}");
    Ok(())
}

/// Dies when a capped pointer is dropped from the denominator or its later read is not followed.
#[test]
fn every_address_in_a_capped_reminder_counts_and_can_be_followed() -> TestResult {
    let reminder = message(json!({
        "role": "custom", "customType": "reminder", "display": true, "timestamp": 0,
        "content": "Relevant: yi://skills/beta (matched \"E0502\") [+1 past the cap of 2: yi://skills/gamma]",
    }))?;
    let mut uptake = SkillUptake::default();
    uptake.observe(&reminder);
    uptake.observe(&fetched("yi://skills/gamma")?);
    let skills = uptake.json();
    assert_eq!(skill_counts(&skills), json!([1, 2, 1]), "{skills}");
    Ok(())
}

/// Dies when a phrase nobody acted on looks as good as one that was: `weird error` is ignored
/// twice, `cold review` read, and a pointer past the cap, whose phrase no one saw, has no row.
#[test]
fn a_phrase_reports_how_often_its_pointer_was_followed() -> TestResult {
    let pointed = |text: &str| {
        message(json!({
            "role": "custom", "customType": "reminder", "display": true, "timestamp": 0,
            "content": format!("Relevant: {text}"),
        }))
    };
    let mut uptake = SkillUptake::default();
    uptake.observe(&pointed("yi://skills/debug (matched \"weird error\")")?);
    uptake.observe(&pointed(
        "yi://skills/review (matched \"cold review\") [+1 past the cap of 2: yi://skills/gate]",
    )?);
    uptake.observe(&fetched("yi://skills/review")?);
    for _ in 0..4 {
        uptake.observe(&turn(&[])?);
    }
    uptake.observe(&message(json!({
        "role": "custom", "customType": "reminder", "display": true, "timestamp": 1,
        "content": "Relevant: yi://skills/debug (matched \"weird error\")",
    }))?);
    let rows: Vec<_> = (uptake.phrases().iter())
        .map(|row| (row.skill, row.phrase, row.pointers, row.followed))
        .collect();
    assert_eq!(
        rows,
        [
            ("debug", "weird error", 2, 0),
            ("review", "cold review", 1, 1),
        ]
    );
    Ok(())
}

/// Dies when an attempted filesystem read counts before its local fetch record proves it served.
#[test]
fn a_filesystem_skill_read_counts_only_when_its_local_fetch_arrives() -> TestResult {
    let mut uptake = SkillUptake::default();
    uptake.observe(&pointer("debug")?);
    uptake.observe(&turn(&["/home/me/.claude/skills/debug/SKILL.md"])?);
    assert_eq!(skill_counts(&uptake.json()), json!([0, 1, 0]));
    uptake.observe(&fetched("local:///home/me/.claude/skills/debug/SKILL.md")?);
    assert_eq!(skill_counts(&uptake.json()), json!([1, 1, 1]));
    Ok(())
}

/// Dies when one session's pending pointer is followed by the next session's read: the scan
/// starts each file's turn count afresh.
#[test]
fn a_pointer_is_not_followed_by_a_read_in_another_session() -> TestResult {
    let dir = Scratch::new("rollup-skills-two")?;
    let header = ROOT.lines().next().ok_or("empty fixture")?;
    put(
        &dir,
        "--proj--/1_pointed.jsonl",
        &session_file(header, pointer("debug")?)?,
    )?;
    put(
        &dir,
        "--proj--/2_read.jsonl",
        &session_file(header, fetched("yi://skills/debug")?)?,
    )?;
    let skills = scan(&dir, 0).skills.json();
    assert_eq!(skill_counts(&skills), json!([1, 1, 0]), "{skills}");
    Ok(())
}

/// Dies when a fork-seeded copy of a parent's reminder inflates the pointer denominator.
#[test]
fn a_reminder_copied_into_a_fork_counts_once() -> TestResult {
    let dir = Scratch::new("rollup-skills-copied")?;
    let header = ROOT.lines().next().ok_or("empty fixture")?;
    let copied = session_file(header, pointer("debug")?)?;
    put(&dir, "--proj--/1_parent.jsonl", &copied)?;
    put(
        &dir,
        "--proj--/1_parent/children/sub-a/2_child.jsonl",
        &copied,
    )?;
    let skills = scan(&dir, 0).skills.json();
    assert_eq!(skill_counts(&skills), json!([0, 1, 0]), "{skills}");
    Ok(())
}
