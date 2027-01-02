//! What lanes and worktree children leave: pools, slots, trees and branches. Each is judged
//! by its lock and its repository before its age.
use std::path::{Path, PathBuf};

use yi_types::lane::SlotState;
use yi_types::plan::doc::PlanState;

use super::{DAY, Fate, ORPHAN_AFTER, SWEEP_EVERY, entries, folders, idle, is_free, is_gone};
use crate::lane::{Pool, fork::forks_dir, hostgit::git, settle::drop_staging};
use crate::plan::{PLANS_DIR, acceptance::KIND_INTEGRATION_INTENT, store::PlanStore};

/// The `.git` folder `tree` was made from, read from its pointer so a pruned record still tells it.
fn store_of(tree: &Path) -> Option<PathBuf> {
    if let Ok(objects) = std::fs::read_to_string(tree.join("objects/info/alternates")) {
        return Path::new(objects.trim()).parent().map(Path::to_path_buf);
    }
    let pointer = std::fs::read_to_string(tree.join(".git")).ok()?;
    let record = Path::new(pointer.trim().strip_prefix("gitdir: ")?);
    let all = record.parent().filter(|all| all.ends_with("worktrees"))?;
    all.parent().map(Path::to_path_buf)
}

fn is_unheld(lock: &Path) -> bool {
    !lock.exists() || is_free(lock)
}

/// Every child's tree, and the files beside one that is no longer there.
pub(super) fn forks(home: &Path) -> Vec<PathBuf> {
    let all = entries(&forks_dir(home)).into_iter();
    all.filter(|path| path.is_dir() || !path.with_extension("").exists())
        .collect()
}

/// A live holder keeps its tree. A dead one's goes once idle, its work on its branch first. Invariant:
/// one whose repository is not there stays, since a renamed or unmounted one looks the same as gone.
pub(super) fn fork_fate(path: &Path, idle: std::time::Duration) -> Fate {
    if !is_unheld(&path.with_extension("held")) {
        return Fate::Keep;
    }
    if !path.is_dir() {
        return Fate::remove_if(idle > ORPHAN_AFTER);
    }
    match store_of(path).and_then(|store| is_gone(&store)) {
        Some(false) if idle > SWEEP_EVERY => Fate::Trim,
        _ => Fate::Keep,
    }
}

pub(super) fn pools(home: &Path) -> Vec<PathBuf> {
    folders(&home.join(".yi/lanes"))
}

pub(super) fn slots(home: &Path) -> Vec<PathBuf> {
    let all = pools(home).into_iter();
    all.flat_map(|pool| folders(&pool))
        .filter(|slot| slot_of(slot).is_some())
        .collect()
}

fn slot_of(path: &Path) -> Option<u8> {
    path.file_name()?.to_str()?.parse().ok()
}

fn stager(slot: &Path) -> Option<String> {
    let bytes = std::fs::read(slot.with_extension("json")).ok()?;
    let state: SlotState = serde_json::from_slice(&bytes).ok()?;
    state
        .session
        .filter(|session| session.starts_with("stage-"))
}

pub(super) fn staging(home: &Path) -> Vec<PathBuf> {
    let all = slots(home).into_iter();
    all.filter(|slot| stager(slot).is_some()).collect()
}

/// The pool and the session of a merge tried for a plan that is closed. One whose plan is not
/// found is kept: nothing says it is over.
pub(super) fn staged(home: &Path, slot: &Path) -> Option<(Pool, String)> {
    let session = stager(slot)?;
    if idle(&slot.with_extension("json")) < DAY || !is_unheld(&slot.with_extension("held")) {
        return None;
    }
    let pool = Pool::open(home, slot, u8::MAX).ok()?;
    let trees = folders(pool.dir()).into_iter();
    let trees = trees.chain([pool.repo().to_path_buf()]);
    let closed = trees
        .map(|tree| tree.join(PLANS_DIR))
        .filter(|plans| plans.is_dir())
        .any(|plans| is_closed(plans, &session));
    closed.then_some((pool, session))
}

