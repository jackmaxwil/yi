//! What Yi keeps under its home and when an unused entry goes. Each row judges an entry by
//! liveness first and age second; an entry whose liveness cannot be read is kept.
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

mod lanes;
mod litter;
mod session;

pub use lanes::size;
pub use lanes::{branches, images, stranded};
pub(crate) use litter::verify_dir;
pub use session::{Board, delete_session, transcripts_size};

const DAY: Duration = Duration::from_secs(24 * 3600);
const ORPHAN_AFTER: Duration = Duration::from_secs(7 * 24 * 3600);
pub(crate) const SNAPSHOTS_KEPT: Duration = Duration::from_secs(30 * 24 * 3600);
const SWEEP_EVERY: Duration = Duration::from_secs(3600);
const DONE: &str = "done";
const STAMP: &str = ".yi/retention.stamp";
/// When the rows that read every transcript or ask git about each tree last ran.
const DAILY: &str = ".yi/retention.day";
const LOCK: &str = ".yi/retention.flock";
const TOMB: &str = ".gone";
/// A project whose nearest surviving ancestor is one of these sat on a volume now unmounted.
const MOUNT_ROOTS: [&str; 4] = ["/Volumes", "/mnt", "/media", "/run/media"];
const USER_MOUNTS: [&str; 2] = ["/media", "/run/media"];

enum Fate {
    Keep,
    /// Renamed aside, then deleted.
    Remove,
    /// Removed by the row's own `act`, which looks again under the lock that guards the entry.
    Act,
    /// Shrunk in place by `act`; the entry stays.
    Trim,
}

impl Fate {
    fn remove_if(go: bool) -> Self {
        if go { Self::Remove } else { Self::Keep }
    }

    fn act_if(go: bool) -> Self {
        if go { Self::Act } else { Self::Keep }
    }
}

/// One sweep's home, and what its rows ask for at most once.
struct Home<'a> {
    at: &'a Path,
    ids: OnceCell<Option<HashSet<String>>>,
    programs: OnceCell<Option<String>>,
}

impl<'a> Home<'a> {
    fn new(at: &'a Path) -> Self {
        Self {
            at,
            ids: OnceCell::new(),
            programs: OnceCell::new(),
        }
    }

    fn sessions(&self) -> PathBuf {
        self.at.join(".yi/sessions")
    }

    /// Whether every transcript was read and none is `id`'s.
    fn has_no_transcript(&self, id: &str) -> bool {
        (self
            .ids
            .get_or_init(|| session::transcript_ids(&self.sessions()))
            .as_ref())
        .is_some_and(|ids| !ids.contains(id))
    }

    /// Whether the process list was read and no command names a file under `dir`.
    fn runs_nothing_in(&self, dir: &Path) -> bool {
        (self
            .programs
            .get_or_init(yi_kernel::running_commands)
            .as_ref())
        .is_some_and(|all| !all.contains(&format!("{}/", dir.display())))
    }
}

