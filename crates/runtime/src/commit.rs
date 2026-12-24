//! A folder's uncommitted work as pieces a person can tick, read against `HEAD` through an index
//! of its own, so what anyone has staged is neither read nor moved.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use yi_types::commit::{ChangedFile, ChangesResult, CommitPiece, FileState, PushTo};
use yi_types::draft::{draft_file, hash};

mod make;
mod message;

use make::running_in;
pub use make::{Guard, Run, TOLD_EVERY, begin, commit, push, running, stop};
pub use message::draft_message;

/// Files one answer lists; one more is counted in its `[…]` row.
pub const MAX_FILES: usize = 500;
/// A file past this many bytes is one whole piece with no patch shown.
pub const FILE_CAP: u64 = 1 << 20;
/// The patches of one answer together; a file past it is one whole piece.
pub const PATCH_CAP: usize = 4 << 20;

const SUBMODULE: &str = "160000";

/// A folder that goes with whoever holds it: an index beside what is fed to git.
struct Scratch(PathBuf);

impl Scratch {
    fn new(parent: &Path) -> Result<Self, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let at = parent.join(format!("yi-commit-{}-{n}", std::process::id()));
        let _left_by_a_dead_process = std::fs::remove_dir_all(&at);
        yi_session::create_owner_only_dir(&at)
            .map_err(|error| format!("{}: {error}", at.display()))?;
        Ok(Self(at))
    }

    fn at(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _nothing_reads_it = std::fs::remove_dir_all(&self.0);
    }
}

/// Every git reading a person's patch is asked for the same bytes, whatever their config says.
const PLAIN: [&str; 14] = [
    "--literal-pathspecs",
    "-c",
    "core.quotePath=false",
    "-c",
    "diff.noprefix=false",
    "-c",
    "diff.mnemonicPrefix=false",
    "-c",
    "diff.suppressBlankEmpty=false",
    "-c",
    "diff.interHunkContext=0",
    "-c",
    "apply.ignoreWhitespace=no",
    "--no-optional-locks",
];

struct Repo {
    top: PathBuf,
    gitdir: PathBuf,
    index: PathBuf,
}

fn asked(root: &Path, args: &[&str]) -> Option<String> {
    let out = git(root, None, args, None).ok()?;
    let text = String::from_utf8(out).ok()?;
    let text = text.strip_suffix('\n').unwrap_or(&text);
    (!text.is_empty()).then(|| text.to_owned())
}

/// One git over `index` (the folder's own when none), `input` a file it reads; its bytes, or what
/// it said. Reading a repository has no deadline: a big one takes as long as it takes.
fn git(
    cwd: &Path,
    index: Option<&Path>,
    args: &[impl AsRef<OsStr>],
    input: Option<&Path>,
) -> Result<Vec<u8>, String> {
    let mut command = yi_tools::host_command("git", cwd).map_err(|error| error.to_string())?;
    command.current_dir(cwd).args(PLAIN).args(args);
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    match input {
        Some(at) => command.stdin(std::fs::File::open(at).map_err(|error| error.to_string())?),
        None => command.stdin(std::process::Stdio::null()),
    };
    let out = command.output().map_err(|error| error.to_string())?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
}

