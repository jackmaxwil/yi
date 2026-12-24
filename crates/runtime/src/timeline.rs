//! `_yi/history`: one file's changes merged from what is already recorded: the snapshots and
//! turns of every chat of the project, a person's saves, and git's commits.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use yi_permission::{CatastrophicContext, ReadGate};
use yi_tools::{Checkpoints, Object};
use yi_types::draft::MAX_DRAFT;
use yi_types::history::{HISTORY_PAGE, HistoryAsk, HistoryResult, HistoryRow};
use yi_types::url::{GIT, version_path, version_text};

use crate::retention::SNAPSHOTS_KEPT;

mod commits;
mod events;

pub use events::record_save;

/// Commits one list reads, and the longest git may take to find them.
const COMMITS: usize = 1_000;
const LOG_WAIT: Duration = Duration::from_secs(20);
/// Chats one list reads, newest first.
const CHATS: usize = 2_000;
/// Renames followed back through snapshots, where git's log has none to follow.
const RENAMES: usize = 8;
/// A version past this is listed without its `+` and `-` counts.
const COUNTED: u64 = 256 << 10;
/// Rows read back, and the bytes they may hold, to find who wrote one uncommitted line.
const WHY_ROWS: usize = 200;
const WHY_BYTES: u64 = 32 << 20;

const DAYS: u64 = SNAPSHOTS_KEPT.as_secs() / (24 * 3600);

/// What one list may read, so a test can meet a bound without a repository of its size.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub commits: usize,
    pub chats: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            commits: COMMITS,
            chats: CHATS,
        }
    }
}

/// One change with the two contents it sits between; `None` is a file that was not there.
struct Change {
    row: HistoryRow,
    was: Option<Object>,
    now: Option<Object>,
}

/// Where a file is, and where its past is kept.
pub struct Timeline {
    home: PathBuf,
    sessions: PathBuf,
    /// The folder a name in git is under: the repository's top, or the project outside git.
    top: PathBuf,
    /// The folder the file was asked about under.
    root: PathBuf,
    file: PathBuf,
    /// `file` under `top`, and under `root`.
    name: String,
    path: String,
    in_git: bool,
    gate: ReadGate,
    limits: Limits,
}

impl Timeline {
    pub fn new(home: &Path, sessions: &Path, root: &Path, path: &str) -> Result<Self, String> {
        let (file, path) = crate::draft::placed(root, path)?;
        let gate = ReadGate::new(&CatastrophicContext::detect(root));
        if gate.denies(&file) {
            return Err(format!("{path} is kept from every reader here"));
        }
        let root = root.canonicalize().map_err(|error| error.to_string())?;
        let git = yi_tools::git_root(&root);
        let top = git.as_ref().unwrap_or(&root).clone();
        let name = file.strip_prefix(&top).ok().and_then(Path::to_str);
        Ok(Self {
            home: home.to_path_buf(),
            sessions: sessions.to_path_buf(),
            name: name.ok_or("the path is not UTF-8")?.to_owned(),
            in_git: git.is_some(),
            limits: Limits::default(),
            top,
            root,
            file,
            path,
            gate,
        })
    }

    #[must_use]
    pub fn within(self, limits: Limits) -> Self {
        Self { limits, ..self }
    }

    pub fn answer(&self, ask: HistoryAsk) -> Result<HistoryResult, String> {
        let result = match ask {
            HistoryAsk::List { after } => self.list(after.as_deref())?,
            HistoryAsk::Compare { was, now } => self.compare(was.as_deref(), now.as_deref())?,
            HistoryAsk::Text { version } => HistoryResult {
                text: Some(self.text(&version)?),
                ..HistoryResult::default()
            },
        };
        Ok(HistoryResult {
            path: self.path.clone(),
            ..result
        })
    }

    fn store(&self) -> Result<Checkpoints, String> {
        let root = crate::checkpoint::checkpoint_root(&self.home);
        Checkpoints::open(&root, &self.root).map_err(|error| error.to_string())
    }

