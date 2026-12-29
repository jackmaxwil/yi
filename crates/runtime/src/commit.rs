//! A folder's uncommitted work as pieces a person can tick, read against `HEAD` through an index
//! of its own, so what anyone has staged is neither read nor moved.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use yi_types::commit::{ChangedFile, ChangesResult, CommitPiece, FileState};
use yi_types::draft::{draft_file, hash};

mod ask;
mod back;
mod make;
mod message;
mod push;

use ask::{OWN, asked, common, git, git_upto, own_reason, own_words};
pub(crate) use ask::{let_run, steady, surely};
pub use back::{Back, put_back};
pub(crate) use back::{held, keeping, not_kept};
pub use make::{Guard, Run, TOLD_EVERY, begin, commit, running, stop, wind_down};
pub(crate) use make::{changed_since, let_write, put_right};
use make::{inode, kept, real, repo_of, running_in, sweep};
pub use message::draft_message;
pub(crate) use message::{holds_keys, redacted};
pub use push::push;
use push::{branch, where_to};

/// Files one answer lists; one more is counted in its `[…]` row.
pub const MAX_FILES: usize = 500;
/// A file past this many bytes is one whole piece with no patch shown.
pub const FILE_CAP: u64 = 1 << 20;
/// The patches of one answer together; a file past it is one whole piece.
pub const PATCH_CAP: usize = 4 << 20;

const SUBMODULE: &str = "160000";
/// How the folders of [`Scratch`] are named in a repository's own folder.
const SCRATCH: &str = "yi-commit-";

/// A folder that goes with whoever holds it: an index beside what is fed to git. Its file `held`
/// is locked for as long as its process lives, so one a dead process left is told from this one's.
struct Scratch {
    at: PathBuf,
    _held: std::fs::File,
}

/// The lock on a scratch folder's `held`, or none while the process that made the folder lives.
fn hold(at: &Path) -> Option<std::fs::File> {
    yi_session::try_lock_file(&at.join("held")).ok()?.ok()
}

impl Scratch {
    fn new(parent: &Path) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let at = parent.join(format!("{SCRATCH}{}-{n}", std::process::id()));
            if at.exists() {
                continue;
            }
            yi_session::create_owner_only_dir(&at)
                .map_err(|error| format!("{}: {error}", at.display()))?;
            // One a look elsewhere took for a dead one's before it was locked is made again.
            if let Some(held) = hold(&at).filter(|_| at.join("held").exists()) {
                return Ok(Self { at, _held: held });
            }
        }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.at.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _nothing_reads_it = std::fs::remove_dir_all(&self.at);
    }
}

struct Repo {
    top: PathBuf,
    gitdir: PathBuf,
    index: PathBuf,
}

impl Repo {
    /// The repository `root` is in, what a dead Yi left in it put right.
    fn of(root: &Path) -> Result<Self, String> {
        let none = "This folder is not a git repository, so there is nothing to commit.";
        let names = [
            "--show-toplevel",
            "--absolute-git-dir",
            "--git-path",
            "index",
        ];
        let names = [&["rev-parse"], &names[..]].concat();
        let names = git(root, None, &names, None).map_err(|why| {
            let absent = why.contains("not a git repository");
            if absent { none.to_owned() } else { why }
        })?;
        let names = lossy(&names);
        let names: Vec<&str> = names.lines().collect();
        let &[top, gitdir, index] = &names[..] else {
            return Err(
                "This folder's path has a line break in it, which is not supported.".to_owned(),
            );
        };
        Ok(Self {
            top: PathBuf::from(top),
            gitdir: PathBuf::from(gitdir),
            index: root.join(index),
        })
    }