impl Repo {
    fn of(root: &Path) -> Result<Self, String> {
        let none = "This folder is not a git repository, so there is nothing to commit.";
        let names = [
            "--show-toplevel",
            "--absolute-git-dir",
            "--git-path",
            "index",
        ];
        let names = asked(root, &[&["rev-parse"], &names[..]].concat()).ok_or(none)?;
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

    fn head(&self) -> Option<String> {
        asked(&self.top, &["rev-parse", "-q", "--verify", "HEAD"])
    }

    /// What must end before a person's own commit can be made here.
    fn busy(&self) -> Option<String> {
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
        let (_, what, stop) = doing
            .into_iter()
            .find(|(name, ..)| self.gitdir.join(name).exists())?;
        Some(format!(
            "{what} is in progress here. Finish it, or stop it with `{stop}`, then commit."
        ))
    }

    /// `HEAD`'s tree in an index at `at`, its file stamps kept so git need not read every file.
    fn clean_index(&self, head: Option<&str>, at: &Path) -> Result<(), String> {
        if let Some(head) = head {
            if self.index.exists() {
                std::fs::copy(&self.index, at).map_err(|error| error.to_string())?;
            }
            git(&self.top, Some(at), &["read-tree", "--reset", head], None)?;
        }
        Ok(())
    }
}

/// `git diff --raw -z`: one file's modes, letter and names.
struct Raw {
    modes: [String; 2],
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
        let letter = words.nth(2)?.chars().next()?;
        let from = field(&mut rest)?;
        let to = match letter {
            'R' | 'C' => field(&mut rest)?,
            _ => from.clone(),
        };
        rows.push(Raw {
            modes,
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

impl Look {
    fn at(root: &Path) -> Result<Self, String> {
        let repo = Repo::of(root)?;
        let scratch = Scratch::new(&repo.gitdir)?;
        let head = repo.head();
        let (base, seen) = (scratch.at("base"), scratch.at("seen"));
        repo.clean_index(head.as_deref(), &base)?;
        if base.exists() {
            std::fs::copy(&base, &seen).map_err(|error| error.to_string())?;
        }
        let top = &repo.top;
        let others = ["ls-files", "-z", "--others", "--exclude-standard"];
        let mut fresh = git(top, Some(&seen), &others, None)?;
        // A file someone staged past `.gitignore` is their work too.
        let staged = ["diff", "--cached", "--name-only", "-z", "--diff-filter=A"];
        fresh.extend(git(top, None, &staged, None).unwrap_or_default());
        let mut fresh: Vec<&[u8]> = fresh
            .split(|byte| *byte == 0)
            // A folder with a repository of its own is listed as `name/` and is not this one's.
            .filter(|name| !name.is_empty() && !name.ends_with(b"/"))
            .filter(|name| std::fs::symlink_metadata(top.join(os(name))).is_ok())
            .collect();
        fresh.sort_unstable();
        fresh.dedup();
        let unlisted = fresh.len().saturating_sub(MAX_FILES);
        fresh.truncate(MAX_FILES);
        if !fresh.is_empty() {
            let names = scratch.at("names");
            write(&names, &list(fresh.into_iter()))?;
            let add = ["add", "-N", "-f", "--ignore-errors"];
            let from = ["--pathspec-from-file=-", "--pathspec-file-nul"];
            let _one_unreadable_file =
                git(top, Some(&seen), &[&add[..], &from].concat(), Some(&names));
        }
        let out = git(top, Some(&seen), &DIFF, None)?;
        let (mut raw, _) = raws(&out).ok_or("git's list of changes could not be read")?;
        let total = raw.len().saturating_add(unlisted);
        raw.truncate(MAX_FILES);
        let (shown, whole): (Vec<Raw>, Vec<Raw>) =
            raw.into_iter().partition(|raw| raw.blocked(top).is_none());
        let mut found: Vec<Found> = whole
            .into_iter()
            .map(|raw| Found::whole(top, raw))
            .collect();
        if !shown.is_empty() {
            found.extend(sections(top, &seen, &shown)?);
        }
        found.sort_by(|a, b| a.raw.to.cmp(&b.raw.to));
        let mut room = PATCH_CAP;
        for one in &mut found {
            match room.checked_sub(one.file.patch.len()) {
                Some(left) => room = left,
                None => one.unshown(format!(
                    "[… not shown: the patches of one answer stop at {PATCH_CAP} bytes (PATCH_CAP); ticking it commits the whole file]"
                )),
            }
        }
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

    /// The patch of `pieces` and the files among them that have none, or each path that moved
    /// since it was shown.
    fn pick(&self, pieces: &[CommitPiece]) -> Result<(Vec<u8>, Vec<&Found>), Vec<String>> {
        let (mut patch, mut whole, mut moved) = (Vec::new(), Vec::new(), Vec::new());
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
            } else if let Some(head) = &found.head {
                let picked = |hunk: &Hunk| all || piece.hunks.contains(&hunk.id);
                patch.extend(found.patch(head, all, picked));
            } else {
                whole.push(found);
            }
        }
        match moved.is_empty() {
            true => Ok((patch, whole)),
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
        let meta = std::fs::symlink_metadata(top.join(os(&self.to))).ok()?;
        (meta.len() > FILE_CAP).then(|| {
            format!(
                "[… {} bytes, not shown past {FILE_CAP} (FILE_CAP); ticking it commits the whole file]",
                meta.len()
            )
        })
    }

    fn state(&self) -> FileState {
        match self.letter {
            'A' => FileState::New,
            'D' => FileState::Deleted,
            'R' => FileState::Renamed,
            _ => FileState::Modified,
        }
    }

    fn file(&self) -> ChangedFile {
        ChangedFile {
            path: lossy(&self.to),
            from: (self.from != self.to).then(|| lossy(&self.from)),
            state: self.state(),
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

/// The sections of one `git diff` over `shown`, each beside the raw row git listed it under.
fn sections(top: &Path, index: &Path, shown: &[Raw]) -> Result<Vec<Found>, String> {
    let mut args: Vec<OsString> = DIFF.iter().map(Into::into).collect();
    args.extend(["-p", "-U3", "--"].map(Into::into));
    for raw in shown {
        args.push(os(&raw.to).to_owned());
        if raw.from != raw.to {
            args.push(os(&raw.from).to_owned());
        }
    }
    let out = git(top, Some(index), &args, None)?;
    let moving = "The files are changing as they are read. Look again in a moment.";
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
    if parts.len() != rows.len() {
        return Err(moving.to_owned());
    }
    let read = |(raw, lines): (Raw, Vec<&[u8]>)| Found::read(top, raw, &lines);
    rows.into_iter()
        .zip(parts)
        .map(|one| read(one).ok_or_else(|| moving.to_owned()))
        .collect()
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

impl Found {
    /// A file that is one piece with no patch.
    fn whole(top: &Path, raw: Raw) -> Self {
        let mut file = raw.file();
        file.id = stamp(&top.join(os(&raw.to)));
        file.note = raw.blocked(top);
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
            whole.file.note = Some("A binary file: it is committed whole.".to_owned());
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

    fn unshown(&mut self, note: String) {
        self.file.patch = String::new();
        self.file.hunks = Vec::new();
        self.file.note = Some(note);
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

/// Where a push of `branch` goes, always to the branch of its own name.
fn push_to(repo: &Repo, branch: &str) -> Option<PushTo> {
    let top = &repo.top;
    let remotes = asked(top, &["remote"])?;
    let config = |key: &str| asked(top, &["config", "--get", key]);
    let named = [
        format!("branch.{branch}.pushRemote"),
        "remote.pushDefault".to_owned(),
        format!("branch.{branch}.remote"),
    ];
    let known = |name: &String| remotes.lines().any(|remote| remote == name);
    let remote = (named.iter().find_map(|key| config(key).filter(known)))
        .or_else(|| Some("origin".to_owned()).filter(known))
        .or_else(|| remotes.lines().next().map(str::to_owned))?;
    let there = format!("refs/remotes/{remote}/{branch}");
    let new = asked(top, &["rev-parse", "-q", "--verify", &there]).is_none();
    let count = match new {
        true => vec![
            "HEAD".to_owned(),
            "--not".to_owned(),
            format!("--remotes={remote}"),
        ],
        false => vec![format!("{there}..HEAD")],
    };
    let args: Vec<&str> = (["rev-list", "--count"].into_iter())
        .chain(count.iter().map(String::as_str))
        .collect();
    let main = branch == crate::lane::hostgit::trunk(top).as_str();
    Some(PushTo {
        remote,
        branch: branch.to_owned(),
        new,
        main: main || matches!(branch, "main" | "master"),
        ahead: asked(top, &args).and_then(|n| n.parse().ok()).unwrap_or(0),
        ..PushTo::default()
    })
}

fn branch(repo: &Repo) -> Option<String> {
    asked(&repo.top, &["symbolic-ref", "-q", "--short", "HEAD"])
}

/// Answers `_yi/changes` for the folder `root`: `writing` is the files from [`editing`], `seen` the
/// answer the client already shows.
pub fn changes(home: &Path, root: &Path, writing: &[PathBuf], seen: Option<&str>) -> ChangesResult {
    let (mut result, running) = match Look::at(root) {
        Ok(look) => {
            let running = running_in(&look.repo.top);
            (listed(home, look, writing), running)
        }
        Err(why) => {
            let refused = Some(why);
            let none = ChangesResult::default();
            (ChangesResult { refused, ..none }, None)
        }
    };
    result.id = short(&serde_json::to_vec(&result).unwrap_or_default());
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

fn listed(home: &Path, look: Look, writing: &[PathBuf]) -> ChangesResult {
    let (repo, head, total) = (&look.repo, &look.head, look.total);
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let writing: Vec<PathBuf> = writing.iter().map(|path| real(path)).collect();
    let on = branch(repo);
    let mut result = ChangesResult {
        push: on.as_deref().and_then(|on| push_to(repo, on)),
        branch: on,
        head: head.as_ref().map(|sha| sha.chars().take(8).collect()),
        refused: repo.busy(),
        ..ChangesResult::default()
    };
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

/// Puts one piece back to what the last commit holds, in the working tree alone: a hunk by its
/// id, or a file's whole change by the file's.
pub fn put_back(root: &Path, path: &str, id: &str) -> Result<(), String> {
    let look = Look::at(root)?;
    let moved = "It changed since it was shown, so nothing was put back. Look at it again.";
    let found = look.file(path).ok_or(moved)?;
    if found.file.fixed {
        return Err(found.file.note.clone().unwrap_or_default());
    }
    if found.file.state == FileState::New {
        return Err("A new file has no earlier version to put back.".to_owned());
    }
    let hunk = found.hunks.iter().find(|hunk| hunk.id == id);
    if hunk.is_none() && found.file.id != id {
        return Err(moved.to_owned());
    }
    let failed = |why: String| format!("It was not put back: {why}");
    let Some(head) = &found.head else {
        let args = ["restore", "--source=HEAD", "--worktree", "--"].map(OsStr::new);
        let args = [&args[..], &[os(&found.raw.to)]].concat();
        return git(&look.repo.top, None, &args, None)
            .map(drop)
            .map_err(failed);
    };
    let at = look.scratch.at("undo");
    write(&at, &found.undo(head, hunk))?;
    let apply = ["apply", "-R", "--whitespace=nowarn", "-"];
    git(&look.repo.top, None, &apply, Some(&at))
        .map(drop)
        .map_err(failed)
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
