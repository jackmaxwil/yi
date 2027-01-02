//! Landlock only grants, so Linux cannot deny a path inside a writable root. What the host's next
//! git runs or reads is saved when a profile is built, compared before that git, and put back.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use super::notes::{HOST_NOTES, added, follows, note};

const ROOTS_MAX: usize = 8_192;
const ROOT_FILES_MAX: usize = 1_024;
const ROOT_BYTES_MAX: u64 = 16 << 20;
const DEPTH_MAX: usize = 8;

/// How long a write waits for git's own lock on the file, and how often a changed one is looked at.
const LOCKED: Duration = Duration::from_millis(500);
const LOOKS: u32 = 5;
const PAUSE: Duration = Duration::from_millis(10);

/// A plain file, read by all and written by its owner.
const NEW_FILE: u32 = 0o100_644;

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
pub(super) enum Saved {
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
    /// Where other Yis note what they wrote; None unless the profile keeps its process out of there.
    notes: Option<PathBuf>,
}

impl Root {
    fn real(&self, path: &Path) -> Option<PathBuf> {
        (self.parent_real.as_deref().zip(path.file_name())).map(|(dir, name)| dir.join(name))
    }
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

pub(super) fn saved(path: &Path) -> Saved {
    save(path, &mut Budget::default(), 0)
}

fn names(dir: &Path) -> BTreeSet<OsString> {
    let read = std::fs::read_dir(dir).into_iter().flatten().flatten();
    read.map(|entry| entry.file_name()).collect()
}

/// How many changed texts of one setting are kept beside it. Incident: a program that wrote another
/// one each time filled `.git` with them.
pub const CHANGED_KEPT: u32 = 20;

/// Moves what `path` has become to a name beside it that nothing had, or past [`CHANGED_KEPT`] to the
/// last one. Incident: a person's alias and hook, written as a commit ran, were removed with no copy.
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
    for n in 1..=CHANGED_KEPT {
        let aside = name(n);
        if n == CHANGED_KEPT && std::fs::symlink_metadata(&aside).is_ok() {
            discard(&aside)?;
        }
        let made = match meta.is_dir() {
            true => std::fs::create_dir(&aside),
            false => std::fs::File::create_new(&aside).map(drop),
        };
        match made {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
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
        let whole = |at: &Path| self::saved(at);
        let kept = whole(&aside);
        let twin = (1..n).rev().map(name).find(|twin| whole(twin) == kept);
        let Some(twin) = twin.filter(|_| kept != Saved::TooLarge) else {
            return Ok(Some(aside));
        };
        discard(&aside)?;
        return Ok(Some(twin));
    }
    Ok(None)
}

fn discard(at: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(at)?.is_dir() {
        true => std::fs::remove_dir_all(at),
        false => std::fs::remove_file(at),
    }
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
        _ => saved(path),
    }
}

fn parent_of(path: &Path) -> Option<PathBuf> {
    path.parent().and_then(|up| up.canonicalize().ok())
}

/// Files and links saved whole; `names` directories by their listing. A path already sealed keeps
/// what it holds: only a host writer moves it, by [`reseal`] or by a note in `notes`.
pub(super) fn seal(files: &[PathBuf], listed: &[PathBuf], notes: Option<&Path>) {
    let Ok(mut held) = roots().lock() else {
        return;
    };
    let root = |path: &Path, saved: Saved| Root {
        parent_real: parent_of(path),
        saved,
        notes: notes.map(Path::to_path_buf),
    };
    for path in files {
        (held.entry(path.clone())).or_insert_with(|| root(path, saved(path)));
    }
    for path in listed {
        (held.entry(path.clone())).or_insert_with(|| root(path, Saved::Names(names(path))));
    }
}

/// Seals anew what another Yi of this home wrote itself on top of what is sealed here.
fn take_in(path: &Path, root: &mut Root) {
    let Some((notes, real)) = root.notes.clone().zip(root.real(path)) else {
        return;
    };
    if parent_of(path) != root.parent_real {
        return;
    }
    if let Saved::Names(listed) = &mut root.saved {
        let new = names(path).into_iter();
        listed.extend(new.filter(|name| added(&notes, &real.join(name))));
        return;
    }
    let now = saved(path);
    if follows(&notes, &real, &root.saved, &now) {
        root.saved = now;
    }
}

