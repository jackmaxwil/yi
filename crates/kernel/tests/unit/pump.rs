use std::sync::Arc;

use crate::client::{Active, ExecuteError, KernelManager, KernelOptions, Lifecycle};
use crate::reduce::CellState;
use crate::scratch::Scratch;

/// A child holding stderr open keeps the drain waiting its full bound, the window in which an
/// exited kernel once still read running and an IOPub failure could answer the cell first.
#[tokio::test]
async fn an_exited_kernel_reads_shut_down_while_its_stderr_drains()
-> Result<(), Box<dyn std::error::Error>> {
    let root = Scratch::new("yi-kernel-death")?;
    let manager = KernelManager::new(KernelOptions {
        python: None,
        cwd: None,
        env: Vec::new(),
        username: "yi".to_owned(),
        home: root.to_path_buf(),
        runtime_source_dir: root.to_path_buf(),
        host: None,
        on_progress: None,
        snapshot: None,
        wrap: None,
        connection_dir: None,
    })?;
    let inner = Arc::clone(&manager.inner);
    inner.set_state(Lifecycle::Running);
    let (tx, rx) = tokio::sync::oneshot::channel();
    *inner.active.lock().map_err(|_| "poisoned")? = Some(Active {
        cell: CellState::new("cell".to_owned(), 0, false),
        started: std::time::Instant::now(),
        on_stream: None,
        abort: None,
        settled: false,
        result_tx: Some(tx),
    });
    let child = tokio::process::Command::new("sh")
        .args(["-c", "echo last words >&2; (sleep 3 &); kill -9 $$"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let _tasks = super::spawn_child_tasks(&inner, child);
    let exited = || inner.exited.lock().is_ok_and(|exited| *exited);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !exited() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await?;
    assert!(!manager.is_running(), "an exited kernel read running");
    inner.reject_active(ExecuteError::Failed(
        "Kernel IOPub channel failed".to_owned(),
    ));
    let reported = match rx.await? {
        Err(ExecuteError::Failed(report)) => report,
        other => return Err(format!("{other:?}").into()),
    };
    assert!(
        reported.lines().any(|line| line == "last words"),
        "{reported}"
    );
    assert!(
        reported.contains("unexpected exit signal: 9 (SIGKILL)"),
        "{reported}"
    );
    assert!(
        reported.contains("killed, most likely for memory"),
        "{reported}"
    );
    Ok(())
}
