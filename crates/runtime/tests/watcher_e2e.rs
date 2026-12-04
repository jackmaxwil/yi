use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use yi_ai::faux::{faux_assistant_message, faux_model, faux_text};
use yi_runtime::goal::Checker;
use yi_runtime::provider::ProviderStream;
use yi_runtime::schedule::watcher::{
    DEFAULT_INTERVAL_MS, MAX_OUTPUT_BYTES, REPEAT_FAILURES_LIMIT, probe_once, render_row,
};
use yi_runtime::schedule::{HeartbeatService, JobStore, Scheduler, clock};
use yi_runtime::session::{AgentSession, SessionConfig};
use yi_runtime::todo::{Op, TodoStore, text, tool::TodoTool};
use yi_tools::{Tool, ToolContext};
use yi_types::message::StopReason;
use yi_types::plan::doc::{BlockedOn, TodoLabel, TodoState};
use yi_types::schedule::{JobStatus, WatcherJob, WatcherSpec, WatcherTrigger};
use yi_types::todo::WATCH_PROGRESS_KEY;

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

fn spec(probe: &str) -> WatcherSpec {
    WatcherSpec {
        probe: probe.to_owned(),
        every_ms: Some(1_000),
        timeout_ms: Some(5_000),
        success: None,
        fail: None,
        fail_probe: None,
        progress: None,
        stall_ms: None,
        extra: serde_json::Map::new(),
    }
}

#[test]
fn watcher_transient_probe_error_retries_without_failing() -> TestResult {
    let dir = Scratch::new("watcher-transient")?;
    let flag = dir.join("state");
    let script = dir.join("probe.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nmode=$(cat {} 2>/dev/null || echo ssh255)\ncase \"$mode\" in\n  ssh255) echo 'ssh: connect to host buildhost port 22: Operation timed out' >&2; exit 255 ;;\n  reset) echo 'Connection reset by peer' >&2; exit 1 ;;\n  done) echo 'scored ok'; exit 0 ;;\nesac\n",
            flag.display()
        ),
    )?;
    let cmd = format!("sh {}", script.display());
    let mut s = spec(&cmd);
    s.fail = Some("exit!=0".to_owned());
    s.stall_ms = Some(1_000);
    let mut job = WatcherJob::new(s, 1_000);
    let checker = Checker::default();

    std::fs::write(&flag, "ssh255")?;
    let r1 = probe_once(&mut job, &dir, &checker, 5_000);
    assert!(
        r1.is_none(),
        "exit 255 must retry, not fail or stall: {r1:?}"
    );
    assert_eq!(job.transient_errors, 1);
    assert!(job.last_error.as_deref().is_some_and(|e| e.contains("255")));

    std::fs::write(&flag, "reset")?;
    let r2 = probe_once(&mut job, &dir, &checker, 10_000);
    assert!(r2.is_none(), "connection reset must retry: {r2:?}");
    assert_eq!(job.transient_errors, 2);

    std::fs::write(&flag, "done")?;
    let wake = probe_once(&mut job, &dir, &checker, 15_000).ok_or("expected success wake")?;
    assert_eq!(wake, WatcherTrigger::Succeeded);
    assert_eq!(job.transient_errors, 2);
    assert_eq!(job.probe_count, 3);
    assert!(
        job.last_output
            .as_deref()
            .unwrap_or_default()
            .contains("scored ok"),
        "{}",
        job.last_output.as_deref().unwrap_or_default()
    );
    Ok(())
}

#[test]
fn watcher_success_trigger_exit_file_regex_json() -> TestResult {
    let dir = Scratch::new("watcher-success")?;
    let checker = Checker::default();

    let marker = dir.join("run.scored");
    let mut s_file = spec("true");
    s_file.success = Some("file:run.scored".to_owned());
    let mut j_file = WatcherJob::new(s_file, 1_000);
    assert!(probe_once(&mut j_file, &dir, &checker, 2_000).is_none());
    std::fs::write(&marker, "ok")?;
    let wake = probe_once(&mut j_file, &dir, &checker, 3_000).ok_or("file marker should fire")?;
    assert_eq!(wake, WatcherTrigger::Succeeded);

    let mut s_regex = spec("printf 'epoch=20 status=SCORED\\n'");
    s_regex.success = Some("regex:status=SCORED".to_owned());
    let mut j_regex = WatcherJob::new(s_regex, 1_000);
    let wake = probe_once(&mut j_regex, &dir, &checker, 2_000).ok_or("regex should fire")?;
    assert_eq!(wake, WatcherTrigger::Succeeded);

    let mut s_json = spec("printf '{\"job\":{\"state\":\"completed\"}}\\n'");
    s_json.success = Some("json:job.state=completed".to_owned());
    let mut j_json = WatcherJob::new(s_json, 1_000);
    let wake = probe_once(&mut j_json, &dir, &checker, 2_000).ok_or("json should fire")?;
    assert_eq!(wake, WatcherTrigger::Succeeded);
    Ok(())
}