    fn list(&self, after: Option<&str>) -> Result<HistoryResult, String> {
        let mut notes = Vec::new();
        let (mut changes, names) = self.recorded(&mut notes)?;
        let recorded = !changes.is_empty();
        let committed = if self.in_git {
            self.commits(&names, &mut notes)
        } else {
            Vec::new()
        };
        if !recorded && committed.is_empty() && self.ignored() {
            notes.push(format!(
                "[… 0 of what Yi changed in {} is listed: git ignores it, so no snapshot holds it (.gitignore); a save made in an editor here is listed from then on]",
                self.path
            ));
        }
        for mut commit in committed {
            commit.row.at = committed_at(&commit, &changes);
            changes.push(commit);
        }
        // Invariant: stable, so changes of one moment keep the order they were recorded in.
        changes.sort_by_key(|change| std::cmp::Reverse(change.row.at));
        let total = changes.len();
        let from = match after {
            None => 0,
            Some(id) => (changes.iter().position(|change| change.row.id == id))
                .map(|at| at.saturating_add(1))
                .ok_or("the row this page follows is no longer listed; ask from the top")?,
        };
        let page = changes.iter_mut().skip(from).take(HISTORY_PAGE);
        let page: Vec<&mut Change> = page.collect();
        let more = from.saturating_add(page.len()) < total;
        let rows = self.counted(page);
        Ok(HistoryResult {
            next: rows.last().filter(|_| more).map(|row| row.id.clone()),
            rows,
            total: u64::try_from(total).unwrap_or(u64::MAX),
            notes,
            ..HistoryResult::default()
        })
    }

    /// The rows with their `+` and `-` counts, read together: a commit carries git's own.
    fn counted(&self, page: Vec<&mut Change>) -> Vec<HistoryRow> {
        let sides = |change: &Change| [change.was.clone(), change.now.clone()];
        let small = |object: &Object| object.size <= COUNTED;
        let uncounted = page.iter().filter(|change| change.row.added.is_none());
        let ids: HashSet<String> = uncounted
            .filter(|change| sides(change).iter().flatten().all(small))
            .flat_map(|change| sides(change).into_iter().flatten().map(|side| side.id))
            .collect();
        let ids: Vec<String> = ids.into_iter().collect();
        let held = self.store().and_then(|store| {
            let held = store.objects(&ids, true);
            held.map_err(|error| error.to_string())
        });
        let held = held.unwrap_or_default();
        let text = |side: &Option<Object>| match side {
            None => Some(String::new()),
            Some(side) => String::from_utf8(held.get(&side.id)?.bytes.clone())
                .ok()
                .filter(|text| !text.contains('\0')),
        };
        page.into_iter()
            .map(|change| {
                if change.row.added.is_none()
                    && let (Some(was), Some(now)) = (text(&change.was), text(&change.now))
                {
                    let (added, removed) = yi_tools::patch(&was, &now, &self.file).stats();
                    (change.row.added, change.row.removed) = (Some(added), Some(removed));
                }
                change.row.clone()
            })
            .collect()
    }

    fn ignored(&self) -> bool {
        let args = ["check-ignore", "-q", "--", &self.name];
        self.in_git && crate::lane::capture(&self.top, "git", &args, LOG_WAIT).is_ok()
    }

    /// The bytes one address names, and the size alone of one too large to show.
    fn bytes(&self, version: &str) -> Result<Vec<u8>, String> {
        let unknown = || format!("{version} names no version of a file");
        let (scheme, rest) = version.split_once("://").ok_or_else(unknown)?;
        if scheme == "local" {
            return self.on_disk().map(Option::unwrap_or_default);
        }
        let (id, path) = rest.split_once('/').ok_or_else(unknown)?;
        let hex = id.len() >= 40 && id.chars().all(|c| c.is_ascii_hexdigit());
        let path = version_path(path);
        if !hex || self.gate.denies(&self.top.join(&path)) {
            return Err(unknown());
        }
        let names = [format!("{id}:{path}"), id.to_owned()];
        let find = |whole: bool, names: &[String]| {
            match scheme {
                "checkpoint" => self.store()?.objects(names, whole),
                GIT => yi_tools::repo_objects(&self.top, names, whole),
                _ => return Err(unknown()),
            }
            .map_err(|error| error.to_string())
        };
        let found = find(false, &names)?;
        // The path in that tree, else content kept by itself, whose id is all there is to ask.
        let object = names.iter().find_map(|name| found.get(name));
        let object = object.filter(|object| !object.folder);
        let gone = || match scheme {
            GIT => "git holds no such version of this file".to_owned(),
            _ => format!(
                "this version is gone: Yi keeps a file's old content {DAYS} days (SNAPSHOTS_KEPT)"
            ),
        };
        let object = object.ok_or_else(gone)?;
        if usize::try_from(object.size).map_or(true, |size| size > MAX_DRAFT) {
            let size = object.size;
            return Err(format!(
                "this version is {size} bytes; one past {MAX_DRAFT} bytes (MAX_DRAFT) is not shown"
            ));
        }
        let whole = find(true, std::slice::from_ref(&object.id))?;
        let object = whole.into_values().next().ok_or_else(gone)?;
        Ok(object.bytes)
    }

    fn on_disk(&self) -> Result<Option<Vec<u8>>, String> {
        crate::draft::bytes(&self.gate, &self.file)
    }