/// Whether `path` is as sealed. Looks again for a moment, as another Yi notes a write just before
/// it makes it, and may make the next one between two reads here.
fn stands(path: &Path, root: &mut Root) -> bool {
    for _ in 0..LOOKS {
        take_in(path, root);
        if current(path, &root.saved) == root.saved {
            return true;
        }
        if root.notes.is_none() {
            break;
        }
        std::thread::sleep(PAUSE);
    }
    false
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
    held.retain(|path, _| path.parent().is_some_and(Path::exists));
    if held.len() > ROOTS_MAX {
        return Err(SealBroken::new(format!(
            "more git files than the seal watches (seal.roots {ROOTS_MAX}); restart Yi to clear retired trees"
        )));
    }
    let mut changed = Vec::new();
    for (path, root) in held.iter_mut() {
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
        if stands(path, root) {
            continue;
        }
        if parent_of(path) != root.parent_real {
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

/// After a host git of [`writes_sealed`]: takes in the names of admin dirs, all that one writes here.
/// Incident: a config planted as one ran was sealed in too, and named a hook of the next commit.
pub fn reseal() {
    if let Ok(mut held) = roots().lock() {
        for (path, root) in held.iter_mut() {
            if let Saved::Names(listed) = &mut root.saved {
                *listed = names(path);
            }
        }
    }
}

/// Notes what the host is about to make of the sealed `file`, whose text `change` turns into
/// another; None where it makes nothing of it, or where something else changed it.
fn noted(
    held: &mut BTreeMap<PathBuf, Root>,
    home: &Path,
    file: &Path,
    change: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
) -> Result<Option<Saved>, String> {
    // Read once. Incident: compared by one read and changed from the next, a line a program put in
    // between was taken for Yi's own.
    let was = saved(file);
    for (path, root) in held.iter_mut() {
        if root.real(path).as_deref() != Some(file) || root.saved == was {
            continue;
        }
        let theirs = root.notes.as_deref();
        if !theirs.is_some_and(|notes| follows(notes, file, &root.saved, &was)) {
            return Err("git's settings changed just now".to_owned());
        }
        root.saved = was.clone();
    }
    let (bytes, mode) = match &was {
        Saved::File { bytes, mode } => (&bytes[..], *mode),
        Saved::Absent => (&[][..], NEW_FILE),
        _ => return Err("git's settings here are no plain file".to_owned()),
    };
    let now = change(bytes).map(|bytes| Saved::File { bytes, mode });
    if let Some(now) = &now {
        note(&home.join(HOST_NOTES), file, &was, now)?;
    }
    Ok(now)
}

/// Rewrites git's `file` as `change` says, under git's own lock. Invariant: what is sealed and noted
/// is what `change` made, never what is on disk after.
pub fn host_writes(
    home: &Path,
    file: &Path,
    change: impl FnOnce(&[u8]) -> Option<Vec<u8>>,
) -> Result<(), String> {
    let mut held = (roots().lock()).map_err(|_| "the seal's lock is poisoned".to_owned())?;
    let mut lock = file.as_os_str().to_owned();
    lock.push(".lock");
    let failed = |error: std::io::Error| {
        format!(
            "error: could not lock config file {}: {error}",
            file.display()
        )
    };
    let begun = Instant::now();
    let mut out = loop {
        match std::fs::File::create_new(&lock) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists && begun.elapsed() < LOCKED => {
                std::thread::sleep(Duration::from_millis(1));
            }
            made => break made.map_err(failed)?,
        }
    };
    let wrote = noted(&mut held, home, file, change).and_then(|now| {
        let Some(Saved::File { bytes, mode }) = &now else {
            return Ok(None);
        };
        std::io::Write::write_all(&mut out, bytes)
            .and_then(|()| out.set_permissions(std::fs::Permissions::from_mode(*mode)))
            .and_then(|()| std::fs::rename(&lock, file))
            .map_err(failed)?;
        Ok(now)
    });
    if !matches!(wrote, Ok(Some(_))) {
        let _another_git_says_it_is_held = std::fs::remove_file(&lock);
    }
    let Some(now) = wrote? else { return Ok(()) };
    for (path, root) in held.iter_mut() {
        if root.real(path).as_deref() == Some(file) {
            root.saved = now.clone();
        }
    }
    Ok(())
}

/// `git <verb>` that writes a sealed file when the host itself runs it. What all worktrees share of
/// the settings is not among these: [`host_writes`] alone changes that.
#[must_use]
pub fn writes_sealed(args: &[&str]) -> bool {
    const WRITERS: [&str; 6] = [
        "worktree",
        "submodule",
        "init",
        "clone",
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
