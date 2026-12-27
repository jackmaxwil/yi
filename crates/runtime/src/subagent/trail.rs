use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};

use serde_json::{Map, Value};

use yi_types::subagent::{
    CHILD_ENTRY, ChildContract, ChildEnded, ChildId, ChildSpawned, ChildTrail,
};

use crate::session::AgentSession;

/// How many ended children a refusal names.
const ENDED_NAMES: usize = 12;

impl super::SubagentHost {
    /// The kernel whose running cell a spawn records as the cell that spawned the child.
    pub fn attach_kernel(&self, kernel: &Arc<crate::kernel::KernelService>) {
        self.kernel.get_or_init(|| Arc::downgrade(kernel));
    }

    pub(super) fn spawning_cell(&self) -> Option<String> {
        if crate::kernel::client::from_client() {
            return None;
        }
        let kernel = self.kernel.get()?.upgrade()?;
        kernel.running_cell.lock().ok()?.clone()
    }

    pub(super) fn children_dir(&self) -> PathBuf {
        self.own_dir().map_or_else(
            || self.options.parent_session_dir.clone(),
            |dir| dir.join("children"),
        )
    }

    /// This session's own directory; `None` for a session kept in no file.
    pub(super) fn own_dir(&self) -> Option<PathBuf> {
        if self.options.depth > 0 {
            return Some(self.options.parent_session_dir.clone());
        }
        let file = self.parent_file()?;
        (file.extension().is_some_and(|ext| ext == "jsonl")).then(|| file.with_extension(""))
    }

    pub(super) fn parent_file(&self) -> Option<PathBuf> {
        let store = (self.options.store)()?;
        yi_session::lock_session(&store).file_path().cloned()
    }

    pub(super) fn parent_id(&self) -> Option<String> {
        let store = (self.options.store)()?;
        Some(yi_session::lock_session(&store).metadata().id.clone())
    }

    pub(super) fn trail_admission(
        &self,
        (name, id, child): (&str, &str, &AgentSession),
        (brief, description): (&str, Option<&str>),
        (role, standing): (Option<super::reader::Role>, &super::Standing),
        contract: &ChildContract,
    ) -> (Option<PathBuf>, super::record::ChildRows) {
        let session_id = child.store().and_then(|store| {
            let store = yi_session::lock_session(&store);
            store
                .file_path()
                .is_some()
                .then(|| store.metadata().id.clone())
        });
        let role = match (standing, role) {
            (super::Standing::Service(_), _) => "service",
            (_, Some(super::reader::Role::Reader)) => "reader",
            (_, Some(super::reader::Role::Worker)) => "worker",
            (_, Some(super::reader::Role::Supervisor)) => "supervisor",
            _ => "root",
        };
        let task = super::record::preview(description.unwrap_or(brief), name);
        let trail = self.trail_spawned((name, id, child), brief, (role, &task), contract);
        (trail, super::record::ChildRows::new(session_id, role, task))
    }

    pub(super) fn contract(
        &self,
        kwargs: &Map<String, Value>,
        (model, effort, ..): &super::build::Cast,
    ) -> ChildContract {
        let mut kwargs = kwargs.clone();
        kwargs.retain(|key, _| !matches!(key.as_str(), "context" | "context_chars" | "readers"));
        ChildContract {
            kwargs,
            model: super::models::selector_of(model),
            thinking: effort.to_string(),
            cwd: self.options.cwd.to_string_lossy().into_owned(),
        }
    }

    fn trail_spawned(
        &self,
        (name, id, child): (&str, &str, &AgentSession),
        brief: &str,
        (role, task): (&str, &str),
        contract: &ChildContract,
    ) -> Option<PathBuf> {
        let parent = (self.options.store)()?;
        let parent_file = yi_session::lock_session(&parent).file_path().cloned()?;
        let (file, session) = {
            let store = child.store()?;
            let store = yi_session::lock_session(&store);
            (store.file_path().cloned()?, store.metadata().id.clone())
        };
        let path = file.strip_prefix(parent_file.parent()?).ok()?;
        journal(
            &parent,
            &ChildTrail::Spawned(ChildSpawned {
                name: name.to_owned(),
                id: ChildId(id.to_owned()),
                session,
                path: path.to_string_lossy().into_owned(),
                brief: crate::fetch::content_hash(brief),
                spawned_by: self.spawning_cell(),
                role: Some(role.to_owned()),
                task: Some(task.to_owned()),
                contract: Some(contract.clone()),
            }),
        );
        Some(parent_file)
    }

    pub(crate) fn trail_ended(&self, spawned_in: Option<&PathBuf>, line: ChildEnded) {
        let Some(store) = (self.options.store)() else {
            return;
        };
        if spawned_in.is_none() || yi_session::lock_session(&store).file_path() != spawned_in {
            return;
        }
        journal(&store, &ChildTrail::Ended(line));
    }