#[test]
fn watcher_fail_pattern_wins_over_transient_phrase_in_log() -> TestResult {
    let dir = Scratch::new("watcher-fail-over-transient")?;
    let mut s = spec("printf 'old: connection reset by peer\\nFATAL: loss is nan\\n'; exit 1");
    s.fail = Some("regex:FATAL".to_owned());
    let mut job = WatcherJob::new(s, 1_000);
    let wake = probe_once(&mut job, &dir, &Checker::default(), 2_000)
        .ok_or("fail pattern should fire despite a transient phrase")?;
    assert_eq!(wake, WatcherTrigger::Failed);
    Ok(())
}

#[test]
fn watcher_failure_trigger_fail_probe_and_pattern() -> TestResult {
    let dir = Scratch::new("watcher-failure")?;
    let checker = Checker::default();

    let mut s_pat = spec("printf 'CUDA out of memory\\n'; exit 1");
    s_pat.fail = Some("regex:CUDA out of memory".to_owned());
    let mut j_pat = WatcherJob::new(s_pat, 1_000);
    let wake = probe_once(&mut j_pat, &dir, &checker, 2_000).ok_or("fail pattern should fire")?;
    assert_eq!(wake, WatcherTrigger::Failed);
    assert!(
        j_pat
            .trigger_reason
            .as_deref()
            .unwrap_or_default()
            .contains("CUDA out of memory"),
        "{}",
        j_pat.trigger_reason.as_deref().unwrap_or_default()
    );

    let dead = dir.join("dead");
    let mut s_fp = spec("exit 1");
    s_fp.fail_probe = Some(format!(
        "test -f {} && echo 'pid 4242 died'",
        dead.display()
    ));
    let mut j_fp = WatcherJob::new(s_fp, 1_000);
    assert!(probe_once(&mut j_fp, &dir, &checker, 2_000).is_none());
    std::fs::write(&dead, "1")?;
    let wake = probe_once(&mut j_fp, &dir, &checker, 3_000).ok_or("fail_probe should fire")?;
    assert_eq!(wake, WatcherTrigger::Failed);
    assert!(
        j_fp.last_output
            .as_deref()
            .unwrap_or_default()
            .contains("pid 4242 died"),
        "{}",
        j_fp.last_output.as_deref().unwrap_or_default()
    );
    Ok(())
}

#[test]
fn watcher_stall_trigger_fires_when_progress_stops_changing() -> TestResult {
    let dir = Scratch::new("watcher-stall")?;
    let prog_file = dir.join("progress.txt");
    std::fs::write(&prog_file, "pretrain 1000/20000, GPU 99%\n")?;
    let mut s = spec("exit 1");
    s.progress = Some(format!("cat {}", prog_file.display()));
    s.stall_ms = Some(60_000);
    let mut job = WatcherJob::new(s, 10_000);
    let checker = Checker::default();

    assert!(probe_once(&mut job, &dir, &checker, 20_000).is_none());
    assert_eq!(
        job.last_progress.as_deref(),
        Some("pretrain 1000/20000, GPU 99%")
    );
    assert_eq!(job.last_progress_at, Some(20_000));

    std::fs::write(&prog_file, "pretrain 2000/20000, GPU 99%\n")?;
    assert!(probe_once(&mut job, &dir, &checker, 70_000).is_none());
    assert_eq!(
        job.last_progress.as_deref(),
        Some("pretrain 2000/20000, GPU 99%")
    );
    assert_eq!(job.last_progress_at, Some(70_000));

    assert!(probe_once(&mut job, &dir, &checker, 120_000).is_none());

    let wake = probe_once(&mut job, &dir, &checker, 130_000).ok_or("stall should fire at +60s")?;
    assert_eq!(wake, WatcherTrigger::Stalled);
    assert!(
        job.trigger_reason
            .as_deref()
            .unwrap_or_default()
            .contains("pretrain 2000/20000, GPU 99%"),
        "{}",
        job.trigger_reason.as_deref().unwrap_or_default()
    );
    Ok(())
}

