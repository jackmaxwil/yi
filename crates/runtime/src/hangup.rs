//! Ends a shell on a terminal with everything it started: the daemon's and a console pane's.

use std::process::{Child, Command};
use std::time::Duration;

use rustix::process::{Pid, Signal, getsid, kill_process, kill_process_group};

const TICK: Duration = Duration::from_millis(10);
/// Ticks a hung-up session has to leave its terminal before it is killed.
const GRACE_TICKS: u32 = 30;

/// The list is `/proc` where there is one and `ps` where there is not.
#[expect(
    clippy::disallowed_methods,
    reason = "macOS has no /proc: the process list is ps by absolute path, read and nothing else"
)]
pub fn processes() -> Vec<Pid> {
    let listed: Vec<String> = match std::fs::read_dir("/proc") {
        Ok(entries) => entries
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect(),
        Err(_) => {
            let ps = Command::new("/bin/ps").args(["-axo", "pid="]).output();
            let text = ps.map(|out| String::from_utf8_lossy(&out.stdout).into_owned());
            let text = text.unwrap_or_default();
            text.split_whitespace().map(str::to_owned).collect()
        }
    };
    let pids = listed.iter().filter_map(|pid| pid.parse::<i32>().ok());
    pids.filter_map(Pid::from_raw).collect()
}

/// The ones of `pids` whose session is `shell`'s: the shell, its jobs in front and behind, and
/// what they started.
pub fn members(shell: Pid, pids: &[Pid]) -> Vec<Pid> {
    (pids.iter().copied())
        .filter(|pid| getsid(Some(*pid)).ok() == Some(shell))
        .collect()
}

pub fn grace(left: impl Fn() -> bool) {
    let mut waited = 0_u32;
    while !left() && waited < GRACE_TICKS {
        std::thread::sleep(TICK);
        waited = waited.saturating_add(1);
    }
}

/// Incident: a command that ignores its hangup outlives the terminal that started it, in front
/// or behind (`&`), so the whole session is hung up and then killed, not one group.
pub fn end(child: &mut Child, left: impl Fn() -> bool) {
    let shell = Pid::from_child(child);
    // Invariant: the shell is not reaped yet, so a process that reads as its session is one
    // of its own. One that took a session of its own (setsid) is no longer, and is left.
    let signal = |signal: Signal| {
        let _gone = kill_process_group(shell, signal);
        for pid in members(shell, &processes()) {
            let _gone = kill_process(pid, signal);
        }
    };
    signal(Signal::Hup);
    grace(left);
    signal(Signal::Kill);
    let _dead = child.kill();
    let _reaped = child.wait();
}
