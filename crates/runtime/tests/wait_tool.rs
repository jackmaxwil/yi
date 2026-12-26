//! The `wait` tool against real jobs, real probes and the real scheduler.
use std::error::Error;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yi_ai::faux::{faux_assistant_message, faux_model, faux_text};
use yi_runtime::goal::Checker;
use yi_runtime::provider::ProviderStream;
use yi_runtime::schedule::watcher::probe_once;
use yi_runtime::schedule::{Firing, HeartbeatService, JobStore, Scheduler, clock};
use yi_runtime::session::{AgentSession, SessionConfig};
use yi_runtime::todo::TodoStore;
use yi_runtime::wait::WaitTool;
use yi_tools::{Run, Tool, ToolContext, ToolOutput, run_or_background};
use yi_types::message::{AgentMessage, Content, StopReason};
use yi_types::schedule::{JobStatus, ScheduleKind, WatcherJob, WatcherSpec, WatcherTrigger};

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

fn call(tool: &WaitTool, context: &ToolContext, args: Value) -> ToolOutput {
    tool.execute(args.as_object().cloned().unwrap_or_default(), context)
}

fn said(output: &ToolOutput) -> String {
    let texts = output
        .result
        .content
        .iter()
        .filter_map(|block| match block {
            Content::Text { text, .. } => Some(text.as_str()),
            _ => None,
        });
    texts.collect::<Vec<_>>().join("\n")
}

fn job(context: &ToolContext, command: &str) -> Result<u64, Box<dyn Error>> {
    let (after, limit) = (Duration::from_millis(100), Duration::from_secs(30));
    match run_or_background(command, context, Some(after), limit, None, None)? {
        Run::Backgrounded(id) => Ok(id.0),
        _ => Err("the command did not become a job".into()),
    }
}

fn owned(dir: &Scratch) -> ToolContext {
    let mut context = ToolContext::new(dir.to_path_buf());
    context.job_owner = Some(yi_tools::jobs::JobOwner::mint());
    context
}

/// Dies with a wait on a job that holds the turn: the model spent a request and up to 300 s on
/// every job, and 12 of 81 jobs needed a second wait.
#[test]
fn a_wait_on_a_job_ends_the_turn_and_a_hold_keeps_it_open() -> TestResult {
    let dir = Scratch::new("wait-job")?;
    let (context, tool) = (owned(&dir), WaitTool::new(None, Checker::default()));
    let id = job(&context, "sleep 1; echo done")?;
    let ended = call(&tool, &context, json!({ "on": "job" }));
    let details = &ended.result.details;
    assert_eq!(ended.result.terminate, Some(true), "{ended:?}");
    assert_eq!(
        (&details["job"], &details["running"]),
        (&json!(id), &json!(true))
    );
    assert!(said(&ended).contains("[End the turn: the job's result starts your next one.]"));
    let held = call(
        &tool,
        &context,
        json!({ "on": format!("job://{id}"), "hold": 5 }),
    );
    assert_eq!(held.result.terminate, None, "{held:?}");
    assert_eq!(held.result.details["exitCode"], 0, "{held:?}");
    assert!(said(&held).contains("done"), "{held:?}");

    // A run that exits when idle holds: nothing could wake it.
    let (context, tool) = (owned(&dir), tool.holds(true));
    job(&context, "sleep 1; echo over")?;
    let held = call(&tool, &context, json!({ "on": "job" }));
    assert_eq!(held.result.terminate, None, "{held:?}");
    assert!(said(&held).contains("over"), "{held:?}");

    let none = call(&tool, &owned(&dir), json!({ "on": "job" }));
    assert!(none.is_error && none.result.terminate.is_none(), "{none:?}");
    Ok(())
}

/// Dies with a wait, or a command, running behind a failed one: `wait` on a job is read-kind, and
/// would hold the turn on the job of an earlier command.
#[test]
fn only_a_plain_look_runs_behind_a_failed_command() -> TestResult {
    let dir = Scratch::new("looks")?;
    let mut tools: Vec<Arc<dyn Tool>> = yi_tools::builtin_tools();
    tools.push(Arc::new(WaitTool::new(None, Checker::default())));
    let mut looks = Vec::new();
    for tool in tools {
        let name = tool.name().to_owned();
        let adapter =
            yi_runtime::tools::ToolAdapter::new(tool, dir.to_path_buf(), Arc::new(|| false), None);
        let args = json!({ "on": "job", "command": "ls", "path": "a.txt" });
        let args = args.as_object().cloned().unwrap_or_default();
        if yi_loop::AgentTool::runs_after_failure(&adapter, &args) {
            looks.push(name);
        }
    }
    looks.sort();
    assert_eq!(looks, ["get_context", "grep", "read"]);
    Ok(())
}