/// Dies with a watcher's history gone and its wake hidden: one that fired after hours of probing
/// kept only the last thing it saw, and showed nothing on the screen when it woke the session.
#[test]
fn a_watcher_keeps_when_what_it_saw_changed_and_its_wake_is_shown() -> TestResult {
    let dir = Scratch::new("watcher-changes")?;
    let (seen, done) = (dir.join("seen"), dir.join("done"));
    let probe = format!("cat '{}'; test -f '{}'", seen.display(), done.display());
    let checker = Checker::default();
    let look = |job: &mut WatcherJob, saw: &str, at: u64| {
        std::fs::write(&seen, format!("{saw}\n")).map(|()| probe_once(job, &dir, &checker, at))
    };
    let kept = |job: &WatcherJob| -> Vec<(u64, String)> {
        let changes = job.changes.iter();
        changes
            .map(|change| (change.at, change.saw.clone()))
            .collect()
    };
    let mut job = WatcherJob::new(spec(&probe), 0);
    assert_eq!(
        look(&mut job, "pending  gate (lint) · gate (test)", 1_000)?,
        None
    );
    assert_eq!(
        look(&mut job, "pending  gate (lint) · gate (test)", 60_000)?,
        None
    );
    assert_eq!(look(&mut job, "pending  gate (test)", 150_000)?, None);
    assert_eq!(
        kept(&job),
        [
            (1_000, "pending  gate (lint) · gate (test)".to_owned()),
            (150_000, "pending  gate (test)".to_owned()),
        ]
    );
    // The list is capped: at the cap every change is kept, one past it the oldest goes.
    let mut job = WatcherJob::new(spec(&probe), 0);
    for at in 1..=32 {
        look(&mut job, &format!("step {at}"), at)?;
    }
    assert_eq!((job.changes.len(), job.changed), (32, 32));
    look(&mut job, "step 33", 33)?;
    assert_eq!((job.changes.len(), job.changed), (32, 33));
    assert_eq!(kept(&job).first(), Some(&(2, "step 2".to_owned())));

    let todos = TodoStore::new(Arc::new(|| None), "agent");
    let list = "- [ ] ship".to_owned();
    todos.apply(Op::Set { list }, None)?;
    todos.apply(
        Op::Block {
            label: TodoLabel::new("ship")?,
            on: BlockedOn::Watch(Box::new(spec("echo green"))),
            note: "checks".to_owned(),
            ask: None,
        },
        None,
    )?;
    let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
    let service = HeartbeatService::new(Arc::clone(&store), dir.to_string_lossy().into_owned());
    service.bind_session("sess-shown".to_owned());
    service.watch(&todos.list());
    let armed = store
        .snapshot()
        .jobs
        .into_iter()
        .find(|j| j.watcher.is_some());
    let armed = armed.ok_or("watcher job not armed")?;
    let fired = clock::fire_with_hooks(&todos, &armed, &yi_runtime::schedule::Firing::at(0), None)?;
    let wake = clock::wake_message(&armed, &fired, 0).ok_or("no wake")?;
    let yi_types::message::AgentMessage::Custom {
        display, details, ..
    } = wake
    else {
        return Err("the wake is not a custom message".into());
    };
    let details = details.ok_or("the wake carries no record")?;
    assert!(display, "a watcher's wake is shown");
    assert_eq!(details["watcher"]["triggered"], "succeeded", "{details}");
    assert_eq!(details["watcher"]["probeCount"], 1, "{details}");
    assert_eq!(details["watcher"]["lastOutput"], "green", "{details}");
    assert_eq!(details["createdAt"], armed.created_at, "{details}");
    Ok(())
}