    pub fn trail(&self, name: &str) -> Option<PathBuf> {
        Some(self.last_spawned(name)?.1)
    }

    /// The names a refusal adds to the roster's: children a follow-up builds again. Takes no roster
    /// lock, since its caller holds it.
    pub(crate) fn ended_names(&self, held: &[&str]) -> String {
        let base = self
            .parent_file()
            .and_then(|file| Some(file.parent()?.to_path_buf()));
        let (Some(store), Some(base)) = ((self.options.store)(), base) else {
            return String::new();
        };
        let rows = lines(&yi_session::lock_session(&store));
        let mut seen: Vec<&str> = held.to_vec();
        let mut names: Vec<&str> = Vec::new();
        for row in &rows {
            if let ChildTrail::Spawned(line) = row
                && !seen.contains(&line.name.as_str())
            {
                seen.push(&line.name);
                if self.continuable(line, &base.join(&line.path)).is_ok() {
                    names.push(&line.name);
                }
            }
        }
        let all = names.len();
        let cut = match all > ENDED_NAMES {
            true => format!(
                " [{ENDED_NAMES} of {all}, ENDED_NAMES={ENDED_NAMES}: grep \"spawned\" with path=history://self]"
            ),
            false => String::new(),
        };
        names.truncate(ENDED_NAMES);
        match all {
            0 => String::new(),
            _ => format!(
                "; ended, and a follow-up starts them again: {}{cut}",
                names.join(", ")
            ),
        }
    }

    /// The newest spawn line of a child of this session, by name or id, and its transcript.
    pub(super) fn last_spawned(&self, name: &str) -> Option<(ChildSpawned, PathBuf)> {
        let base = self.parent_file()?.parent()?.to_path_buf();
        let store = (self.options.store)()?;
        let line = spawned(&yi_session::lock_session(&store), name)?;
        let path = base.join(&line.path);
        Some((line, path))
    }
}

/// The last child `name` (or id) that `store`'s trail records as spawned: a name is free again
/// once its child is deleted, so an earlier line may name another child.
pub(crate) fn spawned(store: &yi_session::SessionStore, name: &str) -> Option<ChildSpawned> {
    lines(store).into_iter().find_map(|line| match line {
        ChildTrail::Spawned(line) if line.name == name || line.id.as_str() == name => Some(line),
        _ => None,
    })
}

/// How each session of the child `id` ended, the newest first.
pub(super) fn endings(store: &yi_session::SessionStore, id: &ChildId) -> Vec<ChildEnded> {
    let ended = lines(store).into_iter().filter_map(|line| match line {
        ChildTrail::Ended(line) if line.id == *id => Some(line),
        _ => None,
    });
    ended.collect()
}

fn lines(store: &yi_session::SessionStore) -> Vec<ChildTrail> {
    let query = yi_session::EntryQuery {
        custom_type: Some(CHILD_ENTRY.to_owned()),
        ..Default::default()
    };
    let entries = store.find_entries(&query).unwrap_or_default();
    let read = |entry| match entry {
        yi_types::entry::Entry::Custom { data, .. } => serde_json::from_value(data?).ok(),
        _ => None,
    };
    entries.into_iter().filter_map(read).collect()
}

fn journal(store: &yi_session::SharedSession, line: &ChildTrail) {
    let Ok(data) = serde_json::to_value(line) else {
        return;
    };
    let _a_refused_line_never_blocks_a_child =
        yi_session::lock_session(store).append_custom("main", CHILD_ENTRY, Some(data));
}

/// Reaped children's transcripts held open; a hundred-child swarm pinned every store before.
const KEPT_OPEN: usize = 4;

/// Invariant: at most one live store per reaped child, so an inbox write and a history read
/// never append through two instances of one file.
#[derive(Default)]
pub(crate) struct Kept(Mutex<Vec<KeptChild>>);

struct KeptChild {
    name: String,
    file: Option<PathBuf>,
    live: Weak<Mutex<yi_session::SessionStore>>,
    held: Option<yi_session::SharedSession>,
}

impl Kept {
    pub(crate) fn keep(&self, name: String, store: yi_session::SharedSession) {
        let file = yi_session::lock_session(&store).file_path().cloned();
        let held = file.is_none().then(|| Arc::clone(&store));
        let live = Arc::downgrade(&store);
        let Ok(mut children) = self.0.lock() else {
            return;
        };
        children.retain(|child| child.name != name);
        children.push(KeptChild {
            name,
            file,
            live,
            held,
        });
        trim(&mut children);
    }