    /// What is on disk where a file at `path` would go: something there already, or a file or a
    /// link where one of its folders would be.
    fn held<'a>(&self, path: &'a Path) -> Option<(&'a Path, std::fs::Metadata)> {
        path.ancestors().find_map(|at| {
            let meta = std::fs::symlink_metadata(self.top.join(at)).ok()?;
            (at == path || !meta.is_dir()).then_some((at, meta))
        })
    }

    /// Says that the hooks a commit here runs are in a folder of this one that git ignores: a program
    /// may have changed them, and no list shows it.
    fn unseen_hooks(&self) -> Option<String> {
        let hooks = ["config", "--type=path", "--get-all", "core.hooksPath"];
        let hooks = asked(&self.top, &hooks)?;
        // The last is the one Yi's own gits are given, so that they run none.
        let hooks = self.top.join(hooks.lines().rev().nth(1)?);
        let under = hooks.strip_prefix(&self.top).ok()?;
        let ignored = [
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--",
        ];
        let ignored = ignored
            .map(OsStr::new)
            .into_iter()
            .chain([under.as_os_str()]);
        let ignored = git(&self.top, None, &ignored.collect::<Vec<_>>(), None).ok()?;
        (!ignored.is_empty()).then(|| {
            format!(
                "The hooks here are in {}, which git ignores: a change to them is not in this list, and a commit or push runs them.",
                under.display()
            )
        })
    }

    fn head(&self) -> Option<String> {
        asked(&self.top, &["rev-parse", "-q", "--verify", "HEAD"])
    }

    /// What must end before a person's own commit can be made here.
    fn busy(&self) -> Option<String> {
        let unmerged = ["diff", "--name-only", "-z", "--diff-filter=U"];
        let unmerged = git(&self.top, None, &unmerged, None).unwrap_or_default();
        let conflict = names(&unmerged).next().map(|path| {
            let path = lossy(path);
            format!("Some files still have a conflict to settle, such as {path}. Settle each and `git add` it, then commit.")
        });
        let doing = [
            ("MERGE_HEAD", "A merge", "git merge --abort"),
            (
                "CHERRY_PICK_HEAD",
                "A cherry-pick",
                "git cherry-pick --abort",
            ),
            ("REVERT_HEAD", "A revert", "git revert --abort"),
            ("rebase-merge", "A rebase", "git rebase --abort"),
            ("rebase-apply", "A rebase", "git rebase --abort"),
        ];
        let doing = doing
            .into_iter()
            .find(|(name, ..)| self.gitdir.join(name).exists());
        let doing = doing.map(|(_, what, stop)| {
            format!("{what} is in progress here. Finish it, or stop it with `{stop}`, then commit.")
        });
        doing.or(conflict)
    }

    /// The branch it is on; refuses when that is not the one an app showed. An older app names none.
    fn still_on(&self, shown: Option<&str>) -> Result<Option<String>, String> {
        let on = steady(|| branch(self))?;
        if shown.is_none() || shown == on.as_deref() {
            return Ok(on);
        }
        let on = on.as_deref().unwrap_or("no branch");
        let shown = shown.unwrap_or_default();
        Err(format!(
            "This folder is on {on} now, not {shown}. Look again first."
        ))
    }

    /// `HEAD`'s tree in an index at `at`, its file stamps kept so git need not read every file.
    fn clean_index(&self, head: Option<&str>, at: &Path) -> Result<(), String> {
        if let Some(head) = head {
            if self.index.exists() {
                yi_tools::copy_index(&self.index, at).map_err(|error| error.to_string())?;
            }
            git(&self.top, Some(at), &["read-tree", "--reset", head], None)?;
        }
        Ok(())
    }
}

/// `git diff --raw -z`: one file's modes, letter and names.
struct Raw {
    modes: [String; 2],
    /// Its bytes in the last commit, by the name git keeps them under.
    blob: String,
    was: u64,
    letter: char,
    from: Vec<u8>,
    to: Vec<u8>,
}

fn raws(out: &[u8]) -> Option<(Vec<Raw>, &[u8])> {
    let (mut rows, mut rest) = (Vec::new(), out);
    let field = |rest: &mut &[u8]| {
        let end = rest.iter().position(|byte| *byte == 0)?;
        let (one, after) = rest.split_at_checked(end)?;
        *rest = after.get(1..)?;
        Some(one.to_vec())
    };
    while rest.first() == Some(&b':') {
        let head = String::from_utf8(field(&mut rest)?).ok()?;
        let mut words = head.trim_start_matches(':').split(' ');
        let modes = [words.next()?.to_owned(), words.next()?.to_owned()];
        let blob = words.next()?.to_owned();
        let letter = words.nth(1)?.chars().next()?;
        let from = field(&mut rest)?;
        let to = match letter {
            'R' | 'C' => field(&mut rest)?,
            _ => from.clone(),
        };
        rows.push(Raw {
            modes,
            blob,
            was: 0,
            letter,
            from,
            to,
        });
    }
    Some((rows, rest))
}

/// One hunk of a section: its header's numbers and its lines, the header's words past `@@` kept.
struct Hunk {
    id: String,
    old: (u64, u64),
    new: (u64, u64),
    body: Vec<u8>,
}

/// A file with uncommitted work: what the apps are told of it, and the bytes it is made from.
struct Found {
    file: ChangedFile,
    raw: Raw,
    /// The patch's lines before its hunks, names left out; none for a file with no patch.
    head: Option<Vec<Vec<u8>>>,
    hunks: Vec<Hunk>,
}

/// The folder read once: `base` is an index holding exactly `HEAD`.
struct Look {
    scratch: Scratch,
    repo: Repo,
    head: Option<String>,
    base: PathBuf,
    found: Vec<Found>,
    total: usize,
}

fn short(bytes: &[u8]) -> String {
    hash(bytes).chars().take(16).collect()
}

fn os(bytes: &[u8]) -> &OsStr {
    OsStr::from_bytes(bytes)
}

fn lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The names of a `-z` list.
fn names(out: &[u8]) -> impl Iterator<Item = &[u8]> {
    out.split(|byte| *byte == 0).filter(|name| !name.is_empty())
}