#[test]
fn watcher_live_progress_updates_todo_without_waking() -> TestResult {
    let dir = Scratch::new("watcher-progress")?;
    let prog_file = dir.join("prog");
    std::fs::write(&prog_file, "pretrain 8000/20000, GPU 99%\n")?;

    let todos = TodoStore::new(Arc::new(|| None), "agent");
    todos.apply(
        Op::Set {
            list: "- [ ] train model".to_owned(),
        },
        None,
    )?;
    let mut s = spec("exit 1");
    s.progress = Some(format!("cat {}", prog_file.display()));
    todos.apply(
        Op::Block {
            label: TodoLabel::new("train model")?,
            on: BlockedOn::Watch(Box::new(s.clone())),
            note: "remote GPU job".to_owned(),
            ask: None,
        },
        None,
    )?;

    let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
    let service = HeartbeatService::new(Arc::clone(&store), dir.to_string_lossy().into_owned());
    service.bind_session("sess-prog".to_owned());
    service.watch(&todos.list());

    let job = store
        .snapshot()
        .jobs
        .into_iter()
        .find(|j| j.watcher.is_some())
        .ok_or("watcher job not armed")?;
    let fired = clock::fire_with_hooks(&todos, &job, &yi_runtime::schedule::Firing::at(0), None)?;
    assert_eq!(fired, clock::Fired::Idle);
    assert!(clock::wake_message(&job, &fired, 0).is_none());

    let list = todos.list();
    let item = list.items().next().ok_or("missing todo")?;
    assert!(matches!(item.state, TodoState::Blocked { .. }));
    assert_eq!(
        item.extra.get(WATCH_PROGRESS_KEY).and_then(|v| v.as_str()),
        Some("pretrain 8000/20000, GPU 99%")
    );
    let rendered = text::suffix(item);
    assert!(
        rendered.contains("watching: pretrain 8000/20000, GPU 99%"),
        "{rendered}"
    );
    Ok(())
}

#[tokio::test]
async fn watcher_wakes_idle_session_with_evidence() -> TestResult {
    let dir = Scratch::new("watcher-wake")?;
    let marker = dir.join("done.scored");

    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![faux_assistant_message(
        vec![faux_text("Continuing after watcher woke me.")],
        StopReason::Stop,
    )]);
    let session = AgentSession::new(
        SessionConfig {
            system_prompt: String::new(),
            model: faux_model(),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        },
        provider,
    );

    let todos = TodoStore::new(Arc::new(|| None), "agent");
    session.set_todos(Arc::clone(&todos));
    let tool = TodoTool::new(Arc::clone(&todos));
    let ctx = ToolContext::new(dir.to_path_buf());

    let init_out = tool.execute(
        json!({"op": "set", "list": "- [ ] score pipeline"})
            .as_object()
            .cloned()
            .unwrap_or_default(),
        &ctx,
    );
    assert!(!init_out.is_error, "{init_out:?}");

    let block_out = tool.execute(
        json!({
            "op": "block",
            "id": "t1",
            "note": "wait for scoring marker",
            "watch": {
                "probe": format!("test -f {} && echo 'score=0.942'", marker.display()),
                "every": "1s"
            }
        })
        .as_object()
        .cloned()
        .unwrap_or_default(),
        &ctx,
    );
    assert!(!block_out.is_error, "{block_out:?}");

    let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
    let deliver = session.heartbeat_deliverer();
    let scheduler = Scheduler::start(Arc::clone(&store), deliver, || {
        format!("d-{}", yi_session::now_ms())
    });
    let service = Arc::new(HeartbeatService::new(
        Arc::clone(&store),
        dir.to_string_lossy().into_owned(),
    ));
    service.bind_session("sess-wake".to_owned());
    session.set_schedule(Arc::clone(&service));
    service.watch(&todos.list());
    std::fs::write(&marker, "ok")?;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let msgs = format!("{:?}", session.messages());
        if msgs.contains("<watcher ")
            && msgs.contains("trigger=succeeded")
            && msgs.contains("score=0.942")
            && msgs.contains("Continuing after watcher woke me.")
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "session did not wake with watcher evidence: {msgs}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let item = todos.list().items().next().cloned().ok_or("missing todo")?;
    assert!(
        !matches!(item.state, TodoState::Blocked { .. }),
        "todo should be unblocked: {:?}",
        item.state
    );
    let stored = store
        .snapshot()
        .jobs
        .into_iter()
        .find(|j| j.watcher.is_some())
        .ok_or("missing job")?;
    assert_eq!(stored.status, JobStatus::Completed);
    scheduler.stop();
    Ok(())
}