/// Dies with a held probe that outlives what it waits for or never gives up: the hand-written
/// poll loop this replaces was killed at the shell's limit 9 times in 81 jobs.
#[test]
fn a_held_probe_returns_when_it_is_met_at_its_limit_or_when_the_hold_ends() -> TestResult {
    let dir = Scratch::new("wait-probe")?;
    let (context, tool) = (owned(&dir), WaitTool::new(None, Checker::default()));
    let marker = dir.join("green");
    let late = marker.clone();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1_200));
        std::fs::write(late, "ok")
    });
    let on = format!(
        "exec://test -f '{}' && echo ready?every=1s",
        marker.display()
    );
    let met = call(&tool, &context, json!({ "on": on, "hold": 10 }));
    writer.join().map_err(|_| "the writer thread panicked")??;
    let watch = &met.result.details["watcher"];
    assert_eq!(watch["triggered"], "succeeded", "{met:?}");
    assert!(watch["probeCount"].as_u64() >= Some(2), "{met:?}");
    assert!(said(&met).starts_with("[met: "), "{met:?}");
    assert!(said(&met).contains("ready"), "{met:?}");

    let file = call(
        &tool,
        &context,
        json!({ "on": format!("file://{}", marker.display()), "hold": 5 }),
    );
    assert_eq!(
        file.result.details["watcher"]["triggered"], "succeeded",
        "{file:?}"
    );

    // `until` decides: a probe that exits 0 is not met until its output matches.
    let on = format!("exec://cat '{}'; echo checked?every=1s", marker.display());
    let unmet = json!({ "on": on, "until": "regex:^never$", "for": "1s", "hold": 5 });
    let unmet = call(&tool, &context, unmet);
    assert_eq!(
        unmet.result.details["watcher"]["triggered"], "timed_out",
        "{unmet:?}"
    );
    let matched = call(
        &tool,
        &context,
        json!({ "on": on, "until": "regex:^ok", "hold": 5 }),
    );
    assert_eq!(
        matched.result.details["watcher"]["triggered"], "succeeded",
        "{matched:?}"
    );

    // With no scheduler a wait cannot end the turn, and says what to pass instead.
    let adrift = call(&tool, &context, json!({ "on": "exec://true" }));
    assert!(
        adrift.is_error && said(&adrift).contains("pass hold=<seconds>"),
        "{adrift:?}"
    );
    let held = call(&tool, &context, json!({ "on": "exec://true", "hold": 1 }));
    assert_eq!(
        held.result.details["watcher"]["triggered"], "succeeded",
        "{held:?}"
    );

    // A path the shell would split or end a quote on is still one path.
    let odd = dir.join("it's here");
    std::fs::write(&odd, "")?;
    let quoted = call(
        &tool,
        &context,
        json!({ "on": format!("file://{}", odd.display()), "hold": 5 }),
    );
    assert_eq!(
        quoted.result.details["watcher"]["triggered"], "succeeded",
        "{quoted:?}"
    );
    let absent = format!("file://{}", dir.join("it's not").display());
    let absent = call(
        &tool,
        &context,
        json!({ "on": absent, "for": "1s", "hold": 5 }),
    );
    assert_eq!(
        absent.result.details["watcher"]["triggered"], "timed_out",
        "{absent:?}"
    );

    // An interrupt ends a hold at once, and says the wait is not met.
    let mut stopped = owned(&dir);
    stopped.cancelled = Arc::new(|| true);
    let began = Instant::now();
    let cut = call(
        &tool,
        &stopped,
        json!({ "on": "exec://false?every=1s", "hold": 300 }),
    );
    assert_eq!(cut.result.details["waiting"], true, "{cut:?}");
    assert!(
        began.elapsed() < Duration::from_secs(3),
        "{:?}",
        began.elapsed()
    );

    let began = Instant::now();
    let never = json!({ "on": "exec://false?every=1s", "for": "2s", "hold": 10 });
    let out = call(&tool, &context, never);
    assert_eq!(
        out.result.details["watcher"]["triggered"], "timed_out",
        "{out:?}"
    );
    assert!(
        said(&out).starts_with("[ran out: not met within 2s"),
        "{out:?}"
    );
    assert!(
        began.elapsed() < Duration::from_secs(6),
        "{:?}",
        began.elapsed()
    );

    let began = Instant::now();
    let still = call(
        &tool,
        &context,
        json!({ "on": "exec://false?every=1s", "hold": 5 }),
    );
    assert_eq!(still.result.details["waiting"], true, "{still:?}");
    assert!(said(&still).starts_with("[not met yet"), "{still:?}");
    assert!(
        began.elapsed() < Duration::from_secs(7),
        "{:?}",
        began.elapsed()
    );

    // A cadence longer than the hold still probes when the hold ends, not once and never again.
    let began = Instant::now();
    let slow = json!({ "on": "exec://false?every=60s", "hold": 5 });
    let slow = call(&tool, &context, slow);
    assert_eq!(slow.result.details["watcher"]["probeCount"], 2, "{slow:?}");
    let took = began.elapsed();
    assert!(
        took >= Duration::from_secs(5) && took < Duration::from_secs(8),
        "{took:?}"
    );
    Ok(())
}