    fn compare(&self, was: Option<&str>, now: Option<&str>) -> Result<HistoryResult, String> {
        let side = |version: Option<&str>| match version {
            None => Ok(Vec::new()),
            Some(version) => self.bytes(version),
        };
        let (was, now) = (side(was)?, side(now)?);
        let sizes = (was.len(), now.len());
        let (Ok(was), Ok(now)) = (crate::draft::disk(was), crate::draft::disk(now)) else {
            return Ok(HistoryResult {
                notes: vec![format!(
                    "[… 0 lines shown: this is not text; it was {} bytes and became {} bytes]",
                    sizes.0, sizes.1
                )],
                ..HistoryResult::default()
            });
        };
        let patch = yi_tools::patch(&was.text, &now.text, Path::new(&self.path));
        Ok(HistoryResult {
            patch: Some(patch.as_str().to_owned()),
            ..HistoryResult::default()
        })
    }

    /// One version as an editor of the file holds it: `\n` ends where the file is there to say
    /// how a save ends its lines, every byte as it was where it is gone.
    fn text(&self, version: &str) -> Result<String, String> {
        let bytes = self.bytes(version)?;
        if self.on_disk()?.is_some() {
            return crate::draft::disk(bytes).map(|disk| disk.text);
        }
        crate::draft::disk(bytes.clone())?;
        String::from_utf8(bytes).map_err(|error| error.to_string())
    }

    /// Whichever change recorded here wrote line `line` of the file as it is on disk: the line is
    /// carried back change by change to the one that added it. None where none did.
    #[must_use]
    pub fn wrote(&self, line: u32) -> Option<HistoryRow> {
        let (mut changes, _) = self.recorded(&mut Vec::new()).ok()?;
        changes.retain(|change| !change.row.elsewhere);
        changes.sort_by_key(|change| std::cmp::Reverse(change.row.at));
        let mut left = WHY_BYTES;
        changes.truncate(WHY_ROWS);
        let size = |side: &Option<Object>| side.as_ref().map_or(0, |side| side.size);
        let fits = changes.iter().take_while(|change| {
            let both = size(&change.was).saturating_add(size(&change.now));
            let fits = both <= left;
            left = left.saturating_sub(both);
            fits
        });
        let read: Vec<&Change> = fits.collect();
        let sides = |change: &&Change| [change.was.clone(), change.now.clone()];
        let ids = read.iter().flat_map(sides).flatten().map(|side| side.id);
        let ids: HashSet<String> = ids.collect();
        let ids: Vec<String> = ids.into_iter().collect();
        let held = self.store().ok()?.objects(&ids, true).ok()?;
        let text = |side: &Option<Object>| match side {
            None => Some(String::new()),
            Some(side) => {
                let bytes = held.get(&side.id)?.bytes.clone();
                crate::draft::disk(bytes).ok().map(|disk| disk.text)
            }
        };
        let mut line = u64::from(line);
        let mut seen = crate::draft::disk(self.on_disk().ok()??).ok()?.text;
        for change in read {
            let (was, now) = (text(&change.was)?, text(&change.now)?);
            // A line written between two of these changes is nobody's here.
            line = carried(&now, &seen, line)?;
            match carried(&was, &now, line) {
                Some(back) => (line, seen) = (back, was),
                None => return Some(change.row.clone()),
            }
        }
        None
    }
}

/// When a commit was made among `changes`. Git stamps it to the second: just after the change of
/// that second that wrote what it holds, else before them all.
fn committed_at(commit: &Change, changes: &[Change]) -> u64 {
    let id = |side: &Option<Object>| side.as_ref().map(|side| side.id.clone());
    let (from, held) = (commit.row.at, id(&commit.now));
    let second = from..=from.saturating_add(999);
    let wrote = changes
        .iter()
        .filter(|change| second.contains(&change.row.at) && id(&change.now) == held);
    let last = wrote.map(|change| change.row.at).max();
    last.map_or(from, |last| last.saturating_add(1))
}

/// Where line `line` of `now` was in `was`, if it was there.
fn carried(was: &str, now: &str, line: u64) -> Option<u64> {
    if was == now {
        return Some(line);
    }
    let (places, _) = yi_tools::line_map(was, now);
    let at = places.iter().position(|place| *place == Some(line))?;
    u64::try_from(at).ok()?.checked_add(1)
}

fn address(scheme: &str, id: &str, path: &str) -> String {
    format!("{scheme}://{id}/{}", version_text(path))
}

/// `name`, a file under a repository's top, as a tree taken at `offset` under it holds it.
fn within(offset: &Path, name: &str) -> Option<String> {
    let under = Path::new(name).strip_prefix(offset).ok()?;
    under.to_str().map(str::to_owned)
}