#[test]
fn watcher_slash_watch_list_show_check_cancel() -> TestResult {
    let dir = Scratch::new("watcher-slash")?;
    let provider = Arc::new(ProviderStream::new(None));
    let session = AgentSession::new(
        SessionConfig {
            system_prompt: String::new(),
            model: faux_model(),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        },
        provider,
    );
    let todos = TodoStore::new(Arc::new(|| None), "agent");
    session.set_todos(Arc::clone(&todos));
    todos.apply(
        Op::Set {
            list: "- [ ] remote eval".to_owned(),
        },
        None,
    )?;
    let mut s = spec("echo 'step 42/100'; exit 1");
    s.every_ms = Some(60_000);
    todos.apply(
        Op::Block {
            label: TodoLabel::new("remote eval")?,
            on: BlockedOn::Watch(Box::new(s)),
            note: "remote eval".to_owned(),
            ask: None,
        },
        None,
    )?;

    let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
    let service = Arc::new(HeartbeatService::new(
        Arc::clone(&store),
        dir.to_string_lossy().into_owned(),
    ));
    service.bind_session("sess-slash".to_owned());
    session.set_schedule(Arc::clone(&service));
    service.watch(&todos.list());

    let listed = yi_runtime::slash::run(&session, "watch", "").ok_or("watch verb missing")?;
    assert!(
        listed.contains("watch-") && listed.contains("remote eval"),
        "{listed}"
    );

    let id = store
        .snapshot()
        .jobs
        .into_iter()
        .find(|j| j.watcher.is_some())
        .map(|j| j.id)
        .ok_or("missing watcher id")?;

    let checked = yi_runtime::slash::run(&session, "watch", &format!("check {id}"))
        .ok_or("watch check missing")?;
    assert!(checked.contains("step 42/100"), "{checked}");

    let shown = yi_runtime::slash::run(&session, "watch", &format!("show {id}"))
        .ok_or("watch show missing")?;
    assert!(shown.contains("probe: echo 'step 42/100'"), "{shown}");
    assert!(shown.contains("step 42/100"), "{shown}");

    let cancelled = yi_runtime::slash::run(&session, "watch", &format!("cancel {id}"))
        .ok_or("watch cancel missing")?;
    assert!(cancelled.contains("Cancelled watcher"), "{cancelled}");

    let job = store
        .snapshot()
        .jobs
        .into_iter()
        .find(|j| j.id == id)
        .ok_or("missing job")?;
    assert_eq!(job.status, JobStatus::Cancelled);
    Ok(())
}

#[test]
fn watcher_bounded_output_carries_loud_cap() -> TestResult {
    let dir = Scratch::new("watcher-cap")?;
    let big = "x".repeat(MAX_OUTPUT_BYTES + 2048);
    let log = dir.join("big.log");
    std::fs::write(&log, &big)?;
    let mut job = WatcherJob::new(spec(&format!("cat {}", log.display())), 1_000);
    let checker = Checker::default();
    probe_once(&mut job, &dir, &checker, 2_000).ok_or("expected wake")?;
    assert!(
        job.last_output.as_deref().unwrap_or_default().len() <= MAX_OUTPUT_BYTES,
        "{}",
        job.last_output.as_deref().unwrap_or_default().len()
    );
    assert!(
        job.last_output
            .as_deref()
            .unwrap_or_default()
            .contains("MAX_OUTPUT_BYTES")
            && job
                .last_output
                .as_deref()
                .unwrap_or_default()
                .contains("[…"),
        "expected loud cap notice: {}",
        job.last_output.as_deref().unwrap_or_default()
    );
    Ok(())
}

async fn host_call(
    host: &yi_runtime::HostRegistry,
    request_type: &str,
    payload: serde_json::Value,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    use yi_kernel::client::HostHandlers;
    let map = payload.as_object().cloned().unwrap_or_default();
    host.dispatch(request_type, map)
        .ok_or_else(|| format!("missing handler {request_type}"))?
        .await
}