/// A watch's limit is exact: one millisecond short it still watches, at the limit it ends.
#[test]
fn a_watch_ends_at_its_limit_and_not_before() -> TestResult {
    let dir = Scratch::new("wait-limit")?;
    let spec = WatcherSpec {
        probe: "false".to_owned(),
        every_ms: Some(1_000),
        timeout_ms: None,
        success: None,
        fail: None,
        fail_probe: None,
        progress: None,
        stall_ms: None,
        extra: serde_json::Map::new(),
    };
    let mut watch = WatcherJob::new(spec.clone(), 1_000).limited(Some(60_000), 1_000);
    let checker = Checker::default();
    assert_eq!(probe_once(&mut watch, &dir, &checker, 60_999), None);
    let ended = probe_once(&mut watch, &dir, &checker, 61_000);
    assert_eq!(ended, Some(WatcherTrigger::TimedOut));
    assert_eq!(watch.trigger_reason.as_deref(), Some("not met within 1m"));

    // A host that stays down is retried, not watched for ever: the limit ends that watch too.
    let probe = "echo 'ssh: connect to host build port 22: Connection refused' >&2; exit 255";
    let mut down = WatcherJob::new(
        WatcherSpec {
            probe: probe.to_owned(),
            ..spec.clone()
        },
        1_000,
    )
    .limited(Some(60_000), 1_000);
    assert_eq!(probe_once(&mut down, &dir, &checker, 60_999), None);
    assert_eq!(down.transient_errors, 1, "{down:?}");
    let ended = probe_once(&mut down, &dir, &checker, 61_000);
    assert_eq!(ended, Some(WatcherTrigger::TimedOut), "{down:?}");
    assert!(
        down.last_output
            .as_deref()
            .is_some_and(|out| out.contains("Connection refused")),
        "{down:?}"
    );

    // So is one whose probe cannot be started at all.
    let mut gone = WatcherJob::new(spec, 1_000).limited(Some(60_000), 1_000);
    let nowhere = dir.join("removed");
    let ended = probe_once(&mut gone, &nowhere, &checker, 61_000);
    assert_eq!(ended, Some(WatcherTrigger::TimedOut), "{gone:?}");
    assert!(
        gone.last_error
            .as_deref()
            .is_some_and(|why| why.starts_with("probe did not run")),
        "{gone:?}"
    );
    Ok(())
}

