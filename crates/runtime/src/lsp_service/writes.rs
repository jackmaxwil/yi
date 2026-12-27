//! What the agent writes, as the language servers that run hear of it.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use yi_types::event::AgentEvent;

use super::{Handle, LspService, Moved, SERVICES, locked, tell_changes};

/// The least time between two looks at a project's files; the last write is always looked for.
const REST: Duration = Duration::from_secs(1);

/// A tool call that can write, or a turn, ended in `folder`. Incident: a file that broke in
/// another one the agent wrote stayed clean on screen until the person typed.
pub(crate) fn note_event(folder: &Path, event: &AgentEvent) {
    let ends = matches!(event, AgentEvent::AgentEnd { .. });
    if !ends && !crate::environment::GitSummary::wrote(event) {
        return;
    }
    let known: Vec<_> = (locked(&SERVICES).iter())
        .filter_map(|(_, _, service)| service.upgrade())
        .collect();
    for shared in known {
        LspService { shared }.wrote(folder);
    }
}

impl LspService {
    /// Something under `folder` may have been written: the servers that work there are told.
    pub fn wrote(&self, folder: &Path) {
        let slots = locked(&self.shared.slots).clone();
        if slots.is_empty() {
            return;
        }
        let folder = folder.canonicalize().unwrap_or_default();
        let near = |root: &Path| root.starts_with(&folder) || folder.starts_with(root);
        for ((root, server, _), slot) in slots.iter().filter(|((root, ..), _)| near(root)) {
            // One that is starting reads the files as they are by then.
            let Ok(mut slot) = slot.try_lock() else {
                continue;
            };
            let Some(handle) = &slot.handle else { continue };
            let (over, failed) = {
                let shown = handle.shown();
                (shown.over, shown.failed.is_some())
            };
            // Nobody asked for long enough that it ended: what it said of the files is old now.
            if over && !failed {
                slot.handle = None;
                self.tell(&Moved::ready(root));
            } else if !over {
                let known = self.shared.languages.iter().flatten();
                let mut known = known.filter(|language| language.server() == server);
                if let Some(language) = known.next() {
                    look_soon(handle, root, language);
                }
            }
        }
    }
}

/// Tells the server what moved, off the asker's thread, once for all the writes of one [`REST`].
fn look_soon(handle: &Handle, root: &Path, language: &yi_lsp::model::LanguageRef) {
    if handle.soon.swap(true, Ordering::SeqCst) {
        return;
    }
    let (soon, project) = (Arc::clone(&handle.soon), Arc::clone(&handle.project));
    let (to, root, language) = (handle.to.clone(), root.to_path_buf(), language.clone());
    std::thread::spawn(move || {
        let looked = locked(&project).looked;
        std::thread::sleep((looked + REST).saturating_duration_since(Instant::now()));
        // A write from here on is looked for again.
        soon.store(false, Ordering::SeqCst);
        tell_changes(&mut locked(&project), &to, &root, &language);
    });
}
