//! SIGTERM and SIGINT read as a request to stop: a service manager stops a daemon with SIGTERM,
//! sent to every process in the service, and a foreground run with SIGINT.

use std::time::Duration;

use tokio::process::Child;
use tokio::signal::unix::{Signal, SignalKind, signal};

/// Invariant: outwaits a worker's kernel dispose, a 5 s namespace flush then a 5 s host-request
/// drain, and stays under the 20 s launchd allows a stopping service before it kills it.
pub(crate) const SETTLE: Duration = Duration::from_secs(15);

pub(crate) struct Stop(Option<(Signal, Signal)>);

impl Stop {
    /// Invariant: once registered, neither signal kills the process; only [`Stop::next`] reads it.
    pub(crate) fn listen() -> Self {
        let pair = signal(SignalKind::terminate())
            .and_then(|term| Ok((term, signal(SignalKind::interrupt())?)));
        if let Err(error) = &pair {
            eprintln!("warning: SIGTERM and SIGINT keep their default action: {error}");
        }
        Self(pair.ok())
    }

    /// The next signal, as the code a forced exit on it returns: 128 plus its number.
    pub(crate) async fn next(&mut self) -> i32 {
        let Some((term, int)) = &mut self.0 else {
            return std::future::pending().await;
        };
        let kind = tokio::select! {
            Some(()) = term.recv() => SignalKind::terminate(),
            Some(()) = int.recv() => SignalKind::interrupt(),
            else => return std::future::pending().await,
        };
        128_i32.saturating_add(kind.as_raw_value())
    }
}

pub(crate) async fn settle(mut children: Vec<Child>, limit: Duration, stop: &mut Stop) -> i32 {
    let settled = async {
        for child in &mut children {
            let _ = child.wait().await;
        }
    };
    let code = tokio::select! {
        _ = tokio::time::timeout(limit, settled) => 0,
        forced = stop.next() => forced,
    };
    for child in &mut children {
        let _ = child.kill().await;
    }
    code
}