#[tokio::test]
async fn watcher_kernel_host_verbs_create_list_show_check_cancel() -> TestResult {
    let dir = Scratch::new("watcher-kernel")?;
    let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
    let service = Arc::new(HeartbeatService::new(
        Arc::clone(&store),
        dir.to_string_lossy().into_owned(),
    ));
    service.bind_session("sess-py".to_owned());
    let mut registry = yi_runtime::HostRegistry::default();
    service.register(&mut registry);

    let created = host_call(
        &registry,
        "rlm_watch.create",
        json!({
            "probe": "echo 'step 50/100'; exit 1",
            "everyMs": 60_000,
            "stallMs": 1_800_000,
            "todo": "train model"
        }),
    )
    .await?;
    let id = created["watcher"]["id"]
        .as_str()
        .ok_or("missing watcher id")?
        .to_owned();
    assert!(id.starts_with("watch-"), "{id}");

    let listed = host_call(&registry, "rlm_watch.list", json!({})).await?;
    assert_eq!(listed["watchers"].as_array().map(Vec::len), Some(1));

    let checked = host_call(&registry, "rlm_watch.check", json!({"id": id})).await?;
    assert!(
        checked["summary"]
            .as_str()
            .is_some_and(|s| s.contains("step 50/100")),
        "{checked:?}"
    );
    assert_eq!(
        checked["watcher"]["watcher"]["lastProgress"].as_str(),
        Some("step 50/100")
    );

    let shown = host_call(&registry, "rlm_watch.show", json!({"id": id})).await?;
    assert_eq!(shown["watcher"]["id"].as_str(), Some(id.as_str()));

    let cancelled = host_call(&registry, "rlm_watch.cancel", json!({"id": id})).await?;
    assert_eq!(cancelled["cancelled"].as_bool(), Some(true));

    let after = host_call(&registry, "rlm_watch.show", json!({"id": id})).await?;
    assert_eq!(after["watcher"]["status"].as_str(), Some("cancelled"));
    Ok(())
}

#[tokio::test]
async fn watcher_kernel_create_parses_duration_strings() -> TestResult {
    let dir = Scratch::new("watcher-durations")?;
    let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
    let service = Arc::new(HeartbeatService::new(
        Arc::clone(&store),
        dir.to_string_lossy().into_owned(),
    ));
    service.bind_session("sess-dur".to_owned());
    let mut registry = yi_runtime::HostRegistry::default();
    service.register(&mut registry);
    host_call(
        &registry,
        "rlm_watch.create",
        json!({"probe": "true", "every": "2m", "stall": "30m", "timeout": "1.5m"}),
    )
    .await?;
    let stored = store
        .snapshot()
        .jobs
        .into_iter()
        .find_map(|job| job.watcher)
        .ok_or("missing watcher")?;
    assert_eq!(stored.spec.every_ms, Some(120_000));
    assert_eq!(stored.spec.stall_ms, Some(1_800_000));
    assert_eq!(stored.spec.timeout_ms, Some(90_000));
    Ok(())
}

#[test]
fn watcher_cancelled_wait_stays_cancelled_until_reblocked_on_a_new_watch() -> TestResult {
    let dir = Scratch::new("watcher-rearm")?;
    let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
    let service = HeartbeatService::new(Arc::clone(&store), dir.to_string_lossy().into_owned());
    service.bind_session("sess-rearm".to_owned());
    let label = TodoLabel::new("remote eval")?;
    let wait = |probe: &str| (None, label.clone(), BlockedOn::Watch(Box::new(spec(probe))));
    let watchers = || {
        store
            .snapshot()
            .jobs
            .into_iter()
            .filter(|job| job.watcher.is_some())
            .collect::<Vec<_>>()
    };
    service.arm(&[wait("echo one")]);
    let id = watchers()
        .first()
        .map(|job| job.id.clone())
        .ok_or("not armed")?;
    service.cancel_watcher(&id, 1)?;
    service.arm(&[wait("echo one")]);
    assert_eq!(watchers().len(), 1, "a cancelled watch re-armed on bind");
    service.arm(&[wait("echo two")]);
    let active = watchers()
        .into_iter()
        .filter(|job| job.status == JobStatus::Active)
        .count();
    assert_eq!(
        active, 1,
        "a new watch on the re-blocked todo was not armed"
    );
    Ok(())
}

fn slow(probe: &str) -> WatcherSpec {
    WatcherSpec {
        every_ms: Some(DEFAULT_INTERVAL_MS),
        ..spec(probe)
    }
}