/// Dies with a probe the session's rules refuse run anyway by a wait: `wait` would be a way to
/// run what `bash` may not, held or ended.
#[test]
fn a_probe_the_gate_refuses_is_never_run_and_never_armed() -> TestResult {
    let dir = Scratch::new("wait-gate")?;
    let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
    let cwd = dir.to_string_lossy().into_owned();
    let asked: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let seen = Arc::clone(&asked);
    let gate = move |command: &str| {
        seen.lock().ok()?.push(command.to_owned());
        Some(format!("refused by rule: {command}"))
    };
    let service = HeartbeatService::new(Arc::clone(&store), cwd).with_gate(Arc::new(gate));
    service.bind_session("sess-gate".to_owned());
    let tool = WaitTool::new(Some(Arc::new(service)), Checker::default());
    let context = ToolContext::new(dir.to_path_buf());
    let marker = dir.join("ran");
    let exec = format!("exec://touch '{}'?every=1s", marker.display());
    let file = format!("file://{}", marker.display());
    for (on, hold) in [
        (&exec, Some(5)),
        (&exec, None),
        (&file, Some(5)),
        (&file, None),
    ] {
        let mut args = json!({ "on": on });
        if let Some(hold) = hold {
            args["hold"] = json!(hold);
        }
        let refused = call(&tool, &context, args);
        assert!(
            refused.is_error && said(&refused).contains("refused by rule"),
            "{on} hold={hold:?}: {refused:?}"
        );
        assert_eq!(refused.result.terminate, None, "{refused:?}");
    }
    assert!(!marker.exists(), "a refused probe ran");
    assert!(
        store.snapshot().jobs.is_empty(),
        "a refused probe was armed"
    );
    let asked = asked.lock().map_err(|_| "the gate's record is poisoned")?;
    assert_eq!(asked.len(), 4, "{asked:?}");
    Ok(())
}

/// Dies with a subagent's wait ending its turn: its run is over at once, so its parent is told
/// it finished before what it waits on has happened.
#[tokio::test]
async fn a_subagents_wait_holds_its_turn() -> TestResult {
    let dir = Scratch::new("wait-child")?;
    let run = armed(&dir, "sess-child", "Seen.");
    let provider = Arc::new(ProviderStream::new(None));
    let below = yi_runtime::RuntimeWiring {
        compact: Default::default(),
        depth: 1,
        ..crate::wiring::root_wiring(provider, &dir)
    };
    let mut tools = Vec::new();
    yi_runtime::wait::wire(&run.session, &below, &mut tools);
    let tool = tools.first().ok_or("no wait tool was wired")?;
    let context = owned(&dir);
    job(&context, "sleep 1; echo over")?;
    let Value::Object(args) = json!({ "on": "job" }) else {
        return Err("not an object".into());
    };
    let held = tool.execute(args, &context);
    assert_eq!(held.result.terminate, None, "{held:?}");
    assert!(said(&held).contains("over"), "{held:?}");
    run.scheduler.stop();
    Ok(())
}

/// Dies with a held shell where a wait would do: 51 commands in 25 sessions opened with a bare
/// `sleep` and 18 were poll loops, under a doctrine that already said never to. The note names
/// a `wait` call, so the call it names is run, as written.
#[tokio::test]
async fn a_command_that_only_sleeps_is_pointed_at_the_wait_it_names() -> TestResult {
    let dir = Scratch::new("wait-note")?;
    let run = armed(&dir, "sess-note", "Seen.");
    let bash = |waits: bool, program: bool, args: Value| {
        let mut context = owned(&dir);
        (context.waits, context.program) = (waits, program);
        let args = args.as_object().cloned().unwrap_or_default();
        said(&yi_tools::BashTool::default().execute(args, &context))
    };
    // The four commands run side by side: three of them really sleep five seconds.
    let sleep = || json!({ "command": "sleep 5" });
    let [slept, cut, cell, bare] = std::thread::scope(|scope| {
        let runs = [
            scope.spawn(|| bash(true, false, sleep())),
            scope.spawn(|| {
                bash(
                    true,
                    false,
                    json!({ "command": "sleep 6", "timeout_secs": 1 }),
                )
            }),
            scope.spawn(|| bash(true, true, sleep())),
            scope.spawn(|| bash(false, false, sleep())),
        ];
        runs.map(|run| run.join().unwrap_or_default())
    });
    let row = slept.lines().find(|row| row.contains("wait on=\""));
    let row = row.ok_or_else(|| format!("no note: {slept}"))?;
    assert!(row.starts_with("[this only slept 5 s: "), "{slept}");
    let on = row
        .split_once("wait on=\"")
        .and_then(|(_, rest)| rest.split_once('"'));
    let on = on.ok_or("the row names no wait")?.0;
    let named = call(&run.tool, &owned(&dir), json!({ "on": on }));
    assert_eq!(named.result.terminate, Some(true), "{named:?}");
    assert_eq!(
        named.result.details["address"], "clock://in 5s",
        "{named:?}"
    );

    // No note where it would be false: a sleep cut off at its limit did not sleep what it names,
    // a cell cannot call `wait`, and a session without the tool has nothing to name.
    assert!(
        cut.contains("timed out") && !cut.contains("wait on="),
        "{cut}"
    );
    assert!(!cell.contains("wait on="), "{cell}");
    assert!(!bare.contains("wait on="), "{bare}");
    run.scheduler.stop();
    Ok(())
}

