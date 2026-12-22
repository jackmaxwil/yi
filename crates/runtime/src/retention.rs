//! What Yi keeps under its home and when an unused entry goes. Each row judges an entry by
//! liveness first and age second; an entry whose liveness cannot be read is kept.
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::time::Duration;

const ORPHAN_AFTER: Duration = Duration::from_secs(7 * 24 * 3600);
const SNAPSHOTS_KEPT: Duration = Duration::from_secs(30 * 24 * 3600);
const SWEEP_EVERY: Duration = Duration::from_secs(3600);
const DONE: &str = "done";
const STAMP: &str = ".yi/retention.stamp";
const LOCK: &str = ".yi/retention.flock";
const TOMB: &str = "gone";
/// A project whose nearest surviving ancestor is one of these sat on a volume now unmounted.
const MOUNT_ROOTS: [&str; 4] = ["/Volumes", "/mnt", "/media", "/run/media"];
const USER_MOUNTS: [&str; 2] = ["/media", "/run/media"];

enum Fate {
    Keep,
    Remove,
    Trim,
}

struct Row {
    store: &'static str,
    root: fn(&Path) -> PathBuf,
    judge: fn(&Path, Duration) -> Fate,
    trim: fn(&Path) -> bool,
}

const ROWS: [Row; 3] = [
    Row {
        store: "checkpoints",
        root: crate::checkpoint::checkpoint_root,
        judge: checkpoint_fate,
        trim: trim_checkpoint,
    },
    Row {
        store: "forks",
        root: crate::lane::fork::forks_dir,
        judge: fork_fate,
        trim: trim_fork,
    },
    Row {
        store: "browser profiles",
        root: yi_browser::profile_root,
        judge: profile_fate,
        trim: |_| false,
    },
];

/// A profile whose process is gone and that sat an hour: a shared home can be read through
/// another pid namespace, where a live browser's pid looks dead.
fn profile_fate(dir: &Path, idle: Duration) -> Fate {
    match idle > SWEEP_EVERY && yi_browser::profile_orphaned(dir) {
        true => Fate::Remove,
        false => Fate::Keep,
    }
}

/// Invariant: every capture rewrites the shadow index through `index.lock`, so the shadow
/// dir's mtime is its last capture. A live repo is trimmed once idle an hour, never removed.
fn checkpoint_fate(dir: &Path, idle: Duration) -> Fate {
    let Some(project) = yi_tools::checkpoint::work_tree(dir) else {
        return Fate::Keep;
    };
    let unmounted = is_unmounted(&project);
    match project.try_exists() {
        Ok(false) if !unmounted && idle > ORPHAN_AFTER => Fate::Remove,
        Ok(false) | Err(_) => Fate::Keep,
        Ok(true) if idle > SWEEP_EVERY => Fate::Trim,
        Ok(true) => Fate::Keep,
    }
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

/// A live holder keeps its tree. A dead one's goes once idle, its work on its branch first; with its
/// repository gone there is no branch to keep it on.
fn fork_fate(dir: &Path, idle: Duration) -> Fate {
    if crate::lane::fork::is_held(dir) {
        return Fate::Keep;
    }
    let pointer = std::fs::read_to_string(dir.join(".git")).unwrap_or_default();
    let admin = Path::new(pointer.trim().trim_start_matches("gitdir: "));
    match admin.try_exists() {
        Ok(false) if !is_unmounted(admin) && idle > ORPHAN_AFTER => Fate::Remove,
        Ok(false) | Err(_) => Fate::Keep,
        Ok(true) if idle > SWEEP_EVERY => Fate::Trim,
        Ok(true) => Fate::Keep,
    }
}

fn trim_fork(dir: &Path) -> bool {
    // `<home>/.yi/forks/<id>`.
    let home = dir.ancestors().nth(3);
    home.is_some_and(|home| crate::lane::fork::reclaim(home, dir))
}

fn trim_checkpoint(dir: &Path) -> bool {
    yi_tools::checkpoint::drop_old_indexes(dir, ORPHAN_AFTER);
    yi_tools::checkpoint::prune(dir, SNAPSHOTS_KEPT).is_ok()
}

/// A conversation that never took a message is a launch, not history: it goes an hour after it was
/// written, with the boards beside it, so a window closed before its first line leaves no trace.
fn sweep_conversations(home: &Path, dry_run: bool) -> Report {
    const BESIDE: [&str; 4] = ["family", "kernels", "schedules", "channels"];
    let root = crate::session_files::root(home);
    let mut report = Report {
        store: "conversations",
        ..Report::default()
    };
    let Ok(projects) = std::fs::read_dir(&root) else {
        return report;
    };
    for project in projects.flatten() {
        let path = project.path();
        if !path.is_dir() || BESIDE.iter().any(|beside| path.ends_with(*beside)) {
            continue;
        }
        let Ok(files) = std::fs::read_dir(&path) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().is_none_or(|ext| ext != "jsonl") {
                continue;
            }
            report.found = report.found.saturating_add(1);
            let idle = file
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|at| at.elapsed().ok())
                .unwrap_or_default();
            if idle > SWEEP_EVERY && !holds_message(&path) && (dry_run || forget(&root, &path)) {
                report.removed = report.removed.saturating_add(1);
            }
        }
    }
    report
}