/// Dies with a watch on a file that never exists polling to its limit: 20 probes each printed
/// `No such file or directory`, read as "not met yet", and the session was never woken.
#[test]
fn a_probe_failing_the_same_way_every_time_ends_the_watch_with_its_error() -> TestResult {
    let dir = Scratch::new("watcher-repeat")?;
    let checker = Checker::default();
    let probe = "grep -q '^exit=' /nonexistent/yi-watch.log";
    let mut fast = WatcherJob::new(spec(probe), 1_000);
    for round in 0..=REPEAT_FAILURES_LIMIT {
        let woke = probe_once(&mut fast, &dir, &checker, 1_000 * (round + 2));
        assert!(woke.is_none(), "a 1 s watch ended {round} s in: {woke:?}");
    }
    let mut job = WatcherJob::new(slow(probe), 1_000);
    for round in 1..REPEAT_FAILURES_LIMIT {
        let woke = probe_once(&mut job, &dir, &checker, 1_000 * (round + 1));
        assert!(
            woke.is_none(),
            "probe {round} ended the watch early: {woke:?}"
        );
    }
    let woke = probe_once(&mut job, &dir, &checker, 60_000);
    assert_eq!(woke, Some(WatcherTrigger::Failed));
    let reason = job.trigger_reason.as_deref().unwrap_or_default();
    assert!(
        reason.contains("exited 2") && reason.contains("in a row"),
        "{reason}"
    );
    let output = job.last_output.as_deref().unwrap_or_default();
    assert!(output.contains("No such file or directory"), "{output}");
    Ok(())
}

/// A probe that prints progress on stdout while it exits non-zero is a watch still working,
/// and a probe that fails differently each time is not one failing the same way.
#[test]
fn a_probe_with_output_or_changing_errors_keeps_watching() -> TestResult {
    let dir = Scratch::new("watcher-repeat-ok")?;
    let checker = Checker::default();
    let mut working = WatcherJob::new(slow("echo 'step 5/100'; echo noise >&2; exit 1"), 1_000);
    for round in 0..=REPEAT_FAILURES_LIMIT {
        let woke = probe_once(&mut working, &dir, &checker, 1_000 * (round + 2));
        assert!(
            woke.is_none(),
            "a probe with output ended the watch: {woke:?}"
        );
    }
    let mut changing = WatcherJob::new(slow("echo \"fail $(date +%N)$RANDOM\" >&2; exit 3"), 1_000);
    for round in 0..=REPEAT_FAILURES_LIMIT {
        let woke = probe_once(&mut changing, &dir, &checker, 1_000 * (round + 2));
        assert!(woke.is_none(), "different errors ended the watch: {woke:?}");
    }
    Ok(())
}

/// Dies with a watcher armed during a turn showing "last probe: pending" for as long as the
/// turn runs: nothing said its ticks were held back, so it looked dead.
#[tokio::test]
async fn a_watcher_whose_ticks_are_held_says_so_in_its_row() -> TestResult {
    let dir = Scratch::new("watcher-held")?;
    let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
    let service = Arc::new(HeartbeatService::new(
        Arc::clone(&store),
        dir.to_string_lossy().into_owned(),
    ));
    service.bind_session("sess-held".to_owned());
    let mut registry = yi_runtime::HostRegistry::default();
    service.register(&mut registry);
    host_call(
        &registry,
        "rlm_watch.create",
        json!({"probe": "true", "every": "1m"}),
    )
    .await?;
    store.mutate(|state| {
        if let Some(job) = state.jobs.first_mut() {
            job.last_skipped_at = Some(2_000);
        }
    });
    let job = store
        .snapshot()
        .jobs
        .into_iter()
        .next()
        .ok_or("no watcher stored")?;
    let row = render_row(&job, 3_000);
    assert!(row.contains("ticks skipped since its last probe"), "{row}");
    Ok(())
}

/// A silent non-zero probe, `test -f` on a file not there yet, is the ordinary shape of a
/// wait still waiting, and no count of it ends the watch.
#[test]
fn a_silent_probe_failing_every_time_keeps_watching() -> TestResult {
    let dir = Scratch::new("watcher-silent")?;
    let checker = Checker::default();
    let mut job = WatcherJob::new(slow("test -f /nonexistent/yi-watch.flag"), 1_000);
    for round in 0..=REPEAT_FAILURES_LIMIT {
        let woke = probe_once(&mut job, &dir, &checker, 60_000 * (round + 2));
        assert!(
            woke.is_none(),
            "probe {round} ended a silent watch: {woke:?}"
        );
    }
    Ok(())
}