/// NUL-ended names, as `--pathspec-file-nul` and `-z` read them.
fn list<'a>(names: impl Iterator<Item = &'a [u8]>) -> Vec<u8> {
    names.flat_map(|name| [name, b"\0"].concat()).collect()
}

fn write(at: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(at, bytes).map_err(|error| format!("{}: {error}", at.display()))
}

const DIFF: [&str; 12] = [
    "diff",
    "--raw",
    "-z",
    "-M",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--no-relative",
    "--full-index",
    "--submodule=short",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

/// Before a git that is given names: on a Mac it would write a name with loose accents another way
/// than its own list has it. Incident: one such file refused the whole list for good.
const AS_NAMED: [&str; 2] = ["-c", "core.precomposeunicode=false"];
/// How often [`sections`] may ask again, to find the files that keep the others from being read.
const READ_TRIES: usize = 64;

/// The files the last commit has and an index lacks.
const GONE: [&str; 3] = ["--cached", "--no-renames", "--diff-filter=D"];
const UNREAD: &str = "git's list of changes could not be read";
const MOVING: &str = "The files are changing as they are read. Look again in a moment.";

/// Takes `paths` out of `index`, whatever is on disk.
fn forget<'a>(
    top: &Path,
    index: &Path,
    scratch: &Scratch,
    paths: impl Iterator<Item = &'a [u8]>,
) -> Result<(), String> {
    let at = scratch.at("forgotten");
    write(&at, &list(paths))?;
    let remove = ["update-index", "--force-remove", "-z", "--stdin"];
    git(top, Some(index), &remove, Some(&at)).map(drop)
}

/// How big each file was in the last commit: a patch holds what left a file as well.
fn measure<'a>(
    top: &Path,
    scratch: &Scratch,
    raws: impl Iterator<Item = &'a mut Raw>,
) -> Result<(), String> {
    let raws: Vec<&mut Raw> = raws.collect();
    let at = scratch.at("blobs");
    let blobs: Vec<&str> = raws.iter().map(|raw| raw.blob.as_str()).collect();
    write(&at, (blobs.join("\n") + "\n").as_bytes())?;
    let size = ["cat-file", "--batch-check=%(objectsize)"];
    let sizes = lossy(&git(top, None, &size, Some(&at))?);
    for (raw, size) in raws.into_iter().zip(sizes.lines()) {
        // A new file's name is all zeros, which git calls missing.
        raw.was = size.parse().unwrap_or(0);
    }
    Ok(())
}

/// A file a commit takes, with its patch, or none where it is taken whole.
type Picked<'a> = (&'a Found, Option<Vec<u8>>);

/// Puts `fresh` in an index, with `more` only as files to come. Incident: git adds none of them when
/// one is gone since, so a build's passing file hid every new file.
fn add(
    (top, index): (&Path, &Path),
    at: &Path,
    mut fresh: Vec<&[u8]>,
    (set, more): (&[&str], &[&str]),
) -> Result<(), String> {
    let add = [
        "add",
        "-f",
        "--ignore-errors",
        "--pathspec-from-file=-",
        "--pathspec-file-nul",
    ];
    let add = [set, &add[..], more].concat();
    if !fresh.is_empty() {
        // Invariant: no name goes to git that the index has a repository under, whatever is on disk:
        // git runs a status in each, and a filter an agent wrote there is in no sandbox.
        let held = git(top, Some(index), &["ls-files", "-s", "-z"], None)?;
        let at = |row: &[u8]| row.iter().position(|byte| *byte == b'\t');
        let nested: Vec<&[u8]> = names(&held)
            .filter(|row| row.starts_with(b"160000 "))
            .filter_map(|row| row.get(at(row)?.checked_add(1)?..))
            .collect();
        let over = |name: &[u8]| {
            let mut under = nested.iter().filter_map(|at| at.strip_prefix(name));
            under.any(|rest| matches!(rest.first(), None | Some(b'/')))
        };
        fresh.retain(|name| !over(name));
    }
    for _ in 0..3 {
        if fresh.is_empty() {
            return Ok(());
        }
        write(at, &list(fresh.iter().copied()))?;
        match git(top, Some(index), &add, Some(at)) {
            Err(why) if why.contains("did not match any file") => {
                fresh.retain(|name| std::fs::symlink_metadata(top.join(os(name))).is_ok());
            }
            _one_cannot_be_read => return Ok(()),
        }
    }
    Err(MOVING.to_owned())
}

impl Look {
    /// Incident: a `HEAD` git was not let read passed for a folder with no commit yet.
    fn at(root: &Path) -> Result<Self, String> {
        steady(|| Self::read(root)).flatten()
    }

