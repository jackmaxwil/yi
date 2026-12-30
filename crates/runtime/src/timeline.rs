//! `_yi/history`: one file's changes merged from what is already recorded: the snapshots and
//! turns of every chat of the project, a person's saves, and git's commits.

use std::cell::OnceCell;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use yi_permission::{CatastrophicContext, ReadGate};
use yi_tools::{Checkpoints, Object};
use yi_types::draft::{MAX_DRAFT, changed_text_lines};
use yi_types::history::{HISTORY_PAGE, HistoryAsk, HistoryKind, HistoryResult, HistoryRow};
use yi_types::past::line_before;
use yi_types::url::{GIT, version_path, version_text};

use crate::retention::SNAPSHOTS_KEPT;

mod commits;
mod events;

pub(crate) use events::{record_at, title};
pub use events::{record_merge, record_save, record_saves};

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

/// A name of the file, and the moment it stopped being its name. Empty where the file under the
/// next name was another before then.
type Name = (String, u64);

/// A bound that ended a look back early, by its name, and the `[…]` row that says so.
struct Cut {
    limit: String,
    note: String,
}

struct Recorded {
    changes: Vec<Change>,
    names: Vec<Name>,
    cuts: Vec<Cut>,
    /// The file was made where others went away, and nothing says it was one of them.
    unsure: bool,
}

/// One change with the two contents it sits between; `None` is a file that was not there.
#[derive(Clone)]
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
    /// `file` under `top`, as git spells it first.
    names: Vec<String>,
    path: String,
    in_git: bool,
    gate: ReadGate,
    told: OnceCell<commits::Told>,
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
        let name = name.ok_or("the path is not UTF-8")?.to_owned();
        let mut timeline = Self {
            home: home.to_path_buf(),
            sessions: sessions.to_path_buf(),
            names: Vec::new(),
            in_git: git.is_some(),
            top,
            root,
            file,
            path,
            gate,
            told: OnceCell::new(),
        };
        if !name.is_ascii() {
            let composed = timeline.store()?.spelled(&name);
            timeline
                .names
                .extend((composed != name).then_some(composed));
        }
        timeline.names.push(name);
        Ok(timeline)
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
        let Recorded {
            mut changes,
            names,
            cuts,
            unsure,
        } = self.recorded()?;
        let mut notes: Vec<String> = cuts.into_iter().map(|cut| cut.note).collect();
        let recorded = !changes.is_empty();
        let committed = if self.in_git {
            self.commits(&names, &mut notes)
        } else {
            Vec::new()
        };
        let older = names.iter().skip(self.names.len());
        let followed = older.last().is_some_and(|(name, _)| !name.is_empty());
        let unsure = match committed.is_empty() {
            true => unsure || (!recorded && self.file.exists()),
            false => self.told().unsure && !followed,
        };
        if !recorded && committed.is_empty() && self.ignored() {
            notes.push(format!(
                "[… 0 of what Yi changed in {} is listed: git ignores it, so no snapshot holds it (.gitignore); a save made in an editor here is listed from then on]",
                self.path
            ));
        } else if unsure && notes.is_empty() {
            notes.push(format!(
                "[… its history begins here: {} is new under this name and no rename to it is known; what came before, if anything did, is under the old name]",
                self.path
            ));
        }
        for mut commit in committed {
            commit.row.at = committed_at(&commit, &changes);
            changes.push(commit);
        }
        // Invariant: stable, and the changes come last recorded first, so those of one moment do.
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
                    let lines = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
                    let (was, now) = (lines(&was), lines(&now));
                    change.row.added = Some(fresh(&was, &now));
                    change.row.removed = Some(fresh(&now, &was));
                }
                change.row.clone()
            })
            .collect()
    }

    fn ignored(&self) -> bool {
        let args = ["check-ignore", "-q", "--", &self.path];
        self.in_git && crate::lane::capture(&self.root, "git", &args, LOG_WAIT).is_ok()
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
        // Invariant: git reads `./` and `../` in a name as steps, which would pass the gate.
        let mut parts = Path::new(&path).components();
        let plain = parts.all(|part| matches!(part, Component::Normal(_)));
        if !hex || !plain || self.keeps(scheme, &path) {
            return Err(unknown());
        }
        let name = match scheme {
            GIT => format!("{id}^{{commit}}:{path}"),
            _ => format!("{id}:{path}"),
        };
        let find = |whole: bool| {
            let names = std::slice::from_ref(&name);
            let found = match scheme {
                "checkpoint" => (self.store()?.objects(names, whole)).map_err(|e| e.to_string()),
                GIT => crate::lane::hostgit::objects(&self.top, names, whole),
                _ => return Err(unknown()),
            };
            found.map(|mut found| found.remove(&name).filter(|object| !object.folder))
        };
        let gone = || match scheme {
            GIT => "git holds no such version of this file".to_owned(),
            _ => format!(
                "this version is gone: Yi keeps a file's old content {DAYS} days (SNAPSHOTS_KEPT)"
            ),
        };
        let size = find(false)?.ok_or_else(gone)?.size;
        if usize::try_from(size).map_or(true, |size| size > MAX_DRAFT) {
            return Err(format!(
                "this version is {size} bytes; one past {MAX_DRAFT} bytes (MAX_DRAFT) is not shown"
            ));
        }
        Ok(find(true)?.ok_or_else(gone)?.bytes)
    }

    /// Whether the file `path` of a version is kept from readers. A commit's paths are from the
    /// repository's top; a snapshot's from the folder it was taken in, this one or one above.
    fn keeps(&self, scheme: &str, path: &str) -> bool {
        let folders = self.root.ancestors().filter(|at| at.starts_with(&self.top));
        folders
            .filter(|at| scheme != GIT || *at == self.top)
            .any(|at| self.gate.denies(&at.join(path)))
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

    pub fn written(&self) -> Result<Written, String> {
        let Recorded {
            mut changes, cuts, ..
        } = self.recorded()?;
        changes.retain(|change| !change.row.elsewhere);
        changes.sort_by_key(|change| std::cmp::Reverse(change.row.at));
        let mut cut = cuts.into_iter().next().map(|cut| cut.limit);
        if changes.len() > WHY_ROWS {
            changes.truncate(WHY_ROWS);
            cut = Some(format!("WHY_ROWS {WHY_ROWS}"));
        }
        let mut read = 0_u64;
        let sides = |change: &Change| {
            [change.was.clone(), change.now.clone()]
                .into_iter()
                .flatten()
        };
        let fits = changes.iter().take_while(|change| {
            read = sides(change).fold(read, |read, side| read.saturating_add(side.size));
            read <= WHY_BYTES
        });
        let fits = fits.count();
        if fits < changes.len() {
            changes.truncate(fits);
            cut = Some(format!("WHY_BYTES {} MiB", WHY_BYTES >> 20));
        }
        let ids: HashSet<String> = changes.iter().flat_map(sides).map(|side| side.id).collect();
        let ids: Vec<String> = ids.into_iter().collect();
        let held = self.store()?.objects(&ids, true);
        let held = held.map_err(|error| error.to_string())?;
        let text = |side: &Option<Object>| match side {
            None => Ok(String::new()),
            Some(side) => {
                let bytes = held.get(&side.id).map(|held| held.bytes.clone());
                crate::draft::disk(bytes.unwrap_or_default()).map(|disk| disk.text)
            }
        };
        let read = |change: Change| Ok((text(&change.was)?, text(&change.now)?, change.row));
        let changes = changes
            .into_iter()
            .map(read)
            .collect::<Result<_, String>>()?;
        let disk = crate::draft::disk(self.on_disk()?.unwrap_or_default())?;
        Ok(Written {
            changes,
            cut,
            disk: disk.text,
        })
    }
}