struct Armed {
    session: AgentSession,
    store: Arc<JobStore>,
    todos: Arc<TodoStore>,
    tool: WaitTool,
    scheduler: Scheduler,
}

fn armed(dir: &Scratch, name: &str, reply: &str) -> Armed {
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![faux_assistant_message(
        vec![faux_text(reply)],
        StopReason::Stop,
    )]);
    let config = SessionConfig {
        system_prompt: String::new(),
        model: faux_model(),
        thinking_level: None,
        tool_execution: yi_loop::ExecutionMode::Sequential,
    };
    let session = AgentSession::new(config, provider);
    let todos = TodoStore::new(Arc::new(|| None), "agent");
    session.set_todos(Arc::clone(&todos));
    let store = Arc::new(JobStore::open(dir.join("scheduled-jobs.json")));
    let scheduler = Scheduler::start(Arc::clone(&store), session.heartbeat_deliverer(), || {
        format!("d-{}", yi_session::now_ms())
    });
    let cwd = dir.to_string_lossy().into_owned();
    let service = Arc::new(HeartbeatService::new(Arc::clone(&store), cwd));
    service.bind_session(name.to_owned());
    session.set_schedule(Arc::clone(&service));
    let tool = WaitTool::new(Some(service), Checker::default());
    Armed {
        session,
        store,
        todos,
        tool,
        scheduler,
    }
}

