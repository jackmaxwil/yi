//! Each kind registers at the one site that knows the fact, and settles at the one site that sees
//! its ending: a shell at the call that backgrounded it and the report that says how it ended.

use crate::scratch;
use scratch::Scratch;

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use yi_runtime::session::{AgentSession, SessionConfig};
use yi_runtime::session_store::{CreateOptions, JsonlRepo, SessionRepo, SharedSession};
use yi_runtime::{ProviderStream, task};
use yi_tools::{Run, ToolContext};
use yi_types::task::{TaskKind, TaskOutcome, TaskRef, TaskState};

type TestResult = Result<(), Box<dyn Error>>;

fn session(name: &str) -> Result<(Scratch, SharedSession), Box<dyn Error>> {
    let root = Scratch::new(&format!("yi-task-register-{name}"))?;
    let mut repo = JsonlRepo::new(root.join("sessions"), root.display().to_string());
    let store = repo.create(CreateOptions {
        id: Some(name.to_owned()),
        parent_session_id: None,
        metadata: None,
    })?;
    Ok((root, store))
}

fn attached(store: &SharedSession) -> Result<AgentSession, Box<dyn Error>> {
    let session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: yi_ai::faux::faux_model(),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        },
        Arc::new(ProviderStream::new(None)),
    );
    session.attach_store(store.clone())?;
    Ok(session)
}

/// The context a tool call is handed: the session's board and its job owner, as the adapter
/// builds it.
fn context(session: &AgentSession, root: &Scratch) -> ToolContext {
    let mut context = ToolContext::new(root.to_path_buf());
    context.job_owner = Some(session.job_owner());
    context.task_sink = session.task_sink();
    context
}