/// Reads only until the first message the person wrote, so a long conversation answers at once.
fn holds_message(path: &Path) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return true;
    };
    let mut reader = std::io::BufReader::new(file);
    let mut line = String::new();
    let mut header = true;
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        if !header && line.contains("\"role\":\"user\"") {
            return true;
        }
        header = false;
        line.clear();
    }
    false
}

fn forget(root: &Path, path: &Path) -> bool {
    let Some(id) = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .and_then(|stem| stem.split_once('_'))
        .map(|(_, id)| id.to_owned())
    else {
        return false;
    };
    std::fs::remove_file(path).is_ok() && crate::session_files::remove(root, &id).is_ok()
}

/// One store's sweep, printed by `yi gc`: kept over found is what survived.
#[derive(Default)]
pub struct Report {
    store: &'static str,
    found: usize,
    removed: usize,
    trimmed: usize,
}

impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self {
            store,
            found,
            removed,
            trimmed,
        } = self;
        let kept = found.saturating_sub(*removed);
        write!(
            f,
            "{store}: kept {kept} of {found}, removed {removed}, trimmed {trimmed}"
        )
    }
}

pub fn sweep(home: &Path, dry_run: bool) -> Vec<Report> {
    let mut reports: Vec<Report> = ROWS
        .iter()
        .map(|row| sweep_row(row, home, dry_run))
        .collect();
    reports.push(sweep_conversations(home, dry_run));
    reports
}

fn sweep_row(row: &Row, home: &Path, dry_run: bool) -> Report {
    let mut report = Report {
        store: row.store,
        ..Report::default()
    };
    for entry in std::fs::read_dir((row.root)(home))
        .into_iter()
        .flatten()
        .flatten()
    {
        let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        if entry.path().extension().is_some_and(|ext| ext == TOMB) {
            let _retried_next_sweep = dry_run || std::fs::remove_dir_all(entry.path()).is_ok();
            continue;
        }
        report.found = report.found.saturating_add(1);
        let idle = meta.modified().ok().and_then(|at| at.elapsed().ok());
        match (row.judge)(&entry.path(), idle.unwrap_or_default()) {
            Fate::Keep => {}
            Fate::Trim => {
                if dry_run || (row.trim)(&entry.path()) {
                    report.trimmed = report.trimmed.saturating_add(1);
                }
            }
            Fate::Remove => {
                // Incident: a delete cut short left a repo a capture could not use; a rename is whole.
                let tomb = entry.path().with_extension(TOMB);
                if dry_run {
                    report.removed = report.removed.saturating_add(1);
                } else if std::fs::rename(entry.path(), &tomb).is_ok() {
                    report.removed = report.removed.saturating_add(1);
                    let _finished_by_the_next_sweep = std::fs::remove_dir_all(tomb);
                }
            }
        }
    }
    report
}

/// About once an hour per home, on a thread the caller never joins; `None` when skipped. The
/// stamp is written once a sweep ends and the flock dies with its holder, so a killed sweep holds nothing.
pub fn sweep_home_hourly(home: &Path) -> Option<std::thread::JoinHandle<()>> {
    let stamp = home.join(STAMP);
    let fresh = std::fs::metadata(&stamp)
        .and_then(|meta| meta.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age < SWEEP_EVERY));
    if fresh && std::fs::read_to_string(&stamp).is_ok_and(|mark| mark == DONE) {
        return None;
    }
    let lock = yi_session::try_lock_file(&home.join(LOCK)).ok()?.ok()?;
    let home = home.to_path_buf();
    Some(std::thread::spawn(move || {
        drop(sweep(&home, false));
        let _ = std::fs::write(stamp, DONE);
        drop(lock);
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with a conversation nobody typed into kept, or one holding a message swept: the sweep
    /// deletes what it cannot see a person in, and only that.
    #[test]
    fn only_a_conversation_with_no_message_is_forgotten() -> Result<(), Box<dyn std::error::Error>>
    {
        let home = std::env::temp_dir().join(format!("yi-sweep-{}", std::process::id()));
        let project = home.join(".yi/sessions/--work--");
        std::fs::create_dir_all(&project)?;
        let old = std::time::UNIX_EPOCH;
        let write = |name: &str, body: &str| -> Result<(), Box<dyn std::error::Error>> {
            let path = project.join(name);
            std::fs::write(&path, body)?;
            std::fs::File::options()
                .write(true)
                .open(&path)?
                .set_modified(old)?;
            Ok(())
        };
        write(
            "1_01arzaaaaaaaaaaaaaaaaaaa.jsonl",
            "{\"kind\":\"header\"}\n",
        )?;
        write(
            "2_01arzaaaaaaaaaaaaaaaaaab.jsonl",
            "{\"kind\":\"header\"}\n{\"role\":\"user\"}\n",
        )?;
        let report = sweep_conversations(&home, true);
        assert_eq!(report.found, 2, "both sessions are seen");
        assert_eq!(report.removed, 1, "only the one with no message goes");
        std::fs::remove_dir_all(&home)?;
        Ok(())
    }
}
