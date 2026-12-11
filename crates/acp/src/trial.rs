//! The trial bridge: a build the person approved reaches the server as the worker's own
//! `_yi/worker_replace`, which the server holds until the project is idle.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use yi_runtime::lane::trial::{Swapper, TrialSwap};
use yi_types::acp_method::{AcpWorkerReplaceParams, AcpWorkerWake};

use crate::permission::{PendingAsks, PendingWait, with_pending_ask};
use crate::{AcpState, LineSink};

/// The server copies and probes the build before it answers; a minute covers a loaded machine.
const ANSWER_POLLS: u32 = 600;

pub(crate) fn bridge_swapper(session_id: String, sink: LineSink, pending: PendingAsks) -> Swapper {
    let counter = AtomicU64::new(0);
    Arc::new(move |swap: &TrialSwap| {
        let n = counter.fetch_add(1, Ordering::Relaxed);
        let id = format!("trial_{session_id}_{n}");
        let params = AcpWorkerReplaceParams {
            binary: Some(swap.binary.display().to_string()),
            when_idle: true,
            trial: Some(swap.commit.clone()),
            wake: Some(AcpWorkerWake {
                session_id: session_id.clone(),
                text: swap.wake.clone(),
                extra: serde_json::Map::new(),
            }),
            ..AcpWorkerReplaceParams::default()
        };
        let request =
            json!({"jsonrpc": "2.0", "id": id, "method": "_yi/worker_replace", "params": params});
        let wait = PendingWait::Attempts(ANSWER_POLLS);
        let answer = with_pending_ask(&pending, &id, &sink, &request, wait, &|| false)
            .ok_or("the server did not answer the restart request; nothing will restart")?;
        let said = |at: &str| {
            answer
                .pointer(at)
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        match said("/error/message") {
            Some(held) if answer.pointer("/error/data/waiting").is_some() => Ok(held),
            Some(refused) => Err(refused),
            None => Ok("the project is restarting on the trial build".to_owned()),
        }
    })
}

impl AcpState {
    pub(crate) fn swapper(&self, session_id: &str) -> Swapper {
        let (sink, pending) = (Arc::clone(&self.sink), Arc::clone(&self.pending));
        bridge_swapper(session_id.to_owned(), sink, pending)
    }
}
