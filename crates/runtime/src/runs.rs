//! What a Yi that is gone left running, ended by any other that looks.

use std::path::Path;

/// Ends the programs, containers and boxes of every host that is gone, and says which.
pub fn reap(home: &Path) -> Vec<String> {
    let mut ended = yi_tools::runs::reap(home);
    ended.extend(crate::place::sweep(&crate::place::Program::default(), home));
    ended
}

/// [`reap`] as the host `pid` ends, whose rows are free a moment later.
pub fn reap_host(home: &Path, pid: u32) -> Vec<String> {
    yi_tools::runs::settle(home, pid);
    reap(home)
}

/// Ends what the commands of the session `id` and its children left running, a `nohup` server say:
/// for when a person closes or deletes it, and for no unload, upgrade or exit.
pub fn close(home: &Path, sessions: &Path, id: &str) -> Vec<String> {
    yi_tools::runs::close(home, &sessions.join("family").join(id))
}