struct Row {
    store: &'static str,
    daily: bool,
    list: fn(&Path) -> Vec<PathBuf>,
    judge: fn(&Home<'_>, &Path, Duration) -> Fate,
    act: fn(&Home<'_>, &Path) -> Result<(), String>,
}

/// A row judged by its entries alone.
const PLAIN: Row = Row {
    store: "",
    daily: false,
    list: |_| Vec::new(),
    judge: |_, _, _| Fate::Keep,
    act: |_, _| Ok(()),
};

const ROWS: [Row; 16] = [
    Row {
        store: "checkpoints",
        list: |home| folders(&crate::checkpoint::checkpoint_root(home)),
        judge: |_, dir, idle| checkpoint_fate(dir, idle),
        act: |_, dir| trim_checkpoint(dir),
        ..PLAIN
    },
    Row {
        store: "forks",
        list: lanes::forks,
        judge: |_, path, idle| lanes::fork_fate(path, idle),
        act: |home, tree| {
            crate::lane::fork::reclaim(home.at, tree).map_err(|error| error.to_string())
        },
        ..PLAIN
    },
    Row {
        store: "browser profiles",
        list: |home| folders(&yi_browser::profile_root(home)),
        judge: |_, dir, idle| profile_fate(dir, idle),
        ..PLAIN
    },
    Row {
        store: "drafts",
        list: |home| folders(&crate::draft::drafts_dir(home)),
        judge: |_, dir, idle| {
            Fate::act_if(idle > SNAPSHOTS_KEPT && crate::draft::is_in_its_file(dir))
        },
        act: |home, dir| crate::draft::drop_if_in_its_file(home.at, dir),
        ..PLAIN
    },
    Row {
        store: "git notes",
        list: |home| folders(&home.join(yi_tools::HOST_NOTES)),
        judge: |_, _, idle| Fate::remove_if(idle > SNAPSHOTS_KEPT),
        ..PLAIN
    },
    Row {
        store: "drawn pages",
        list: |home| folders(&home.join(".yi/visuals")),
        judge: |_, _, idle| Fate::remove_if(idle > SNAPSHOTS_KEPT),
        ..PLAIN
    },
    Row {
        store: "language server caches",
        list: |home| folders(&home.join(".yi/cache/lsp")),
        judge: |_, dir, idle| Fate::act_if(idle > SNAPSHOTS_KEPT && is_free(dir)),
        act: |_, dir| remove_free(dir),
        ..PLAIN
    },
    Row {
        store: "tool versions",
        list: litter::versions,
        judge: |home, dir, idle| {
            Fate::remove_if(
                idle > SNAPSHOTS_KEPT && litter::is_superseded(dir) && home.runs_nothing_in(dir),
            )
        },
        ..PLAIN
    },
    Row {
        store: "exports",
        list: |home| files(&home.join(".yi/exports")),
        judge: |_, _, idle| Fate::remove_if(idle > crate::settings::EXPORT_KEPT),
        ..PLAIN
    },
    Row {
        store: "traces",
        list: |home| entries(&home.join(".yi/traces")),
        judge: |_, path, _| Fate::remove_if(untouched(path) > SNAPSHOTS_KEPT),
        ..PLAIN
    },
    Row {
        store: "debug builds",
        list: |home| entries(&home.join(".yi/debug/built")),
        judge: |_, path, _| Fate::remove_if(untouched(path) > SNAPSHOTS_KEPT),
        ..PLAIN
    },
    Row {
        store: "leftovers of dead processes",
        list: litter::left,
        judge: |_, path, idle| Fate::remove_if(idle > SWEEP_EVERY && litter::is_orphaned(path)),
        ..PLAIN
    },
    Row {
        store: "session folders",
        daily: true,
        list: |home| session::sides(&home.join(".yi/sessions")),
        judge: session::side_fate,
        act: session::drop_side,
    },
    Row {
        store: "sessions of dead processes",
        daily: true,
        list: |home| session::of_processes(&home.join(".yi/sessions")),
        judge: |_, dir, _| session::process_fate(dir),
        act: |_, dir| session::drop_process(dir),
    },
    Row {
        store: "staging lanes",
        daily: true,
        list: lanes::staging,
        judge: |home, slot, _| Fate::act_if(lanes::staged(home.at, slot).is_some()),
        act: |home, slot| lanes::drop_staged(home.at, slot),
    },
    Row {
        store: "lane slots",
        daily: true,
        list: lanes::slots,
        judge: |home, slot, _| {
            Fate::act_if(crate::lane::Pool::retire_slot(home.at, slot, true).is_ok())
        },
        act: |home, slot| crate::lane::Pool::retire_slot(home.at, slot, false),
    },
];

fn entries(dir: &Path) -> Vec<PathBuf> {
    let read = std::fs::read_dir(dir).into_iter().flatten().flatten();
    read.map(|entry| entry.path()).collect()
}

/// Real folders, never a link to one.
fn folders(dir: &Path) -> Vec<PathBuf> {
    let real = |path: &PathBuf| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    entries(dir).into_iter().filter(real).collect()
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let real = |path: &PathBuf| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file());
    entries(dir).into_iter().filter(real).collect()
}

/// Zero for a time that cannot be read or is ahead of the clock, which keeps the entry.
fn idle(path: &Path) -> Duration {
    let at = std::fs::symlink_metadata(path).and_then(|meta| meta.modified());
    at.ok().and_then(|at| at.elapsed().ok()).unwrap_or_default()
}

/// How long nothing was written in `path` or in the folders right under it: a file rewritten in
/// place moves its own time and not its folder's.
fn untouched(path: &Path) -> Duration {
    let under = entries(path).into_iter();
    let under = under.flat_map(|one| entries(&one).into_iter().chain([one]));
    under.map(|one| idle(&one)).fold(idle(path), Duration::min)
}

/// Whether the process `pid` is gone. Incident: a pid another user owns answers EPERM, and is alive.
fn is_dead(pid: u32) -> bool {
    crate::local::pid_of(pid)
        .is_some_and(|pid| rustix::process::test_kill_process(pid) == Err(rustix::io::Errno::SRCH))
}

static HELD: Mutex<Option<HashMap<PathBuf, File>>> = Mutex::new(None);

/// Marks `dir` as in use until [`let_go`] or the end of this process: a shared lock on the folder
/// itself, so nothing in it can be planted or removed to undo it.
pub(crate) fn hold(dir: &Path) {
    let taken = File::open(dir)
        .ok()
        .filter(|file| file.try_lock_shared().is_ok());
    if let Some(file) = taken {
        #[expect(
            clippy::disallowed_methods,
            reason = "a folder in use is as new as its last use"
        )]
        let now = SystemTime::now();
        let _only_its_age_is_wrong = file.set_modified(now);
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        held.get_or_insert_default().insert(dir.to_path_buf(), file);
    }
}

