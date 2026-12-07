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