    fn read(root: &Path) -> Result<Self, String> {
        let repo = Repo::of(root)?;
        sweep(&repo);
        let scratch = Scratch::new(&repo.gitdir)?;
        let head = repo.head();
        let (base, seen) = (scratch.at("base"), scratch.at("seen"));
        repo.clean_index(head.as_deref(), &base)?;
        if base.exists() {
            yi_tools::copy_index(&base, &seen).map_err(|error| error.to_string())?;
        }
        let top = &repo.top;
        let others = ["ls-files", "-z", "--others", "--exclude-standard"];
        let mut fresh = git(top, Some(&seen), &others, None)?;
        if !fresh.is_ascii() {
            // On a Mac a tracked name with loose accents is listed as new by its other spelling.
            let as_named = [&AS_NAMED[..], &others].concat();
            let as_named = git(top, Some(&seen), &as_named, None)?;
            let place = |name: &[u8]| inode(&top.join(os(name)));
            let new: BTreeSet<_> = names(&as_named).map(place).collect();
            let new = names(&fresh).filter(|name| name.is_ascii() || new.contains(&place(name)));
            fresh = list(new);
        }
        // A file someone staged past `.gitignore` is their work too.
        let staged = ["diff", "--cached", "--name-only", "-z", "--no-renames"];
        let staged = |only| git(top, None, &[&staged[..], &[only]].concat(), None);
        fresh.extend(staged("--diff-filter=A").unwrap_or_default());
        let disk = |name: &&[u8]| std::fs::symlink_metadata(top.join(os(name)));
        let mut fresh: Vec<&[u8]> = names(&fresh)
            // A folder with a repository of its own is listed as `name/` and is not this one's.
            .filter(|name| !name.ends_with(b"/") && disk(name).is_ok())
            .collect();
        fresh.sort_unstable();
        fresh.dedup();
        let unlisted = fresh.len().saturating_sub(MAX_FILES);
        fresh.truncate(MAX_FILES);
        // So is a file they took out and left on disk, which its text there would hide.
        let out = staged("--diff-filter=D").unwrap_or_default();
        let out: Vec<&[u8]> = names(&out)
            .filter(|name| disk(name).is_ok_and(|meta| !meta.is_dir()))
            .collect();
        if !out.is_empty() {
            forget(top, &seen, &scratch, out.iter().copied())?;
        }
        add(
            (top, &seen),
            &scratch.at("names"),
            fresh.clone(),
            (&[], &["-N"]),
        )?;
        let listed = git(top, Some(&seen), &DIFF, None)?;
        let mut raw = raws(&listed).ok_or(UNREAD)?.0;
        // What `seen` no longer holds: what was taken out, and a file a folder now stands for.
        let mut gone = Vec::new();
        if head.is_some() && !(fresh.is_empty() && out.is_empty()) {
            gone = raws(&git(top, Some(&seen), &[&DIFF[..], &GONE].concat(), None)?)
                .ok_or(UNREAD)?
                .0;
        }
        let total = raw
            .len()
            .saturating_add(gone.len())
            .saturating_add(unlisted);
        gone.truncate(MAX_FILES);
        raw.truncate(MAX_FILES.saturating_sub(gone.len()));
        measure(top, &scratch, raw.iter_mut().chain(&mut gone))?;
        let mut room = (PATCH_CAP, READ_TRIES);
        let mut found = Vec::new();
        // Only what the list calls renamed is looked at as such: over fewer names git finds others.
        let (renamed, raw): (Vec<Raw>, Vec<Raw>) =
            raw.into_iter().partition(|raw| raw.from != raw.to);
        for (raws, cached) in [(gone, &GONE[..]), (renamed, &[]), (raw, &["--no-renames"])] {
            let (shown, whole): (Vec<Raw>, Vec<Raw>) =
                raws.into_iter().partition(|raw| raw.blocked(top).is_none());
            found.extend(whole.into_iter().map(|raw| Found::whole(top, raw)));
            if !shown.is_empty() {
                let said = scratch.at("said");
                found.extend(sections((top, &seen, &said), cached, shown, &mut room));
            }
        }
        found.sort_by(|a, b| a.raw.to.cmp(&b.raw.to));
        Ok(Self {
            scratch,
            repo,
            head,
            base,
            found,
            total,
        })
    }

    fn file(&self, path: &str) -> Option<&Found> {
        self.found.iter().find(|found| found.file.path == path)
    }

    /// The files of `pieces`, or each path that moved since it was shown.
    fn pick(&self, pieces: &[CommitPiece]) -> Result<Vec<Picked<'_>>, Vec<String>> {
        let (mut picked, mut moved) = (Vec::new(), Vec::new());
        for piece in pieces {
            let Some(found) = self.file(&piece.path).filter(|found| !found.file.fixed) else {
                moved.push(piece.path.clone());
                continue;
            };
            let all = piece.hunks.is_empty();
            let known = |id: &String| found.hunks.iter().any(|hunk| hunk.id == *id);
            let still = match all {
                true => found.file.id == piece.id,
                false => !found.file.hunks.is_empty() && piece.hunks.iter().all(known),
            };
            if !still {
                moved.push(piece.path.clone());
                continue;
            }
            let on = |hunk: &Hunk| all || piece.hunks.contains(&hunk.id);
            let patch = |head: &Vec<Vec<u8>>| found.patch(head, all, on);
            picked.push((found, found.head.as_ref().map(patch)));
        }
        match moved.is_empty() {
            true => Ok(picked),
            false => Err(moved),
        }
    }
}

