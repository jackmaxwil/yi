use std::path::Path;

use tokio::sync::mpsc;
use yi_types::acp::DaemonHandover;
use yi_types::acp_method::AcpServerReplaceResult;

use super::{Input, STAYS, Supervisor, record_path, restore, retire};
use crate::daemon::idle::Stays;
use crate::daemon::mail;

/// Reads and deletes the record; one that does not parse is dropped, its sessions still on disk.
fn take_record(socket: &Path) -> Option<DaemonHandover> {
    let path = record_path(socket);
    let text = std::fs::read_to_string(&path).ok();
    let _gone = std::fs::remove_file(&path);
    serde_json::from_str(&text?).ok()
}

/// The sessions whose unread input a record carries.
pub(super) fn carried(record: &DaemonHandover) -> impl Iterator<Item = &String> {
    let inputs = (record.roots.iter()).filter_map(|root| root.extra.get("input")?.as_object());
    inputs.flat_map(|input| input.keys())
}

/// The old server's roots load again before anyone is accepted, then one line goes to stdout: ready,
/// or false and the unread input this server lost, which its predecessor still holds.
pub(crate) async fn adopt(
    sup: &mut Supervisor,
    rx: &mut mpsc::UnboundedReceiver<Input>,
    announce: bool,
) -> bool {
    let Some(record) = take_record(&sup.options.socket) else {
        if announce {
            sup.swap.image.unpin();
            say("the handover record could not be read");
        } else {
            mail::poll(&sup.options.session_dir, sup.input.clone());
        }
        return !announce;
    };
    if announce {
        let stays = record.extra.get(STAYS).and_then(serde_json::Value::as_str);
        sup.idle.stays = stays.and_then(Stays::read);
    }
    let mut stop = false;
    let (pid, version) = (std::process::id(), &sup.options.agent_version);
    let moved =
        format!("server pid {pid} now serves yi {version}; this session loaded again from disk");
    let (sessions, failed) = restore(sup, rx, &record, Some(&moved), &mut stop).await;
    if announce && !carried(&record).all(|id| sessions.contains(id)) {
        let roots: Vec<String> = sup.workers.keys().cloned().collect();
        retire(sup, rx, &roots, &mut stop).await;
        sup.swap.image.unpin();
        let why = failed.join("; ").replace('\n', " ");
        say(&format!("unread input not restored: {why}"));
        return false;
    }
    sup.persist();
    mail::poll(&sup.options.session_dir, sup.input.clone());
    if stop {
        let _ = sup.input.send(Input::Shutdown);
    }
    if announce {
        say_ready(sup, sessions, failed);
    }
    true
}

fn ready(sup: &Supervisor, sessions: Vec<String>, failed: Vec<String>) -> AcpServerReplaceResult {
    AcpServerReplaceResult {
        pid: std::process::id(),
        version: sup.options.agent_version.clone(),
        binary: sup.swap.image.path().display().to_string(),
        sessions,
        failed,
        extra: serde_json::Map::new(),
    }
}

fn say_ready(sup: &Supervisor, sessions: Vec<String>, failed: Vec<String>) {
    say(&serde_json::to_string(&ready(sup, sessions, failed)).unwrap_or_default());
}

fn say(line: &str) {
    use std::io::Write;
    // Incident: the old server exits after reading this, so a later write would hit a closed
    // pipe; this is the last write to stdout and a failed one is ignored.
    let mut stdout = std::io::stdout().lock();
    let _said = writeln!(stdout, "{line}").and_then(|()| stdout.flush());
}
