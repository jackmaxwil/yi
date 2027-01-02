//! What the agent writes, as the language servers that run hear of it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use yi_lsp::model::{Event, LanguageRef};
use yi_types::event::AgentEvent;

use super::actor::Cmd;
use super::{Handle, LOOK, LspService, Moved, SERVICES, files, locked};

/// The least time between two looks at a project's files; the last write is always looked for.
const REST: Duration = Duration::from_secs(1);

/// The project's files as the server was last told of them.
pub(super) struct Project {
    pub(super) looked: Instant,
    pub(super) seen: Arc<files::Seen>,
    pub(super) most: usize,
    pub(super) part: Part,
}

/// What a server does not hear of in a project too large to watch whole, in words.
pub(super) type Part = Arc<Mutex<Option<String>>>;

/// The writes of one turn's tool calls, each told of as it ends. Incident: a file that broke in
/// another one the agent wrote stayed clean on screen until the person typed.
pub(crate) struct Writes {
    folder: PathBuf,
    /// The files each call that runs names.
    named: BTreeMap<String, Vec<PathBuf>>,
}

impl Writes {
    pub(crate) fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            named: BTreeMap::new(),
        }
    }

    pub(crate) fn note(&mut self, event: &AgentEvent) {
        let mut named = Vec::new();
        match event {
            AgentEvent::ToolExecutionStart {
                tool_call_id,
                tool_name,
                args: serde_json::Value::Object(args),
            } if matches!(tool_name.as_str(), "edit" | "write") => {
                let files = crate::permission::extract_targets(tool_name, args, &self.folder);
                self.named.insert(tool_call_id.clone(), files);
                return;
            }
            AgentEvent::ToolExecutionEnd { tool_call_id, .. } => {
                named = self.named.remove(tool_call_id).unwrap_or_default();
                if !crate::environment::GitSummary::wrote(event) {
                    return;
                }
            }
            AgentEvent::AgentEnd { .. } => {}
            _ => return,
        }
        let known: Vec<_> = (locked(&SERVICES).iter())
            .filter_map(|(_, _, service)| service.upgrade())
            .collect();
        for shared in known {
            LspService { shared }.wrote(&self.folder, &named);
        }
    }
}

impl LspService {
    /// Something under `folder` may have been written, and the files a call `named` were: the
    /// servers that work there are told.
    pub fn wrote(&self, folder: &Path, named: &[PathBuf]) {
        let slots = locked(&self.shared.slots).clone();
        if slots.is_empty() {
            return;
        }
        let folder = folder.canonicalize().unwrap_or_default();
        let named = named.iter().map(|path| yi_permission::resolve_links(path));
        let named: Vec<PathBuf> = named.collect();
        let near = |root: &Path| {
            let holds = root.starts_with(&folder) || folder.starts_with(root);
            holds || named.iter().any(|path| path.starts_with(root))
        };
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
                    look_soon(handle, root, language, &named);
                }
            }
        }
    }
}

/// Tells the server what moved, off the asker's thread, once for all the writes of one [`REST`].
fn look_soon(handle: &Handle, root: &Path, language: &LanguageRef, named: &[PathBuf]) {
    let mut pending = locked(&handle.soon);
    let waits = pending.is_some();
    let here = named.iter().filter(|path| path.starts_with(root)).cloned();
    pending.get_or_insert_default().extend(here);
    if waits {
        return;
    }
    let (soon, project) = (Arc::clone(&handle.soon), Arc::clone(&handle.project));
    let (to, root, language) = (handle.to.clone(), root.to_path_buf(), language.clone());
    let looking = std::thread::Builder::new().spawn(move || {
        let looked = locked(&project).looked;
        std::thread::sleep((looked + REST).saturating_duration_since(Instant::now()));
        // A write from here on is looked for again.
        let named = locked(&soon).take().unwrap_or_default();
        tell_changes(&mut locked(&project), &to, &root, &language, Some(&named));
    });
    if looking.is_err() {
        // The next write asks again; what this one named is looked for before the next question.
        *pending = None;
    }
}

/// Tells the server which files moved: before a `whole` question, and beside another at most every
/// few seconds. Gives what the server was told of by the question; none while an earlier look goes on.
pub(super) fn look_around(
    project: &Arc<Mutex<Project>>,
    to: &SyncSender<Event<Cmd>>,
    root: &Path,
    language: &LanguageRef,
    whole: bool,
) -> Option<Arc<files::Seen>> {
    if whole {
        let mut project = locked(project);
        tell_changes(&mut project, to, root, language, None);
        return Some(Arc::clone(&project.seen));
    }
    let due = |project: &Project| project.looked.elapsed() >= LOOK;
    let (told, looks) = {
        let project = project.try_lock().ok()?;
        (Arc::clone(&project.seen), due(&project))
    };
    if !looks {
        return Some(told);
    }
    let (project, to) = (Arc::clone(project), to.clone());
    let (root, language) = (root.to_path_buf(), language.clone());
    let _the_next_question_tries = std::thread::Builder::new().spawn(move || {
        let mut project = locked(&project);
        if due(&project) {
            tell_changes(&mut project, &to, &root, &language, None);
        }
    });
    Some(told)
}

/// `wrote` is there when something was written, with the files that a call named.
pub(super) fn tell_changes(
    project: &mut Project,
    to: &SyncSender<Event<Cmd>>,
    root: &Path,
    language: &LanguageRef,
    wrote: Option<&[PathBuf]>,
) {
    let now = files::project(root, language, project.most);
    let changes = files::changes(
        &project.seen,
        &now.seen,
        wrote.unwrap_or_default(),
        language,
    );
    (project.seen, project.looked) = (Arc::new(now.seen), Instant::now());
    *locked(&project.part) = now.part;
    // Incident: clangd kept "No problems" when a build wrote an include that git ignores, so it is
    // told of a save after every write, and knows itself what it includes.
    if !changes.is_empty() || (wrote.is_some() && language.saves()) {
        let _gone = to.send(Event::Cmd(Cmd::Changed(changes)));
    }
}
