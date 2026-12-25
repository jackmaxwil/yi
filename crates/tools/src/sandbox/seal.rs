//! Landlock only grants, so Linux cannot deny a path inside a writable root. What the host's next
//! git runs or reads is saved when a profile is built, compared before that git, and put back.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

const ROOTS_MAX: usize = 8_192;
const ROOT_FILES_MAX: usize = 1_024;
const ROOT_BYTES_MAX: u64 = 16 << 20;
const DEPTH_MAX: usize = 8;

/// A sealed git file changed, or could not be judged: the host's git does not run this time.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{words}")]
pub struct SealBroken {
    words: String,
    /// What was put back meanwhile, so that who asks for a git can tell whose settings changed.
    pub put_back: Vec<PutBack>,
    /// The sealed path that could not be put back or judged: no git runs while it stays so.
    pub stuck: Option<PathBuf>,
}

impl SealBroken {
    fn new(words: String) -> Self {
        Self {
            words,
            put_back: Vec::new(),
            stuck: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Saved {
    Absent,
    File {
        bytes: Vec<u8>,
        mode: u32,
    },
    Link(PathBuf),
    Dir {
        mode: u32,
        entries: BTreeMap<OsString, Saved>,
    },
    /// Past a limit, so nothing can be compared and the host's git refuses.
    TooLarge,
    /// A directory of admin dirs too large to save: a name not listed is one a process made.
    Names(BTreeSet<OsString>),
}

#[derive(Debug)]
struct Root {
    /// A planted link at a git dir would send the restore elsewhere.
    parent_real: Option<PathBuf>,
    saved: Saved,
}

#[derive(Default)]
struct Budget {
    files: usize,
    bytes: u64,
}

/// A sealed path that was changed and put back, and where what it had become was moved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PutBack {
    pub path: PathBuf,
    /// None when it had been removed, so there was nothing to keep.
    pub aside: Option<PathBuf>,
}

impl std::fmt::Display for PutBack {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let path = self.path.display();
        match &self.aside {
            Some(aside) => write!(out, "{path} (the changed one is now {})", aside.display()),
            None => write!(out, "{path} (it had been removed)"),
        }
    }
}

static LOG: Mutex<Vec<PutBack>> = Mutex::new(Vec::new());

/// What this process put back after the first `seen` times, whichever git found it changed.
pub fn restored_since(seen: usize) -> Vec<PutBack> {
    let log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    log.get(seen..).unwrap_or_default().to_vec()
}

fn roots() -> &'static Mutex<BTreeMap<PathBuf, Root>> {
    static ROOTS: OnceLock<Mutex<BTreeMap<PathBuf, Root>>> = OnceLock::new();
    ROOTS.get_or_init(Mutex::default)
}

fn save(path: &Path, budget: &mut Budget, depth: usize) -> Saved {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Saved::Absent;
    };
    let mode = meta.permissions().mode();
    if meta.file_type().is_symlink() {
        return std::fs::read_link(path).map_or(Saved::TooLarge, Saved::Link);
    }
    budget.files = budget.files.saturating_add(1);
    budget.bytes = budget.bytes.saturating_add(meta.len());
    if budget.files > ROOT_FILES_MAX || budget.bytes > ROOT_BYTES_MAX || depth > DEPTH_MAX {
        return Saved::TooLarge;
    }
    if meta.is_file() {
        return std::fs::read(path).map_or(Saved::TooLarge, |bytes| Saved::File { bytes, mode });
    }
    if !meta.is_dir() {
        return Saved::TooLarge;
    }
    let mut entries = BTreeMap::new();
    let Ok(read) = std::fs::read_dir(path) else {
        return Saved::TooLarge;
    };
    // `git gc` writes `info/refs`, by way of `refs_…`: a list for web servers no git here reads.
    let info = path.ends_with("info");
    for entry in read.flatten() {
        if info && entry.file_name().as_encoded_bytes().starts_with(b"refs") {
            continue;
        }
        let saved = save(&entry.path(), budget, depth.saturating_add(1));
        if saved == Saved::TooLarge {
            return Saved::TooLarge;
        }
        entries.insert(entry.file_name(), saved);
    }
    if info && entries.is_empty() {
        return Saved::Absent;
    }
    Saved::Dir { mode, entries }
}