impl Raw {
    /// Why this file is one whole piece with no patch.
    fn blocked(&self, top: &Path) -> Option<String> {
        if self.modes.iter().any(|mode| mode == SUBMODULE) {
            return Some("A submodule: commit it with git in a terminal.".to_owned());
        }
        if self.letter == 'T' {
            return Some(
                "It became a link, or stopped being one: it is committed whole.".to_owned(),
            );
        }
        let meta = std::fs::symlink_metadata(top.join(os(&self.to))).ok();
        let bytes = meta.map_or(0, |meta| meta.len()).max(self.was);
        (bytes > FILE_CAP).then(|| {
            format!(
                "[… {bytes} bytes, not shown past {FILE_CAP} (FILE_CAP); ticking it commits the whole file]"
            )
        })
    }

    fn file(&self) -> ChangedFile {
        // A change of mode is no line of a patch, so it is said.
        let mode = match (self.modes[0].as_str(), self.modes[1].as_str()) {
            ("100644", "100755") => Some("It can now be run as a program."),
            ("100755", "100644") => Some("It can no longer be run as a program."),
            _ => None,
        };
        ChangedFile {
            path: lossy(&self.to),
            from: (self.from != self.to).then(|| lossy(&self.from)),
            state: match self.letter {
                'A' => FileState::New,
                'D' => FileState::Deleted,
                'R' => FileState::Renamed,
                _ => FileState::Modified,
            },
            note: mode.map(str::to_owned),
            fixed: self.modes.iter().any(|mode| mode == SUBMODULE),
            ..ChangedFile::default()
        }
    }
}

/// What moves when a file with no patch does.
fn stamp(at: &Path) -> String {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::symlink_metadata(at) else {
        return "gone".to_owned();
    };
    let words = [
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    ];
    let (ino, len, mode) = (meta.ino(), meta.len(), meta.mode());
    short(format!("{words:?}{ino}:{len}:{mode}").as_bytes())
}

/// [`read_sections`] of `shown`, halved until a file that cannot be read stands alone, as one whole
/// piece that says so. Invariant: no file takes the others off the list.
fn sections(
    at: (&Path, &Path, &Path),
    more: &[&str],
    mut shown: Vec<Raw>,
    room: &mut (usize, usize),
) -> Vec<Found> {
    let why = match read_sections(at, more, &shown, &mut room.0) {
        Ok(found) => return found,
        Err(why) => why,
    };
    room.1 = room.1.saturating_sub(1);
    if shown.len() < 2 || room.1 == 0 {
        let why = why.lines().next().unwrap_or_default();
        let unread = |raw| {
            Found::noted(
                at.0,
                raw,
                format!("Its change could not be read ({why}); ticking it commits the whole file."),
            )
        };
        return shown.into_iter().map(unread).collect();
    }
    let rest = shown.split_off(shown.len() / 2);
    let mut found = sections(at, more, shown, room);
    found.extend(sections(at, more, rest, room));
    found
}

/// The sections of one `git diff` over `shown`, each beside the raw row git listed it under. They
/// are read until `room` is full, and each file past it is one whole piece.
fn read_sections(
    (top, index, said): (&Path, &Path, &Path),
    more: &[&str],
    shown: &[Raw],
    room: &mut usize,
) -> Result<Vec<Found>, String> {
    let args = AS_NAMED.iter().chain(&DIFF).chain(more);
    let mut args: Vec<OsString> = args.map(Into::into).collect();
    args.extend(["-p", "-U3", "--"].map(Into::into));
    // A raw row holds two names, two modes, two hashes of 64 at most, a letter and its gaps.
    let mut listed = 1_usize;
    for raw in shown {
        args.push(os(&raw.to).to_owned());
        if raw.from != raw.to {
            args.push(os(&raw.from).to_owned());
        }
        let names = raw.to.len().saturating_add(raw.from.len());
        listed = listed.saturating_add(names).saturating_add(200);
    }
    let (out, all) = git_upto((top, index), &args, said, listed.saturating_add(*room))?;
    let moving = "it changes as it is read";
    let (rows, patch) = raws(&out).ok_or(moving)?;
    let patch = patch.strip_prefix(b"\0").unwrap_or(patch);
    let mut parts: Vec<Vec<&[u8]>> = Vec::new();
    for line in patch.split_inclusive(|byte| *byte == b'\n') {
        if line.starts_with(b"diff --git ") {
            parts.push(Vec::new());
        }
        if let Some(part) = parts.last_mut() {
            part.push(line);
        }
    }
    let same = rows
        .iter()
        .map(|raw| &raw.to)
        .eq(shown.iter().map(|raw| &raw.to));
    if !same || parts.len() > rows.len() || (all && parts.len() < rows.len()) {
        return Err(moving.to_owned());
    }
    let (mut parts, mut left) = (parts.into_iter(), *room);
    let read = |(raw, was): (Raw, &Raw)| {
        let part = parts.next().unwrap_or_default();
        let bytes = part.iter().map(|line| line.len()).sum();
        let raw = Raw {
            was: was.was,
            ..raw
        };
        // Invariant: a part cut short is never within `room`, since what was read is past it.
        match left.checked_sub(bytes).filter(|_| !part.is_empty()) {
            Some(rest) => {
                left = rest;
                Found::read(top, raw, &part).ok_or_else(|| moving.to_owned())
            }
            None => {
                left = 0;
                Ok(Found::noted(
                    top,
                    raw,
                    format!(
                        "[… not shown: the patches of one answer stop at {PATCH_CAP} bytes (PATCH_CAP); ticking it commits the whole file]"
                    ),
                ))
            }
        }
    };
    let found = rows.into_iter().zip(shown).map(read).collect();
    *room = left;
    found
}

