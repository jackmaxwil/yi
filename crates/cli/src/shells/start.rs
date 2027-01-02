//! Starts a daemon where none answers: for a client, and for a letter to a stopped session.

use crate::Args;

use super::daemon_socket;

pub(super) fn ensure_daemon(flags: &[String], socket: &std::path::Path) {
    let _span = yi_types::trace::span("console.ensure_daemon");
    if std::os::unix::net::UnixStream::connect(socket).is_ok() {
        return;
    }
    let _ = std::fs::remove_file(yi_acp::daemon::stopped_marker(socket));
    if let Err(error) = yi_acp::daemon::spawn_detached(socket, flags) {
        eprintln!("yi: could not start the daemon: {error}");
        return;
    }
    let since = std::time::Instant::now();
    // A daemon that is ending holds its lock while it saves; the one just started waits for it.
    while since.elapsed() < std::time::Duration::from_secs(3)
        || (since.elapsed() < yi_acp::daemon::ENDING && yi_acp::daemon::holder(socket).is_some())
    {
        if std::os::unix::net::UnixStream::connect(socket).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    eprintln!("yi: the daemon has not answered yet; the console will keep retrying");
}

/// Has a request mailed from here start a daemon where none answers, as only one reads the mail of
/// a stopped session. A daemon a person stopped stays stopped.
pub fn mail_starts_daemon(args: &Args) {
    let parent = std::os::unix::process::parent_id().to_string();
    if std::env::var(yi_types::SERVED_WORKER_VAR).is_ok_and(|daemon| daemon == parent) {
        return;
    }
    // Invariant: the shared daemon is never started on one command's own sessions folder, which it
    // would then serve to every chat.
    let own = match (&args.session_dir, &args.socket) {
        (Some(_), None) => return,
        (Some(dir), Some(_)) => vec!["--session-dir".to_owned(), dir.clone()],
        (None, _) => Vec::new(),
    };
    let socket = daemon_socket(args);
    yi_runtime::post::wakes_with(move || {
        if std::os::unix::net::UnixStream::connect(&socket).is_ok() {
            return;
        }
        if let Some(flags) = yi_acp::daemon::restart_flags(&socket, &own)
            && let Err(error) = yi_acp::daemon::spawn_detached(&socket, &flags)
        {
            eprintln!("yi: no daemon could be started to read the mail: {error}");
        }
    });
}