/// Ends [`hold`] for a session this process no longer runs.
pub fn let_go(dir: &Path) {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    held.get_or_insert_default().remove(dir);
}

/// The lock of an entry no one holds; an entry that cannot be opened is held for all we know.
fn free(path: &Path) -> Option<File> {
    File::open(path).ok().filter(|file| file.try_lock().is_ok())
}

fn is_free(path: &Path) -> bool {
    free(path).is_some()
}

/// Removes `path` while it holds its lock, unless it was used since it was judged.
fn remove_free(path: &Path) -> Result<(), String> {
    let unused = free(path).filter(|_| idle(path) > SNAPSHOTS_KEPT);
    let _held = unused.ok_or("it is in use")?;
    remove(path)
}

/// Incident: a delete cut short left a repo a capture could not use; a rename is whole.
fn remove(path: &Path) -> Result<(), String> {
    let said = |error: std::io::Error| error.to_string();
    if !std::fs::symlink_metadata(path).map_err(said)?.is_dir() {
        return std::fs::remove_file(path).map_err(said);
    }
    let mut tomb = path.as_os_str().to_owned();
    tomb.push(TOMB);
    std::fs::rename(path, &tomb).map_err(said)?;
    let _finished_by_the_next_sweep = std::fs::remove_dir_all(tomb);
    Ok(())
}

/// A profile whose process is gone and that sat an hour: a shared home can be read through
/// another pid namespace, where a live browser's pid looks dead.
fn profile_fate(dir: &Path, idle: Duration) -> Fate {
    Fate::remove_if(idle > SWEEP_EVERY && yi_browser::profile_orphaned(dir))
}

/// Invariant: every capture rewrites the shadow index through `index.lock`, so the shadow
/// dir's mtime is its last capture. A live repo is trimmed once idle an hour, never removed.
fn checkpoint_fate(dir: &Path, idle: Duration) -> Fate {
    let Some(project) = yi_tools::checkpoint::work_tree(dir) else {
        return Fate::Keep;
    };
    match is_gone(&project) {
        Some(true) => Fate::remove_if(idle > ORPHAN_AFTER),
        Some(false) if idle > SWEEP_EVERY && !is_trimmed(dir) => Fate::Trim,
        Some(false) | None => Fate::Keep,
    }
}

/// None where that cannot be told: an unreadable parent, or a volume that may come back.
fn is_gone(project: &Path) -> Option<bool> {
    match project.try_exists() {
        Ok(false) if !is_unmounted(project) => Some(true),
        Ok(true) => Some(false),
        Ok(false) | Err(_) => None,
    }
}

const TRIMMED: &str = "yi-trimmed";

/// Whether a trim would find nothing: no capture since the last one, which was within the day or
/// came when all there was had aged out.
fn is_trimmed(dir: &Path) -> bool {
    let at = |path: &Path| std::fs::metadata(path).and_then(|meta| meta.modified());
    let note = dir.join(TRIMMED);
    let (Ok(captured), Ok(trimmed)) = (at(dir), at(&note)) else {
        return false;
    };
    trimmed
        .duration_since(captured)
        .is_ok_and(|after| idle(&note) < DAY || after > SNAPSHOTS_KEPT)
}