/// `@@ -20,3 +21,4 @@ words`: the two ranges, a count left out being 1.
fn ranges(line: &[u8]) -> Option<((u64, u64), (u64, u64))> {
    let line = std::str::from_utf8(line.split(|byte| *byte == b'@').nth(2)?).ok()?;
    let mut words = line.split_whitespace();
    let range = |word: Option<&str>, sign: char| {
        let word = word?.strip_prefix(sign)?;
        let (start, count) = word.split_once(',').unwrap_or((word, "1"));
        Some((start.parse().ok()?, count.parse().ok()?))
    };
    Some((range(words.next(), '-')?, range(words.next(), '+')?))
}

fn both(one: Option<String>, two: Option<String>) -> Option<String> {
    let said: Vec<String> = one.into_iter().chain(two).collect();
    (!said.is_empty()).then(|| said.join(" "))
}

impl Found {
    /// A file that is one piece with no patch.
    fn whole(top: &Path, raw: Raw) -> Self {
        let mut file = raw.file();
        file.id = stamp(&top.join(os(&raw.to)));
        file.note = both(raw.blocked(top), file.note);
        Self {
            file,
            raw,
            head: None,
            hunks: Vec::new(),
        }
    }

    fn read(top: &Path, raw: Raw, lines: &[&[u8]]) -> Option<Self> {
        let cut = lines.iter().position(|line| line.starts_with(b"@@ "));
        let (head, body) = lines.split_at_checked(cut.unwrap_or(lines.len()))?;
        if head.iter().any(|line| line.starts_with(b"Binary files ")) {
            let mut whole = Self::whole(top, raw);
            let said = "A binary file: it is committed whole.".to_owned();
            whole.file.note = both(Some(said), whole.file.note);
            return Some(whole);
        }
        let mut hunks: Vec<Hunk> = Vec::new();
        for line in body {
            if line.starts_with(b"@@ ") {
                let (old, new) = ranges(line)?;
                hunks.push(Hunk {
                    id: String::new(),
                    old,
                    new,
                    body: Vec::new(),
                });
                continue;
            }
            hunks.last_mut()?.body.extend_from_slice(line);
        }
        // Where a hunk began in the last commit moves only with it, so its twin elsewhere in the
        // file never answers to its id.
        for hunk in &mut hunks {
            let at = hunk.old.0.to_string();
            hunk.id = short(&[at.as_bytes(), b":", &hunk.body].concat());
        }
        let text = lines.concat();
        let mut file = raw.file();
        file.id = short(&text);
        file.patch = lossy(&text);
        let sums = file.hunk_sums();
        let sum = |pick: fn(&(u64, u64)) -> u64| sums.iter().map(pick).fold(0, u64::saturating_add);
        (file.added, file.removed) = (sum(|one| one.0), sum(|one| one.1));
        if matches!(file.state, FileState::Modified | FileState::Renamed) {
            file.hunks = hunks.iter().map(|hunk| hunk.id.clone()).collect();
        }
        let names: [&[u8]; 5] = [
            b"diff --git ",
            b"--- ",
            b"+++ ",
            b"rename from ",
            b"rename to ",
        ];
        let kept = head
            .iter()
            .filter(|line| !names.iter().any(|name| line.starts_with(name)));
        Some(Self {
            file,
            raw,
            head: Some(kept.map(|line| line.to_vec()).collect()),
            hunks,
        })
    }