async fn until(what: &str, mut holds: impl FnMut() -> bool) -> TestResult {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !holds() {
        if Instant::now() > deadline {
            return Err(format!("never: {what}").into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok(())
}

/// Dies with a wait that ends the turn and is never heard from again, or is heard from on every
/// probe after it is met: a watch no todo waits on used to stay armed once it had fired.
#[tokio::test]
async fn a_wait_that_ended_the_turn_is_woken_once_by_its_probe() -> TestResult {
    let dir = Scratch::new("wait-woken")?;
    let run = armed(&dir, "sess-wait", "Seen.");
    let marker = dir.join("green");
    let on = format!(
        "exec://test -f '{}' && echo green?every=1s",
        marker.display()
    );
    let context = ToolContext::new(dir.to_path_buf());
    let ended = call(&run.tool, &context, json!({ "on": on, "for": "1m" }));
    assert_eq!(ended.result.terminate, Some(true), "{ended:?}");
    assert!(
        said(&ended).contains("[End the turn: you are woken when it is met or its limit passes.]")
    );
    let watch = || {
        let mut jobs = run.store.snapshot().jobs.into_iter();
        jobs.find(|job| job.watcher.is_some())
    };
    let stored = watch().ok_or("the wait armed no watch")?;
    assert_eq!(
        ended.result.details["watch"],
        stored.id.as_str(),
        "{ended:?}"
    );
    assert_eq!(
        stored.watcher.as_ref().and_then(|w| w.limit_ms),
        Some(60_000)
    );
    assert!(stored.unblocks.is_none(), "{stored:?}");

    std::fs::write(&marker, "ok")?;
    let heard = || format!("{:?}", run.session.messages());
    until("the wake and the reply", || {
        let heard = heard();
        heard.contains("trigger=succeeded") && heard.contains("Seen.")
    })
    .await?;
    until("the watch ends", || {
        watch().is_some_and(|job| job.status == JobStatus::Completed)
    })
    .await?;
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert_eq!(heard().matches("<watcher ").count(), 1, "{}", heard());
    let shown = run.session.messages().into_iter().any(|message| {
        matches!(message, AgentMessage::Custom { display: true, details: Some(details), .. }
            if details["watcher"]["triggered"] == "succeeded")
    });
    assert!(shown, "the wake is shown with its record: {}", heard());
    run.scheduler.stop();
    Ok(())
}

/// Dies with a timer that needs a shell: `sleep 120; tail log` held a process and the turn for
/// two minutes, 51 times in 25 sessions.
#[tokio::test]
async fn a_wait_on_the_clock_holds_for_a_short_time_and_ends_the_turn_for_a_long_one() -> TestResult
{
    let dir = Scratch::new("wait-clock")?;
    let run = armed(&dir, "sess-clock", "Awake.");
    let context = ToolContext::new(dir.to_path_buf());
    let began = Instant::now();
    let rang = call(
        &run.tool,
        &context,
        json!({ "on": "clock://in 2s", "hold": 5 }),
    );
    assert_eq!(rang.result.details["rang"], "clock://in 2s", "{rang:?}");
    assert!(said(&rang).contains("came due"), "{rang:?}");
    let took = began.elapsed();
    assert!(
        took > Duration::from_millis(1_500) && took < Duration::from_secs(4),
        "{took:?}"
    );

    let far = call(
        &run.tool,
        &context,
        json!({ "on": "clock://in 10m", "hold": 5 }),
    );
    assert!(far.is_error && said(&far).contains("omit hold"), "{far:?}");
    // The remedy it names is run: the same address with no hold ends the turn.
    let omitted = call(&run.tool, &context, json!({ "on": "clock://in 10m" }));
    assert_eq!(omitted.result.terminate, Some(true), "{omitted:?}");
    // Where nothing wakes the run, omitting hold changes nothing, so it is not what is said.
    let held = WaitTool::new(None, Checker::default()).holds(true);
    let stuck = call(&held, &context, json!({ "on": "clock://in 10m" }));
    assert!(
        stuck.is_error && !said(&stuck).contains("omit hold"),
        "{stuck:?}"
    );
    assert!(said(&stuck).contains("for 300s at most"), "{stuck:?}");
    let near = call(&held, &context, json!({ "on": "clock://in 1s" }));
    assert_eq!(near.result.details["rang"], "clock://in 1s", "{near:?}");
    let repeats = call(&run.tool, &context, json!({ "on": "clock://every 5m" }));
    assert!(
        repeats.is_error && said(&repeats).contains("a wait takes one time"),
        "{repeats:?}"
    );
    for on in [
        "agent://scout",
        "channel://builds",
        "job://newest",
        "exec://",
    ] {
        let refused = call(&run.tool, &context, json!({ "on": on }));
        assert!(
            refused.is_error && refused.result.terminate.is_none(),
            "{on}: {refused:?}"
        );
    }

    // A hold below five seconds is five: a two-second timer is still awaited.
    let short = call(
        &run.tool,
        &context,
        json!({ "on": "clock://in 2s", "hold": 1 }),
    );
    assert_eq!(short.result.details["rang"], "clock://in 2s", "{short:?}");
    let dated = call(
        &run.tool,
        &context,
        json!({ "on": "clock://at 2099-01-01T00:00:00Z" }),
    );
    assert_eq!(dated.result.terminate, Some(true), "{dated:?}");
    assert_eq!(
        dated.result.details["at"], 4_070_908_800_000_u64,
        "{dated:?}"
    );
    // Unset, a watch's limit is an hour.
    let hour = call(
        &run.tool,
        &context,
        json!({ "on": "exec://false?every=1m" }),
    );
    assert_eq!(hour.result.details["limitMs"], 3_600_000, "{hour:?}");
    run.store.mutate(|state| state.jobs.clear());

    let ended = call(&run.tool, &context, json!({ "on": "clock://in 1m" }));
    assert_eq!(ended.result.terminate, Some(true), "{ended:?}");
    let jobs = run.store.snapshot().jobs;
    let job = jobs.first().ok_or("the wait armed nothing")?;
    assert_eq!(ended.result.details["wait"], job.id.as_str(), "{ended:?}");
    let stop = format!("rlm.unsubscribe({:?}) stops it", job.id.as_str());
    assert!(said(&ended).contains(&stop), "{ended:?}");
    assert_eq!((job.schedule.kind, job.source), (ScheduleKind::Once, None));
    let fired = clock::fire_with_hooks(&run.todos, job, &Firing::at(0), None)?;
    assert_eq!(fired, clock::Fired::Rang);
    assert_eq!(
        run.todos.list().items().count(),
        0,
        "a bare wait makes no todo"
    );
    let Some(AgentMessage::Custom {
        display,
        details: Some(details),
        content,
        ..
    }) = clock::wake_message(job, &fired, 0)
    else {
        return Err("a bare wait's wake is a custom message".into());
    };
    assert!(display && details["rang"] == "clock://in 1m", "{details}");
    assert!(format!("{content:?}").contains("came due"), "{content:?}");
    run.scheduler.stop();
    Ok(())
}