fn is_closed(plans: PathBuf, session: &str) -> bool {
    let Ok(store) = PlanStore::open(plans) else {
        return false;
    };
    let roots = store.roots().unwrap_or_default().into_iter();
    let mut own = roots.filter(|root| {
        let read = store.journal(root).read();
        read.is_ok_and(|read| {
            read.records.iter().any(|record| {
                record.record.op.as_str() == KIND_INTEGRATION_INTENT
                    && record.args.get("staging").and_then(|name| name.as_str()) == Some(session)
            })
        })
    });
    own.next().is_some_and(|root| {
        store.read(&root).is_ok_and(|plan| {
            matches!(
                plan.state,
                PlanState::Done | PlanState::Superseded { .. } | PlanState::Abandoned
            )
        })
    })
}

pub(super) fn drop_staged(home: &Path, slot: &Path) -> Result<(), String> {
    let (pool, session) = staged(home, slot).ok_or("it was taken since")?;
    match drop_staging(&pool, &session) {
        Ok(true) => Ok(()),
        Ok(false) => Err("it was taken since".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

#[must_use]
pub fn size(bytes: u64) -> String {
    format!("{}.{} MB", bytes / 1_000_000, (bytes % 1_000_000) / 100_000)
}

/// A line for each pool and child's tree whose repository is not where it was, with its size.
/// Invariant: said and never removed, since the repository may be renamed or on another machine.
#[must_use]
pub fn stranded(home: &Path) -> Vec<String> {
    let lost = |tree: &Path| store_of(tree).is_some_and(|store| is_gone(&store) != Some(false));
    let pools = pools(home).into_iter();
    let pools = pools.filter(|pool| folders(pool).iter().any(|tree| lost(tree)));
    let trees = folders(&forks_dir(home)).into_iter();
    (pools.map(|pool| ("lane pool", pool)))
        .chain(
            trees
                .filter(|tree| lost(tree))
                .map(|tree| ("child tree", tree)),
        )
        .map(|(kind, path)| {
            let held = size(crate::spec::tree_size(&path));
            let path = path.display();
            format!("{kind} {path}: {held}, its repository is not where it was, kept")
        })
        .collect()
}

/// A line for each `yi/` branch of the repository at `cwd`, with what only it holds. Invariant:
/// said and never removed, since a branch may be the one copy of a child's work.
#[must_use]
pub fn branches(home: &Path, cwd: &Path) -> Vec<String> {
    let Ok(pool) = Pool::open(home, cwd, 1) else {
        return Vec::new();
    };
    let trunk = pool.trunk();
    let listed = ["for-each-ref", "--format=%(refname:short)", "refs/heads/yi"];
    let heads = git(pool.repo(), &listed).unwrap_or_default();
    (heads.lines())
        .map(|branch| {
            let own = ["rev-list", "--disk-usage", "--objects", branch];
            let not = trunk.as_ref().map(|trunk| ["--not", trunk.as_str()]);
            let own = [&own[..], not.as_ref().map_or(&[][..], |not| &not[..])].concat();
            let bytes = git(pool.repo(), &own).ok();
            let bytes = bytes.and_then(|bytes| bytes.trim().parse().ok());
            let held = bytes.map_or_else(|| "size unread".to_owned(), size);
            format!("branch {branch}: {held} that main lacks, kept")
        })
        .collect()
}

/// A line for each container image here, where this machine runs children in containers. Docker
/// keeps no word of who pulled one, so all are said and none is removed.
#[must_use]
pub fn images(home: &Path) -> Vec<String> {
    let runs_them = home.join(".yi/node.json").is_file()
        && crate::node::card(home).is_ok_and(|card| {
            card.isolation
                .iter()
                .any(|kind| kind == crate::node::CONTAINER)
        });
    if !runs_them {
        return Vec::new();
    }
    let row = "{{.Repository}}:{{.Tag}}: {{.Size}}";
    match crate::node::run("docker", &["images", "--format", row], crate::node::PROBE) {
        Ok(all) => (all.lines())
            .map(|image| format!("docker image {image}, kept"))
            .collect(),
        Err(why) => vec![format!("docker images unread: {why}")],
    }
}
