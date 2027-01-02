//! How a stopping daemon waits for its workers.

use std::time::Duration;

use tokio::process::Child;
use yi_runtime::stop::Stop;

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