    /// One whole piece that says why its change is not shown.
    fn noted(top: &Path, raw: Raw, why: String) -> Self {
        let mut whole = Self::whole(top, raw);
        whole.file.note = Some(why);
        whole
    }

    /// This file's patch with only the hunks `picked`. Each one's place counts out the hunks left
    /// behind: git looks for it from there, and a wrong place could match its twin.
    fn patch(&self, head: &[Vec<u8>], all: bool, picked: impl Fn(&Hunk) -> bool) -> Vec<u8> {
        let mut out = self.header(head, all, (&self.raw.from, &self.raw.to));
        let mut left = 0_i128;
        for hunk in &self.hunks {
            if !picked(hunk) {
                left += i128::from(hunk.new.1) - i128::from(hunk.old.1);
                continue;
            }
            let start = u64::try_from(i128::from(hunk.new.0) - left).unwrap_or(0);
            out.extend(hunk.at(hunk.old.0, start));
        }
        out
    }

    /// The patch that undoes one hunk in the file as it is now, or all of the file's change.
    fn undo(&self, head: &[Vec<u8>], one: Option<&Hunk>) -> Vec<u8> {
        let Some(hunk) = one else {
            return self.patch(head, true, |_| true);
        };
        let mut out = self.header(&[], false, (&self.raw.to, &self.raw.to));
        out.extend(hunk.at(hunk.new.0, hunk.new.0));
        out
    }

    /// Names written the one way git reads back whatever is in them. A pick of some hunks leaves
    /// a change of mode out: it is no hunk, so nobody ticked it.
    fn header(&self, head: &[Vec<u8>], all: bool, (from, to): (&[u8], &[u8])) -> Vec<u8> {
        let (a, b) = (quoted(b"a/", from), quoted(b"b/", to));
        let mut out = [b"diff --git ", &a[..], b" ", &b, b"\n"].concat();
        for line in head {
            let mode = line.starts_with(b"old mode ") || line.starts_with(b"new mode ");
            if all || !mode {
                out.extend_from_slice(line);
            }
        }
        if from != to {
            let (from, to) = (quoted(b"", from), quoted(b"", to));
            out.extend([b"rename from ", &from[..], b"\nrename to ", &to, b"\n"].concat());
        }
        if !self.hunks.is_empty() {
            let none = b"/dev/null".to_vec();
            let (a, b) = match self.file.state {
                FileState::New => (none, b),
                FileState::Deleted => (a, none),
                _ => (a, b),
            };
            out.extend([b"--- ", &a[..], b"\n+++ ", &b, b"\n"].concat());
        }
        out
    }
}

impl Hunk {
    fn at(&self, old: u64, new: u64) -> Vec<u8> {
        let header = format!("@@ -{old},{} +{new},{} @@\n", self.old.1, self.new.1);
        [header.as_bytes(), &self.body].concat()
    }
}

/// A name as git's own quoting writes it: every byte that could end or bend it in octal.
fn quoted(prefix: &[u8], name: &[u8]) -> Vec<u8> {
    let mut out = [b"\"", prefix].concat();
    for byte in name {
        match byte {
            b'"' | b'\\' => out.extend([b'\\', *byte]),
            0x20..=0x7e => out.push(*byte),
            _ => out.extend(format!("\\{byte:03o}").as_bytes()),
        }
    }
    out.push(b'"');
    out
}

/// Answers `_yi/changes` for the folder `root`: `writing` is the files from [`editing`], `seen` the
/// answer the client already shows.
pub fn changes(home: &Path, root: &Path, writing: &[PathBuf], seen: Option<&str>) -> ChangesResult {
    static LOOKING: Mutex<BTreeMap<PathBuf, Arc<Mutex<()>>>> = Mutex::new(BTreeMap::new());
    let mut all = LOOKING.lock().unwrap_or_else(PoisonError::into_inner);
    let turn = Arc::clone(all.entry(root.to_path_buf()).or_default());
    drop(all);
    let one = turn.lock().unwrap_or_else(PoisonError::into_inner);
    let (result, top) = match Look::at(root) {
        Ok(look) => {
            let top = Some(look.repo.top.clone());
            (steady(|| listed(home, root, look, writing)), top)
        }
        // What runs here is told though the list is not.
        Err(why) => (Err(why), repo_of(root).ok().map(|repo| repo.top)),
    };
    let mut result = result.unwrap_or_else(|why| ChangesResult {
        refused: Some(why),
        ..ChangesResult::default()
    });
    drop(one);
    result.id = short(&serde_json::to_vec(&result).unwrap_or_default());
    let running = top.and_then(|top| running_in(&top));
    if seen == Some(&result.id) {
        result = ChangesResult {
            id: result.id,
            same: true,
            ..ChangesResult::default()
        };
    }
    result.running = running.map(|run| run.shown());
    result
}