/// Waits on the state the test depends on, never on a duration: the job registry says when the
/// command ended.
async fn settled(id: yi_tools::JobId) -> Result<yi_tools::JobReport, Box<dyn Error>> {
    for _ in 0..2_000 {
        let report = yi_tools::jobs::registry()
            .report(id)
            .ok_or("the job left the registry")?;
        if report.finished {
            return Ok(report);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Err("the job never settled".into())
}

/// Dies with a backgrounded command leaving no row, or a row whose ending is not the one the
/// command produced: the board is the only place a person sees that work is still running.
#[tokio::test]
async fn a_backgrounded_bash_call_registers_a_shell_row_and_its_completion_settles_it_with_the_exit_code()
-> TestResult {
    let (root, store) = session("shell")?;
    let session = attached(&store)?;
    let tasks = session.tasks();
    let run = yi_tools::run_or_background(
        "exit 3",
        &context(&session, &root),
        Some(Duration::ZERO),
        Duration::from_secs(60),
        None,
        None,
    )?;
    let Run::Backgrounded(id) = run else {
        return Err("the command did not become a job".into());
    };
    let row = tasks.list().tasks.first().cloned().ok_or("a row")?;
    assert_eq!(row.kind, TaskKind::Shell);
    assert_eq!(row.subject, "exit 3");
    assert_eq!(row.state, TaskState::Open);
    assert!(
        matches!(&row.reference, TaskRef::Shell { job } if *job == id.0),
        "{:?}",
        row.reference
    );
    assert_eq!(
        row.reference.address().as_deref(),
        Some(&*format!("job://{}", id.0))
    );

    let report = settled(id).await?;
    assert!(tasks.settle_job(&report), "the completion settled the row");
    let row = tasks.get(&row.id).ok_or("the row")?;
    assert_eq!(row.state, TaskState::Settled(TaskOutcome::Exited(3)));
    assert_eq!(
        task::latest_record(&store).ok_or("a record")?.op,
        "settle",
        "the ending is durable, not only held"
    );
    assert!(!tasks.settle_job(&report), "a row settles once");
    Ok(())
}

#[tokio::test]
async fn a_poll_of_a_finished_job_settles_its_row() -> TestResult {
    let (root, store) = session("poll")?;
    let session = attached(&store)?;
    let tasks = session.tasks();
    let context = context(&session, &root);
    let Run::Backgrounded(id) = yi_tools::run_or_background(
        "exit 0",
        &context,
        Some(Duration::ZERO),
        Duration::from_secs(60),
        None,
        None,
    )?
    else {
        return Err("the command did not become a job".into());
    };
    let row = tasks.open_shell(id.0).ok_or("the row")?;
    let report = settled(id).await?;
    assert_eq!(report.exit_code, Some(0));
    let input = serde_json::json!({"job": id.0});
    let output = yi_tools::Tool::execute(
        &yi_tools::BashTool::default(),
        input.as_object().cloned().ok_or("poll input")?,
        &context,
    );
    assert!(!output.is_error, "{output:?}");
    assert_eq!(
        tasks.get(&row).ok_or("the row")?.state,
        TaskState::Settled(TaskOutcome::Exited(0))
    );
    session.retire();
    assert_eq!(
        task::latest_record(&store)
            .ok_or("a record")?
            .board
            .get(&row)
            .ok_or("the row")?
            .state,
        TaskState::Settled(TaskOutcome::Exited(0))
    );
    Ok(())
}

#[tokio::test]
async fn a_kernel_job_settles_when_polled_or_released() -> TestResult {
    use yi_kernel::client::HostHandlers;

    let (root, store) = session("kernel-poll")?;
    let session = attached(&store)?;
    let tasks = session.tasks();
    let mut registry = yi_runtime::HostRegistry::default();
    registry.register_exec((root.to_path_buf(), None), || Ok(None), session.task_sink());
    for (method, command, code) in [("exec.poll", "exit 3", 3), ("exec.release", "exit 0", 0)] {
        let input = serde_json::json!({"command": command});
        let reply = registry
            .dispatch(
                "exec.spawn",
                input.as_object().cloned().ok_or("spawn input")?,
            )
            .ok_or("spawn handler")?
            .await?;
        let id = yi_tools::JobId(
            reply
                .get("job_id")
                .and_then(serde_json::Value::as_u64)
                .ok_or("job id")?,
        );
        let row = tasks.open_shell(id.0).ok_or("the row")?;
        settled(id).await?;
        let input = serde_json::json!({"job_id": id.0});
        registry
            .dispatch(method, input.as_object().cloned().ok_or("poll input")?)
            .ok_or("poll handler")?
            .await?;
        assert_eq!(
            tasks.get(&row).ok_or("the row")?.state,
            TaskState::Settled(TaskOutcome::Exited(code))
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_finished_job_keeps_its_exit_code_when_the_session_retires() -> TestResult {
    let (root, store) = session("finished-at-retire")?;
    let session = attached(&store)?;
    let tasks = session.tasks();
    let run = yi_tools::run_or_background(
        "exit 3",
        &context(&session, &root),
        Some(Duration::ZERO),
        Duration::from_secs(60),
        None,
        None,
    )?;
    let Run::Backgrounded(id) = run else {
        return Err("the command did not become a job".into());
    };
    let row = tasks.open_shell(id.0).ok_or("the row")?;
    settled(id).await?;
    session.retire();
    assert_eq!(
        tasks.get(&row).ok_or("the row")?.state,
        TaskState::Settled(TaskOutcome::Exited(3))
    );
    assert_eq!(
        task::latest_record(&store)
            .ok_or("a record")?
            .board
            .get(&row)
            .ok_or("the row")?
            .state,
        TaskState::Settled(TaskOutcome::Exited(3))
    );
    Ok(())
}

/// Dies with a session ending and leaving its running shells reading as running: nothing will
/// ever report their completion, and a resume would show a dead job as live.
#[tokio::test]
async fn retiring_a_session_settles_its_running_shells_killed() -> TestResult {
    let (root, store) = session("retire")?;
    let session = attached(&store)?;
    let tasks = session.tasks();
    let run = yi_tools::run_or_background(
        "sleep 30",
        &context(&session, &root),
        Some(Duration::ZERO),
        Duration::from_secs(60),
        None,
        None,
    )?;
    let Run::Backgrounded(id) = run else {
        return Err("the command did not become a job".into());
    };
    let row = tasks.list().tasks.first().cloned().ok_or("a row")?;
    assert!(row.state.is_open());

    session.retire();
    let row = tasks.get(&row.id).ok_or("the row")?;
    assert_eq!(row.state, TaskState::Settled(TaskOutcome::Killed));
    assert_eq!(task::latest_record(&store).ok_or("a record")?.op, "settle");
    let _the_job_is_stopped_with_the_session = yi_tools::jobs::registry().kill(id);
    Ok(())
}

/// Dies with a session resumed in the process that closed it handed the closed one's board: its
/// writes were refused, so a job's number was used again and the last run's job read as running.
#[tokio::test]
async fn a_resume_in_one_process_numbers_on_and_reads_the_last_runs_job_as_ended() -> TestResult {
    let (root, _first) = session("resume")?;
    let mut repo = JsonlRepo::new(root.join("sessions"), root.display().to_string());
    let mut runs = Vec::new();
    for run in 0..3 {
        let store = repo.open("resume")?;
        let session = attached(&store)?;
        let held = session.tasks().list().tasks;
        assert_eq!(held.len(), run, "{held:?}");
        assert!(held.iter().all(|row| !row.state.is_open()), "{held:?}");
        let started = yi_tools::run_or_background(
            "sleep 30",
            &context(&session, &root),
            Some(Duration::ZERO),
            Duration::from_secs(60),
            None,
            None,
        )?;
        assert!(matches!(started, Run::Backgrounded(_)), "it ended at once");
        session.retire();
        yi_runtime::session_store::lock_session(&store).retire();
        // Whatever still holds the closed one, as its last work does, must not stand in the way.
        runs.push(session);
    }
    let rows = attached(&repo.open("resume")?)?.tasks().list().tasks;
    let ids: std::collections::BTreeSet<String> =
        rows.iter().map(|row| format!("{:?}", row.id)).collect();
    assert_eq!(ids.len(), 3, "{rows:?}");
    Ok(())
}