fn is_unmounted(project: &Path) -> bool {
    project
        .ancestors()
        .find(|up| up.exists())
        .is_some_and(|up| {
            MOUNT_ROOTS.iter().any(|root| up == Path::new(root))
                || up
                    .parent()
                    .is_some_and(|parent| USER_MOUNTS.iter().any(|root| parent == Path::new(root)))
        })
}

fn trim_checkpoint(dir: &Path) -> Result<(), String> {
    yi_tools::checkpoint::drop_old_indexes(dir, ORPHAN_AFTER);
    yi_tools::checkpoint::prune(dir, SNAPSHOTS_KEPT).map_err(|error| error.to_string())?;
    // Written after it is made, so its time is not before the folder's, which a new file moves.
    std::fs::write(dir.join(TRIMMED), "last trim\n").map_err(|error| error.to_string())
}

/// One store's sweep, printed by `yi gc`: kept over found is what survived.
#[derive(Default)]
pub struct Report {
    store: &'static str,
    found: usize,
    removed: usize,
    trimmed: usize,
    /// What was to go or be trimmed and could not, each with its reason.
    failed: Vec<String>,
}

impl Report {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.found == 0
    }
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            store,
            found,
            removed,
            trimmed,
            failed,
        } = self;
        let kept = found.saturating_sub(*removed);
        write!(
            f,
            "{store}: kept {kept} of {found}, removed {removed}, trimmed {trimmed}"
        )?;
        failed.iter().try_for_each(|why| write!(f, "\n  {why}"))
    }
}

pub fn sweep(home: &Path, dry_run: bool) -> Vec<Report> {
    swept(home, dry_run, |_| true)
}

fn swept(home: &Path, dry_run: bool, due: impl Fn(&Row) -> bool) -> Vec<Report> {
    let home = Home::new(home);
    let rows = ROWS.iter().filter(|row| due(row));
    rows.map(|row| sweep_row(row, &home, dry_run)).collect()
}

fn sweep_row(row: &Row, home: &Home<'_>, dry_run: bool) -> Report {
    let mut report = Report {
        store: row.store,
        ..Report::default()
    };
    for path in (row.list)(home.at) {
        if path.to_string_lossy().ends_with(TOMB) {
            let _retried_next_sweep = dry_run || std::fs::remove_dir_all(&path).is_ok();
            continue;
        }
        report.found = report.found.saturating_add(1);
        let fate = (row.judge)(home, &path, idle(&path));
        let done = match &fate {
            Fate::Keep => continue,
            _ if dry_run => Ok(()),
            Fate::Remove => remove(&path),
            Fate::Act | Fate::Trim => (row.act)(home, &path),
        };
        let count = match fate {
            Fate::Trim => &mut report.trimmed,
            _ => &mut report.removed,
        };
        match done {
            Ok(()) => *count = count.saturating_add(1),
            Err(why) => (report.failed).push(format!("kept {}: {why}", path.display())),
        }
    }
    report
}

/// About once an hour per home, on a thread the caller never joins; `None` when skipped. The
/// stamp is written once a sweep ends and the flock dies with its holder, so a killed sweep holds nothing.
pub fn sweep_home_hourly(home: &Path) -> Option<std::thread::JoinHandle<()>> {
    let (hour, day) = (home.join(STAMP), home.join(DAILY));
    let fresh = |stamp: &Path, every: Duration| {
        let at = std::fs::metadata(stamp).and_then(|meta| meta.modified());
        at.is_ok_and(|at| at.elapsed().is_ok_and(|age| age < every))
            && std::fs::read_to_string(stamp).is_ok_and(|mark| mark == DONE)
    };
    if fresh(&hour, SWEEP_EVERY) {
        return None;
    }
    let lock = yi_session::try_lock_file(&home.join(LOCK)).ok()?.ok()?;
    let home = home.to_path_buf();
    let sweep = std::thread::Builder::new().spawn(move || {
        let daily = !fresh(&day, DAY);
        drop(swept(&home, false, |row| daily || !row.daily));
        if daily {
            let _ = std::fs::write(day, DONE);
        }
        let _ = std::fs::write(hour, DONE);
        drop(lock);
    });
    sweep.ok()
}