fn listed(home: &Path, root: &Path, look: Look, writing: &[PathBuf]) -> ChangesResult {
    let (repo, head, total) = (&look.repo, &look.head, look.total);
    let writing: Vec<PathBuf> = writing.iter().map(|path| real(path)).collect();
    let on = branch(repo);
    let to = on.as_deref().map_or(Ok(None), |on| where_to(repo, on));
    let mut result = ChangesResult {
        note: to.as_ref().err().cloned(),
        push: to.ok().flatten(),
        branch: on,
        head: head.as_ref().map(|sha| sha.chars().take(8).collect()),
        refused: repo.busy(),
        ..ChangesResult::default()
    };
    let (root, top) = (real(root), real(&repo.top));
    if let Some(under) = root.strip_prefix(top).ok().filter(|p| *p != Path::new("")) {
        let under = under.display();
        let said = format!("This chat is in {under}; what shows here is the whole repository's.");
        result.note = both(Some(said), result.note);
    }
    result.note = both(result.note, both(kept(repo), repo.unseen_hooks()));
    if total > look.found.len() {
        result.cut = Some(format!(
            "[… {} of {total} changed files shown: MAX_FILES is {MAX_FILES}; `git status` in the folder lists the rest]",
            look.found.len()
        ));
    }
    for found in look.found {
        let at = real(&repo.top.join(os(&found.raw.to)));
        let mut file = found.file;
        file.editing = writing.contains(&at);
        file.unsaved = draft_file(home, &at).is_file();
        result.files.push(file);
    }
    result
}

/// The files the newest writing step of a running turn names: the ones Yi is still editing. A
/// session in a checkout of its own names files there, not under `root`.
pub fn editing(session: &crate::AgentSession, root: &Path) -> Vec<PathBuf> {
    use yi_types::message::{AgentMessage, Content};
    if session.status() != crate::Status::Running {
        return Vec::new();
    }
    let Some(store) = session.store() else {
        return Vec::new();
    };
    let newest = yi_session::lock_session(&store).find_on_branch("main", |entry| {
        let yi_types::entry::Entry::Message { message, .. } = entry else {
            return None;
        };
        let AgentMessage::Assistant { content, .. } = message else {
            // The turn's own prompt: nothing it has written lies before this.
            return matches!(message, AgentMessage::User { .. }).then(Vec::new);
        };
        let written: Vec<PathBuf> = (content.iter())
            .filter_map(|block| match block {
                Content::ToolCall {
                    name, arguments, ..
                } if name != "read" => Some(yi_context::details::call_paths(name, arguments)),
                _ => None,
            })
            .flatten()
            .map(PathBuf::from)
            .collect();
        (!written.is_empty()).then_some(written)
    });
    let own = session.lane().and_then(|lane| lane.path());
    let base = own.as_deref().unwrap_or(root);
    let written = newest.unwrap_or_default().into_iter();
    written.map(|path| base.join(path)).collect()
}

#[cfg(test)]
mod tests {
    /// Dies when one file that is gone since the folder was listed hides every other new file.
    #[test]
    fn a_file_gone_meanwhile_hides_no_other() -> Result<(), Box<dyn std::error::Error>> {
        let root = std::env::temp_dir().join(format!("yi-commit-gone-{}", std::process::id()));
        let _left_before = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root)?;
        crate::lane::hostgit::git(&root, &["init", "-q"])?;
        std::fs::write(root.join("new 日本"), "x\n")?;
        let fresh = vec!["gone ü".as_bytes(), "new 日本".as_bytes()];
        super::add(
            (&root, &root.join(".git/index")),
            &root.join("names"),
            fresh,
            (&[], &["-N"]),
        )?;
        let listed = crate::lane::hostgit::git(&root, &["ls-files", "-z"])?;
        std::fs::remove_dir_all(&root)?;
        assert_eq!(listed, "new 日本\0");
        Ok(())
    }

    /// Dies when a change of any size is read whole, or one that fits is called cut.
    #[test]
    fn reading_stops_one_byte_past_the_cap() -> Result<(), Box<dyn std::error::Error>> {
        let root = std::env::temp_dir().join(format!("yi-commit-upto-{}", std::process::id()));
        let _left_before = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root)?;
        crate::lane::hostgit::git(&root, &["init", "-q"])?;
        std::fs::write(root.join("large"), "日本\n".repeat(200_000))?;
        let blob = crate::lane::hostgit::git(&root, &["hash-object", "-w", "large"])?;
        let (index, said) = (root.join(".git/index"), root.join("said"));
        let read = |cap| {
            super::git_upto(
                (&root, &index),
                &["cat-file", "-p", blob.trim()],
                &said,
                cap,
            )
        };
        let size = 1_400_000;
        for (cap, length, all) in [(size, size, true), (size - 1, size, false), (9, 10, false)] {
            let (out, whole) = read(cap)?;
            assert_eq!((out.len(), whole), (length, all), "a cap of {cap}");
        }
        std::fs::remove_dir_all(&root)?;
        Ok(())
    }
}