/// What every recorded change of one file wrote, read once for all the lines asked about.
pub struct Written {
    /// Each change's text before and after it, newest first.
    changes: Vec<(String, String, HistoryRow)>,
    /// The bound that ended the look back before the first change, if one did.
    cut: Option<String>,
    disk: String,
}

impl Written {
    /// Whichever change wrote line `line`, from 1, of the file on disk: the line is carried back
    /// change by change to the one that added it. None where none did, and why that is not known.
    pub fn by(&self, line: u32) -> Result<Option<&HistoryRow>, String> {
        let Some(mut line) = usize::try_from(line)
            .ok()
            .and_then(|line| line.checked_sub(1))
        else {
            return Ok(None);
        };
        let mut seen = &self.disk;
        for (was, now, row) in &self.changes {
            // A line written between two of these changes is nobody's here.
            let Some(here) = line_before(now, seen, line) else {
                return Ok(None);
            };
            match line_before(was, now, here) {
                Some(back) => (line, seen) = (back, was),
                None => return Ok(Some(row)),
            }
        }
        let read = self.changes.len();
        match &self.cut {
            Some(cut) => Err(format!("Not known: looked back {read} changes ({cut})")),
            None => Ok(None),
        }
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
        .filter(|change| change.row.kind != HistoryKind::Commit)
        .filter(|change| second.contains(&change.row.at) && id(&change.now) == held);
    let last = wrote.map(|change| change.row.at).max();
    last.map_or(from, |last| last.saturating_add(1))
}

fn fresh(was: &[String], now: &[String]) -> u64 {
    if was.is_empty() {
        return u64::try_from(now.len()).unwrap_or(u64::MAX);
    }
    let runs = changed_text_lines(&was.join("\n"), now).1;
    let lines = runs.iter().map(ExactSizeIterator::len).sum::<usize>();
    u64::try_from(lines).unwrap_or(u64::MAX)
}

pub(crate) fn address(scheme: &str, id: &str, path: &str) -> String {
    format!("{scheme}://{id}/{}", version_text(path))
}

/// `name`, a file under a repository's top, as a tree taken at `offset` under it holds it.
fn within(offset: &Path, name: &str) -> Option<String> {
    let under = Path::new(name).strip_prefix(offset).ok()?;
    under.to_str().map(str::to_owned)
}