fn names(dir: &Path) -> BTreeSet<OsString> {
    let read = std::fs::read_dir(dir).into_iter().flatten().flatten();
    read.map(|entry| entry.file_name()).collect()
}

/// Moves what `path` has become to a name beside it that nothing had. Incident: a person's own
/// alias and hook, written while a commit ran, were removed with no copy.
fn move_aside(path: &Path, saved: &Saved) -> std::io::Result<Option<PathBuf>> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Ok(None);
    };
    // Under `refs` git would list the copy as a branch.
    let beside = match path.ends_with("refs/remotes/origin/HEAD") {
        true => path.ancestors().nth(4).map(|git| git.join("origin-HEAD")),
        false => None,
    };
    let beside = beside.unwrap_or_else(|| path.to_path_buf());
    let name = |n: u32| {
        let mut name = beside.clone().into_os_string();
        name.push(format!(".yi-changed-{n}"));
        PathBuf::from(name)
    };
    for n in 1_u32.. {
        let aside = name(n);
        let made = match meta.is_dir() {
            true => std::fs::create_dir(&aside),
            false => std::fs::File::create_new(&aside).map(drop),
        };
        match made {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            made => made?,
        }
        match saved {
            Saved::Names(listed) => {
                for name in names(path).difference(listed) {
                    std::fs::rename(path.join(name), aside.join(name))?;
                }
            }
            _ => std::fs::rename(path, &aside)?,
        }
        // Whatever writes the same again and again leaves one copy of it.
        let whole = |at: &Path| save(at, &mut Budget::default(), 0);
        let kept = whole(&aside);
        let twin = (1..n).rev().map(name).find(|twin| whole(twin) == kept);
        let Some(twin) = twin.filter(|_| kept != Saved::TooLarge) else {
            return Ok(Some(aside));
        };
        match meta.is_dir() {
            true => std::fs::remove_dir_all(&aside)?,
            false => std::fs::remove_file(&aside)?,
        }
        return Ok(Some(twin));
    }
    Ok(None)
}

fn put_back(path: &Path, saved: &Saved) -> std::io::Result<()> {
    match saved {
        Saved::File { bytes, mode } => {
            std::fs::write(path, bytes)?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(*mode))
        }
        Saved::Link(target) => std::os::unix::fs::symlink(target, path),
        Saved::Dir { mode, entries } => {
            std::fs::create_dir(path)?;
            for (name, entry) in entries {
                put_back(&path.join(name), entry)?;
            }
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(*mode))
        }
        Saved::Absent | Saved::TooLarge | Saved::Names(_) => Ok(()),
    }
}

fn current(path: &Path, like: &Saved) -> Saved {
    match like {
        Saved::Names(listed) => {
            let found = names(path);
            match found.is_subset(listed) {
                true => Saved::Names(listed.clone()),
                false => Saved::Names(found),
            }
        }
        _ => save(path, &mut Budget::default(), 0),
    }
}

fn root_of(path: &Path, saved: Saved) -> Root {
    let parent_real = path.parent().and_then(|up| up.canonicalize().ok());
    Root { parent_real, saved }
}

/// Files and links saved whole; `names` directories by their listing. A path already sealed keeps
/// what it holds: only a host writer moves it, by [`reseal`].
pub(super) fn seal(files: &[PathBuf], listed: &[PathBuf]) {
    let Ok(mut held) = roots().lock() else {
        return;
    };
    let fresh = |held: &BTreeMap<PathBuf, Root>, path: &PathBuf| !held.contains_key(path);
    for path in files {
        if fresh(&held, path) {
            let saved = save(path, &mut Budget::default(), 0);
            held.insert(path.clone(), root_of(path, saved));
        }
    }
    for path in listed {
        if fresh(&held, path) {
            held.insert(path.clone(), root_of(path, Saved::Names(names(path))));
        }
    }
}

/// Every sealed root, since a host git in one tree reads a config another tree's process could write.
/// Invariant: a root whose directory is gone belongs to a retired tree and leaves the seal.
pub fn verify() -> Result<(), SealBroken> {
    let changed = restore()?;
    match changed.is_empty() {
        true => Ok(()),
        false => Err(SealBroken {
            words: format!(
                "a process changed what the host's git reads: {}; restored, and this git did not run",
                listed(&changed)
            ),
            put_back: changed,
            stuck: None,
        }),
    }
}

