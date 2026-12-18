//! The daemon's session ledger as it comes back from disk: the map the sidebar lists from.

use std::collections::HashMap;
use std::path::Path;

use crate::daemon::SessionEntry;
use yi_runtime::slash::read_daemon_ledger;

/// Invariant: a row outlives a detach, never its conversation, so a store that lost a session (a
/// delete from a shell, a sweep) does not keep naming it in the list.
pub(crate) fn load(socket: &Path, session_dir: &Path) -> HashMap<String, SessionEntry> {
    let stored = read_daemon_ledger(socket)
        .map(|ledger| ledger.sessions)
        .unwrap_or_default();
    let mut rows: HashMap<String, SessionEntry> = stored
        .into_iter()
        .map(|(id, entry)| (id, SessionEntry::from_stored(entry)))
        .collect();
    yi_runtime::session_files::retain_present(session_dir, &mut rows);
    rows
}