    /// Reaping pins no file-backed child; a read reopens it under this lock, and then it stays,
    /// most recently used last, until the cap releases the oldest.
    pub(crate) fn get(&self, name: &str) -> Option<yi_session::SharedSession> {
        let mut children = self.0.lock().ok()?;
        let at = children.iter().position(|child| child.name == name)?;
        let child = children.get_mut(at)?;
        let store = if let Some(store) = child.held.clone() {
            store
        } else if let Some(store) = child.live.upgrade() {
            store
        } else {
            let file = child.file.clone()?;
            let store = yi_session::open_shared(&file)?;
            child.live = Arc::downgrade(&store);
            store
        };
        child.held = Some(Arc::clone(&store));
        let child = children.remove(at);
        children.push(child);
        trim(&mut children);
        Some(store)
    }
}

/// Most recently used children sit last; a file-backed one past the cap lets its store go.
fn trim(children: &mut [KeptChild]) {
    let mut open = 0;
    for child in children
        .iter_mut()
        .rev()
        .filter(|child| child.file.is_some())
    {
        open += usize::from(child.held.is_some());
        if open > KEPT_OPEN {
            child.held = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Outcome = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn kept_children_are_not_pinned_and_reopen_once_from_their_file() -> Outcome {
        let root = crate::scratch::Scratch::new("yi-kept-transcripts")?;
        let mut repo = yi_session::JsonlRepo::new(root.to_path_buf(), "/work");
        let kept = Kept::default();
        let mut first = Weak::new();
        let mut last = Weak::new();
        for n in 0..5 {
            let options = yi_session::CreateOptions {
                id: None,
                parent_session_id: None,
                metadata: None,
            };
            let store = yi_session::SessionRepo::create(&mut repo, options)?;
            if n == 0 {
                first = Arc::downgrade(&store);
            }
            if n == 4 {
                last = Arc::downgrade(&store);
            }
            kept.keep(format!("child-{n}"), store);
        }
        assert!(
            first.upgrade().is_none(),
            "a kept child's store stayed resident with no reader"
        );
        assert!(
            last.upgrade().is_none(),
            "the most recently reaped child's store stayed resident with no reader"
        );
        let reopened = kept.get("child-0").ok_or("child-0 not reopened")?;
        let again = kept.get("child-0").ok_or("child-0 lost")?;
        assert!(
            Arc::ptr_eq(&reopened, &again),
            "two live stores for one file"
        );
        yi_session::lock_session(&reopened).append_custom("main", "inbox", None)?;
        yi_session::lock_session(&again).append_custom("main", "inbox", None)?;
        let file = yi_session::lock_session(&again)
            .file_path()
            .cloned()
            .ok_or("no file")?;
        let query = yi_session::EntryQuery {
            custom_type: Some("inbox".to_owned()),
            ..Default::default()
        };
        let reloaded = yi_session::load_session(&file)?;
        assert_eq!(reloaded.find_entries(&query)?.len(), 2);
        Ok(())
    }

    #[test]
    fn kept_open_children_release_the_oldest_past_the_cap() -> Outcome {
        let root = crate::scratch::Scratch::new("yi-kept-cap")?;
        let mut repo = yi_session::JsonlRepo::new(root.to_path_buf(), "/work");
        let kept = Kept::default();
        for n in 0..5 {
            let options = yi_session::CreateOptions {
                id: None,
                parent_session_id: None,
                metadata: None,
            };
            let store = yi_session::SessionRepo::create(&mut repo, options)?;
            kept.keep(format!("child-{n}"), store);
        }
        let oldest = Arc::downgrade(&kept.get("child-0").ok_or("child-0 not reopened")?);
        for n in 1..=4 {
            kept.get(&format!("child-{n}")).ok_or("not reopened")?;
        }
        assert!(
            oldest.upgrade().is_none(),
            "a file past the cap stayed held"
        );
        let newest = Arc::downgrade(&kept.get("child-4").ok_or("child-4 not reopened")?);
        assert!(
            newest.upgrade().is_some(),
            "the most recent child was released"
        );
        Ok(())
    }

    #[test]
    fn a_failed_reopen_keeps_the_child_for_the_next_read() -> Outcome {
        let root = crate::scratch::Scratch::new("yi-kept-reopen")?;
        let mut repo = yi_session::JsonlRepo::new(root.to_path_buf(), "/work");
        let kept = Kept::default();
        let options = yi_session::CreateOptions {
            id: None,
            parent_session_id: None,
            metadata: None,
        };
        let store = yi_session::SessionRepo::create(&mut repo, options)?;
        yi_session::lock_session(&store).append_custom("main", "inbox", None)?;
        let file = yi_session::lock_session(&store)
            .file_path()
            .cloned()
            .ok_or("no file")?;
        kept.keep("child".to_owned(), store);
        let aside = file.with_extension("aside");
        std::fs::rename(&file, &aside)?;
        assert!(kept.get("child").is_none(), "a missing file reopened");
        std::fs::rename(&aside, &file)?;
        assert!(
            kept.get("child").is_some(),
            "a failed reopen dropped the child"
        );
        Ok(())
    }
}