pub fn listed(changed: &[PutBack]) -> String {
    let words: Vec<String> = changed.iter().map(PutBack::to_string).collect();
    words.join(", ")
}

/// Puts back every sealed root that changed, what it had become kept beside it, and names them.
pub fn restore() -> Result<Vec<PutBack>, SealBroken> {
    let mut held =
        (roots().lock()).map_err(|_| SealBroken::new("the seal's lock is poisoned".to_owned()))?;
    if held.len() > ROOTS_MAX {
        return Err(SealBroken::new(format!(
            "more git files than the seal watches (seal.roots {ROOTS_MAX}); restart Yi to clear retired trees"
        )));
    }
    held.retain(|path, _| path.parent().is_some_and(Path::exists));
    let mut changed = Vec::new();
    for (path, root) in held.iter() {
        let stuck = |changed: &[PutBack], why: &str| SealBroken {
            words: format!("{} {why}", path.display()),
            put_back: changed.to_vec(),
            stuck: Some(path.clone()),
        };
        if root.saved == Saved::TooLarge {
            let why = format!(
                "is past what the seal saves (seal.root_files {ROOT_FILES_MAX}, seal.root_bytes {ROOT_BYTES_MAX}), so no host git runs here"
            );
            return Err(stuck(&changed, &why));
        }
        if current(path, &root.saved) == root.saved {
            continue;
        }
        let parent_now = path.parent().and_then(|up| up.canonicalize().ok());
        if parent_now != root.parent_real {
            let why = "moved since this session sealed it, so no host git runs here";
            return Err(stuck(&changed, why));
        }
        let failed = |changed: &[PutBack], error: std::io::Error| {
            stuck(
                changed,
                &format!("changed and could not be restored: {error}"),
            )
        };
        let aside = move_aside(path, &root.saved).map_err(|error| failed(&changed, error))?;
        let back = PutBack {
            path: path.clone(),
            aside,
        };
        (LOG.lock().unwrap_or_else(PoisonError::into_inner)).push(back.clone());
        // Moved away by now, so it is named though the old one may not come back.
        changed.push(back);
        put_back(path, &root.saved).map_err(|error| failed(&changed, error))?;
    }
    Ok(changed)
}

/// After a host git that writes these itself. Invariant: what a contained process wrote in the moment
/// since [`verify`] is blessed with it, a window one command long.
pub fn reseal() {
    if let Ok(mut held) = roots().lock() {
        for (path, root) in held.iter_mut() {
            again(path, root);
        }
    }
}

fn again(path: &Path, root: &mut Root) {
    root.saved = match root.saved {
        Saved::Names(_) => Saved::Names(names(path)),
        _ => save(path, &mut Budget::default(), 0),
    };
}

/// Seals `file` as `write`, a git of the host's, leaves it: a look between the two once undid it.
/// Invariant: every git of this process waits for `write`, so it has a limit of its own.
pub fn host_writes<T>(file: &Path, write: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let mut held = (roots().lock()).map_err(|_| "the seal's lock is poisoned".to_owned())?;
    let is_it = |(path, root): &(&PathBuf, &mut Root)| {
        let real = (root.parent_real.as_deref()).zip(path.file_name());
        real.is_some_and(|(dir, name)| dir.join(name) == file)
    };
    let mut its: Vec<_> = held.iter_mut().filter(is_it).collect();
    // What a process wrote before `write` began is not the host's either.
    if (its.iter()).any(|(path, root)| current(path, &root.saved) != root.saved) {
        return Err("git's settings changed just now".to_owned());
    }
    let wrote = write()?;
    for (path, root) in &mut its {
        again(path, root);
    }
    Ok(wrote)
}

/// `git <verb>` that writes a sealed file when the host itself runs it.
#[must_use]
pub fn writes_sealed(args: &[&str]) -> bool {
    const WRITERS: [&str; 10] = [
        "config",
        "branch",
        "worktree",
        "submodule",
        "remote",
        "init",
        "clone",
        "push",
        "checkout",
        "switch",
    ];
    let mut words = args.iter();
    while let Some(word) = words.next() {
        match *word {
            "-c" | "-C" => drop(words.next()),
            flag if flag.starts_with('-') => {}
            verb => return WRITERS.contains(&verb),
        }
    }
    false
}
