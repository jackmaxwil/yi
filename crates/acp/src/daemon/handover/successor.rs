//! Starting the server that takes over, and what a stop means while it starts.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader};
use yi_runtime::stop::{HANGUP, Stop};
use yi_types::acp_method::AcpServerReplaceResult;

use super::{READY, Served, Supervisor};

/// A file that cannot start, or cannot read the user's config, is refused before anything is
/// retired.
pub(crate) async fn probe(image: &Path) -> Result<String, String> {
    let path = image.to_path_buf();
    let answered = tokio::task::spawn_blocking(move || yi_runtime::image::version(&path)).await;
    let why = match answered {
        Ok(Ok(version)) => return Ok(version),
        Ok(Err(why)) => why,
        Err(error) => error.to_string(),
    };
    Err(format!("{} cannot start: {why}", image.display()))
}

/// A stop that arrived as the successor took over is the successor's to answer.
fn pass_on(pid: u32, code: i32) {
    let signal = match code {
        HANGUP => rustix::process::Signal::Hup,
        _ => rustix::process::Signal::Term,
    };
    let pid = i32::try_from(pid).ok();
    if let Some(pid) = pid.and_then(rustix::process::Pid::from_raw) {
        let _gone = rustix::process::kill_process(pid, signal);
    }
}

/// Starts the successor on the listening socket and reads its one ready line.
pub(super) async fn successor(
    sup: &Supervisor,
    served: &Served,
    carry: bool,
) -> Result<AcpServerReplaceResult, String> {
    let socket = &sup.options.socket;
    let log = socket.with_extension("worker.log");
    let listener = served
        .listener
        .try_clone()
        .map_err(|error| error.to_string())?;
    let mut command = tokio::process::Command::new(sup.swap.image.path());
    command
        .arg("serve")
        .arg("--socket")
        .arg(socket)
        .arg("--adopt")
        .args(carry.then_some("--carry"))
        .args(sup.options.relay.is_some().then_some("--relay"))
        .args(&sup.options.worker_args)
        .stdin(Stdio::from(listener))
        .stdout(Stdio::piped())
        .stderr(crate::swap::worker_log(socket))
        .process_group(0);
    let mut child = command
        .spawn()
        .map_err(|error| format!("{}: {error}", sup.swap.image.path().display()))?;
    let stdout = child.stdout.take().ok_or("the successor has no stdout")?;
    let mut stop = sup.swap.stop.clone();
    let asked = async {
        match &mut stop {
            Some(stop) => stop.next().await,
            None => std::future::pending().await,
        }
    };
    let mut lines = BufReader::new(stdout).lines();
    let line = tokio::select! {
        biased;
        line = tokio::time::timeout(READY, lines.next_line()) => line,
        _ = asked => {
            let _killed = child.kill().await;
            return Err("the server was stopped".to_owned());
        }
    };
    let line = line.map(Result::ok).ok().flatten().flatten();
    if let Some(Ok(ready)) = line.as_deref().map(serde_json::from_str) {
        if let (Some(code), Some(pid)) = (sup.swap.stop.as_ref().and_then(Stop::asked), child.id())
        {
            pass_on(pid, code);
        }
        return Ok(ready);
    }
    let _killed = child.start_kill();
    let status = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    let ended = match status {
        _ if line.is_some() => line.unwrap_or_default(),
        Ok(Ok(status)) => status.to_string(),
        Ok(Err(_)) | Err(_) => format!("no ready line within {} s", READY.as_secs()),
    };
    Err(format!(
        "the successor did not take over ({ended}); its stderr is in {}",
        log.display()
    ))
}
