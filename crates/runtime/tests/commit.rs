//! A person's commit of chosen pieces over real repositories: what `git show` and `git status`
//! say afterwards is the judge, never what the code under test says of itself.
use std::error::Error;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use yi_runtime::commit::{
    FILE_CAP, Guard, MAX_FILES, PATCH_CAP, changes, commit, push, put_back, stop,
};
use yi_types::commit::{
    ChangedFile, ChangesResult, CommitParams, CommitPiece, CommitResult, Doing, FileState, Picks,
    PushParams,
};

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

/// Thirty numbered lines, so two edits far apart are two pieces.
fn numbered() -> String {
    (1..=30).map(|n| format!("line {n}\n")).collect()
}

/// Its lock is kept beside the folder, as each test's own home is.
fn begin(root: &Path, doing: Doing) -> Result<Guard, String> {
    yi_runtime::commit::begin(&root.with_file_name("home"), root, doing, drop)
}

struct Repo {
    root: PathBuf,
    home: PathBuf,
    _dir: Scratch,
}

fn run(root: &Path, args: &[&str]) -> Result<(bool, String), Box<dyn Error>> {
    #[expect(
        clippy::disallowed_methods,
        reason = "the judge is git itself, as a person would ask it"
    )]
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotePath=false"])
        .args(args)
        .output()?;
    let said = if out.status.success() {
        out.stdout
    } else {
        out.stderr
    };
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&said).into_owned(),
    ))
}

impl Repo {
    /// A repository with no commit yet, its hooks and signing its own whatever the machine's say.
    fn empty(name: &str) -> Result<Self, Box<dyn Error>> {
        let dir = Scratch::new(name)?;
        let (root, home) = (dir.join("repo"), dir.join("home"));
        std::fs::create_dir_all(&root)?;
        std::fs::create_dir_all(&home)?;
        let repo = Self {
            root,
            home,
            _dir: dir,
        };
        repo.git(&["init", "-q", "-b", "work"])?;
        let hooks = repo.root.join(".git/hooks");
        std::fs::create_dir_all(&hooks)?;
        for (key, value) in [
            ("user.name", "t"),
            ("user.email", "t@t"),
            ("commit.gpgsign", "false"),
            ("core.autocrlf", "false"),
            ("core.hooksPath", hooks.to_str().ok_or("path")?),
        ] {
            repo.git(&["config", key, value])?;
        }
        Ok(repo)
    }

    fn with(name: &str, files: &[(&str, &str)]) -> Result<Self, Box<dyn Error>> {
        let repo = Self::empty(name)?;
        for (path, text) in files {
            repo.put(path, text)?;
        }
        repo.git(&["add", "."])?;
        repo.git(&["commit", "-q", "-m", "base"])?;
        Ok(repo)
    }

    fn git(&self, args: &[&str]) -> Result<String, Box<dyn Error>> {
        match run(&self.root, args)? {
            (true, said) => Ok(said),
            (false, said) => Err(format!("git {args:?}: {said}").into()),
        }
    }

    fn put(&self, path: &str, text: impl AsRef<[u8]>) -> TestResult {
        let at = self.root.join(path);
        std::fs::create_dir_all(at.parent().ok_or("parent")?)?;
        std::fs::write(at, text)?;
        Ok(())
    }

    fn hook(&self, name: &str, script: &str) -> TestResult {
        let at = self.root.join(".git/hooks").join(name);
        std::fs::write(&at, format!("#!/bin/sh\n{script}\n"))?;
        std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755))?;
        Ok(())
    }

    fn look(&self) -> ChangesResult {
        changes(&self.home, &self.root, &[], None)
    }

    fn file(&self, path: &str) -> Result<ChangedFile, Box<dyn Error>> {
        let files = self.look().files;
        let shown: Vec<&String> = files.iter().map(|file| &file.path).collect();
        let missing = format!("{path} is not in {shown:?}");
        let mut files = files.iter().filter(|file| file.path == path);
        files.next().cloned().ok_or_else(|| missing.into())
    }

    fn commit(&self, pieces: Vec<CommitPiece>) -> Result<CommitResult, String> {
        let held = begin(&self.root, Doing::Commit)?;
        let asked = CommitParams {
            message: "Take the pieces\n\n# a line that starts with a hash".to_owned(),
            pieces,
            ..CommitParams::default()
        };
        Ok(commit(&self.root, &asked, &held.run))
    }

    fn push(&self, confirm: Option<&str>) -> Result<CommitResult, String> {
        let held = begin(&self.root, Doing::Push)?;
        let asked = PushParams {
            confirm: confirm.map(str::to_owned),
            ..PushParams::default()
        };
        Ok(push(&self.root, &asked, &held.run))
    }

    fn head(&self) -> Result<String, Box<dyn Error>> {
        Ok(self.git(&["rev-parse", "HEAD"])?.trim().to_owned())
    }

    fn unlocked(&self) -> bool {
        !self.root.join(".git/index.lock").exists()
    }
}

fn whole(file: &ChangedFile) -> CommitPiece {
    CommitPiece {
        path: file.path.clone(),
        id: file.id.clone(),
        hunks: Vec::new(),
    }
}

fn hunk(file: &ChangedFile, nth: usize) -> Result<CommitPiece, Box<dyn Error>> {
    let id = file.hunks.get(nth).ok_or("no such hunk")?.clone();
    Ok(CommitPiece {
        hunks: vec![id],
        ..whole(file)
    })
}

fn made(result: &CommitResult) -> Result<&str, Box<dyn Error>> {
    assert_eq!(result.note, None);
    let sha = result.sha.as_deref();
    sha.ok_or_else(|| format!("not committed: {result:?}").into())
}

/// Dies when a commit takes more or less than what was ticked: the second of two edits, beside a
/// file someone had staged, which must be neither committed nor unstaged.
#[test]
fn a_commit_holds_the_ticked_piece_and_what_was_staged_stays_staged() -> TestResult {
    let path = "docs/naïve \"日本\" file.txt";
    let repo = Repo::with(
        "yi-commit-piece",
        &[(path, &numbered()), ("other.txt", "a\n")],
    )?;
    let edited = numbered()
        .replace("line 3\n", "line three\n")
        .replace("line 27\n", "line 27\nnew 日本\n");
    repo.put(path, &edited)?;
    repo.put("other.txt", "a\nstaged\n")?;
    repo.git(&["add", "other.txt"])?;
    let file = repo.file(path)?;
    assert_eq!((file.hunks.len(), file.added, file.removed), (2, 2, 1));
    assert_eq!(file.lines(), [3, 28]);
    let result = repo.commit(vec![hunk(&file, 1)?])?;
    let sha = made(&result)?;
    let shown = repo.git(&["show", "--format=%B", "--name-only", sha])?;
    let message = "Take the pieces\n\n# a line that starts with a hash\n\n\n";
    assert_eq!(
        shown,
        format!("{message}\"{}\"\n", path.replace('"', "\\\""))
    );
    let inside = numbered().replace("line 27\n", "line 27\nnew 日本\n");
    assert_eq!(repo.git(&["show", &format!("HEAD:{path}")])?, inside);
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"])?,
        "other.txt\n"
    );
    assert_eq!(std::fs::read_to_string(repo.root.join(path))?, edited);
    let left = repo.file(path)?;
    assert_eq!((left.hunks.len(), left.lines()), (1, vec![3]));
    Ok(())
}

/// Dies when a piece lands on its twin: two blocks of the same words with the same edit, the
/// first left out, is the case git's own search for a hunk gets wrong.
#[test]
fn the_second_of_two_twins_is_the_one_committed() -> TestResult {
    let block =
        "fn a() {\n    one\n    two\n    three\n    four\n    five\n    six\n    seven\n}\n";
    let repo = Repo::with("yi-commit-twins", &[("a.rs", &block.repeat(3))])?;
    // As many lines as a block has: a place counted wrong lands exactly on the next twin.
    let grown = format!("    four\n{}", "    grown\n".repeat(9));
    let edited = block.replace("    four\n", &grown);
    repo.put("a.rs", edited.repeat(3))?;
    let file = repo.file("a.rs")?;
    assert_eq!(file.hunks.len(), 3);
    made(&repo.commit(vec![hunk(&file, 1)?])?)?;
    let want = [block, &edited, block].concat();
    assert_eq!(repo.git(&["show", "HEAD:a.rs"])?, want);
    Ok(())
}

/// Dies when an id outlives its words, or changes with an edit elsewhere: the first commits text
/// nobody saw, the second drops a person's ticks at every keystroke.
#[test]
fn a_piece_that_moved_since_it_was_shown_is_refused_and_its_neighbour_is_not() -> TestResult {
    let repo = Repo::with("yi-commit-moved", &[("a.txt", &numbered())])?;
    let first = numbered().replace("line 3\n", "line three\n");
    repo.put("a.txt", first.replace("line 27\n", "line x\n"))?;
    let seen = repo.file("a.txt")?;
    repo.put("a.txt", first.replace("line 27\n", "line y\n"))?;
    let head = repo.head()?;
    for stale in [hunk(&seen, 1)?, whole(&seen)] {
        let refused = repo.commit(vec![stale])?;
        assert_eq!(
            refused.refused.as_deref(),
            Some("a.txt changed since it was shown. Nothing was committed; look at it again.")
        );
    }
    assert_eq!(repo.head()?, head);
    made(&repo.commit(vec![hunk(&seen, 0)?])?)?;
    assert_eq!(repo.git(&["show", "HEAD:a.txt"])?, first);
    Ok(())
}

/// Dies when a long rewrite is shown as one piece with the small edits beside it, or committed
/// other than shown: 2,200 lines written anew between two edits of one line.
#[test]
fn a_long_rewrite_is_committed_and_refused_as_its_pieces_are_shown() -> TestResult {
    let text = |new: &dyn Fn(usize) -> bool| -> String {
        let line = |n: usize| match (new(n), n % 3) {
            (true, _) => format!("neu {n} 日本\n"),
            (_, 0) => "}\n".to_owned(),
            _ => format!("é{n}\n"),
        };
        (0..3_000).map(line).collect()
    };
    let (small, long) = (|n| n == 5 || n == 2_990, |n| (500..2_700).contains(&n));
    let repo = Repo::with("yi-commit-long", &[("a.rs", &text(&|_| false))])?;
    let edited = text(&|n| small(n) || long(n));
    repo.put("a.rs", &edited)?;
    let seen = repo.file("a.rs")?;
    assert_eq!(seen.lines(), [6, 501, 2_991]);
    repo.put("a.rs", edited.replace("neu 1600 ", "neu 1600, "))?;
    let refused = repo.commit(vec![hunk(&seen, 1)?])?.refused;
    let why = "a.rs changed since it was shown. Nothing was committed; look at it again.";
    assert_eq!(refused.as_deref(), Some(why));
    repo.put("a.rs", &edited)?;
    made(&repo.commit(vec![hunk(&seen, 1)?])?)?;
    assert_eq!(repo.git(&["show", "HEAD:a.rs"])?, text(&long));
    assert_eq!(repo.file("a.rs")?.lines(), [6, 2_991]);
    Ok(())
}

/// Dies when one kind of change is taken wrongly: each is ticked whole and `git status` must then
/// have nothing left, with the mode, the link and the bytes as they are on disk.
#[test]
fn every_kind_of_file_is_committed_whole_as_it_is() -> TestResult {
    let old = numbered();
    let repo = Repo::with(
        "yi-commit-kinds",
        &[
            ("gone.txt", "x\n"),
            ("old name.txt", &old),
            ("tool.sh", "#!/bin/sh\n"),
            ("crlf.txt", "a\r\nb\r\n"),
            ("to-link", "words\n"),
            ("blob.bin", "\0one"),
            ("no-end.txt", "a\nb"),
        ],
    )?;
    std::fs::remove_file(repo.root.join("gone.txt"))?;
    std::fs::rename(
        repo.root.join("old name.txt"),
        repo.root.join("new näme.txt"),
    )?;
    repo.put("new näme.txt", old.replace("line 9\n", "line nine\n"))?;
    let tool = repo.root.join("tool.sh");
    std::fs::set_permissions(tool, std::fs::Permissions::from_mode(0o755))?;
    repo.put("crlf.txt", "a\r\nb2\r\n")?;
    std::fs::remove_file(repo.root.join("to-link"))?;
    std::os::unix::fs::symlink("crlf.txt", repo.root.join("to-link"))?;
    repo.put("blob.bin", "\0two")?;
    repo.put("no-end.txt", "a\nb\nc")?;
    repo.put("fresh/empty", "")?;
    repo.put("-dash [x]*.txt", "new\n")?;
    let files = repo.look().files;
    let states: Vec<(&str, &FileState)> = (files.iter())
        .map(|file| (file.path.as_str(), &file.state))
        .collect();
    let want = [
        ("-dash [x]*.txt", &FileState::New),
        ("blob.bin", &FileState::Modified),
        ("crlf.txt", &FileState::Modified),
        ("fresh/empty", &FileState::New),
        ("gone.txt", &FileState::Deleted),
        ("new näme.txt", &FileState::Renamed),
        ("no-end.txt", &FileState::Modified),
        ("to-link", &FileState::Modified),
        ("tool.sh", &FileState::Modified),
    ];
    assert_eq!(states, want);
    // One at a time: a file is never helped into the commit by the next one's patch.
    for file in &files {
        made(&repo.commit(vec![whole(&repo.file(&file.path)?)])?)?;
    }
    assert_eq!(repo.git(&["status", "--porcelain"])?, "");
    let link = repo.git(&["ls-tree", "HEAD", "to-link", "tool.sh"])?;
    assert!(
        link.contains("120000 blob") && link.contains("100755 blob"),
        "{link}"
    );
    Ok(())
}

/// Dies when a tick is worth less than its box: a mode change ticked by nobody rides along with
/// one hunk of the same file.
#[test]
fn a_part_of_a_file_leaves_its_mode_out() -> TestResult {
    let repo = Repo::with("yi-commit-mode", &[("a.sh", &numbered())])?;
    let edited = numbered()
        .replace("line 3\n", "x\n")
        .replace("line 27\n", "y\n");
    repo.put("a.sh", edited)?;
    let at = repo.root.join("a.sh");
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755))?;
    made(&repo.commit(vec![hunk(&repo.file("a.sh")?, 0)?])?)?;
    let tree = repo.git(&["ls-tree", "HEAD", "a.sh"])?;
    assert!(tree.starts_with("100644 "), "{tree}");
    Ok(())
}

/// Dies when a hook is skipped, or sees more than was ticked; its own words must reach the person
/// when it refuses, a cut in them said, and the repository must be as it was.
#[test]
fn hooks_see_only_the_ticked_files_and_may_refuse() -> TestResult {
    let repo = Repo::with("yi-commit-hooks", &[("a.txt", "a\n"), ("b.txt", "b\n")])?;
    repo.put("a.txt", "a\n2\n")?;
    repo.put("b.txt", "b\n2\n")?;
    repo.git(&["add", "b.txt"])?;
    repo.hook(
        "pre-commit",
        "git diff --cached --name-only > seen; echo 'the naïve check says no'; exit 1",
    )?;
    let head = repo.head()?;
    let refused = repo.commit(vec![whole(&repo.file("a.txt")?)])?;
    assert_eq!(
        refused.refused.as_deref(),
        Some("Nothing was committed: git or one of its hooks refused.")
    );
    assert_eq!(refused.output, "the naïve check says no\n");
    assert_eq!(std::fs::read_to_string(repo.root.join("seen"))?, "a.txt\n");
    assert_eq!((repo.head()?, repo.unlocked()), (head, true));
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"])?, "b.txt\n");
    let cap = yi_tools::OUTPUT_CAP;
    for size in [cap, cap + 1] {
        repo.hook("pre-commit", &format!("printf '%{size}s' .; exit 1"))?;
        let output = repo.commit(vec![whole(&repo.file("a.txt")?)])?.output;
        let row = format!(
            "[… the first 1 of {size} bytes are not kept: OUTPUT_CAP is {cap}; run the command in a terminal for the rest]\n"
        );
        assert_eq!(output.starts_with(&row), size > cap, "{size}");
        assert!(output.ends_with(" ."), "{size}");
    }
    Ok(())
}

/// Dies when what a hook changed is lost or left half staged: a formatter that rewrites the file
/// and stages it again is in the commit, and the folder is clean of it after.
#[test]
fn a_hook_that_edits_a_file_has_its_edit_committed() -> TestResult {
    let repo = Repo::with("yi-commit-edits", &[("a.txt", "a\n")])?;
    repo.put("a.txt", "a\nb  \n")?;
    repo.hook("pre-commit", "printf 'a\\nb\\n' > a.txt; git add a.txt")?;
    made(&repo.commit(vec![whole(&repo.file("a.txt")?)])?)?;
    assert_eq!(repo.git(&["show", "HEAD:a.txt"])?, "a\nb\n");
    assert_eq!(repo.git(&["status", "--porcelain"])?, "");
    Ok(())
}

/// Dies when a commit made meanwhile is undone by ours: it must stand, ours refused. Made while the
/// hook runs git itself sees it; made while the pieces are read, by a filter, only we can.
#[test]
fn a_commit_made_meanwhile_is_never_undone() -> TestResult {
    let theirs = "unset GIT_INDEX_FILE; git -c core.hooksPath=/dev/null commit -qm theirs b.txt";
    for reading in [false, true] {
        a_commit_is_made(theirs, reading)?;
    }
    Ok(())
}

fn a_commit_is_made(other: &str, reading: bool) -> TestResult {
    let repo = Repo::with("yi-commit-race", &[("a.txt", "a\n"), ("b.txt", "b\n")])?;
    repo.put("a.txt", "a\n2\n")?;
    repo.put("b.txt", "b\n2\n")?;
    if reading {
        repo.put(".git/info/attributes", "a.txt filter=race\n")?;
        let once = format!("[ -e .git/once ] || {{ touch .git/once; {other}; }} >&2; cat");
        repo.git(&["config", "filter.race.clean", &once])?;
        repo.put(".git/once", "")?;
    } else {
        repo.hook("pre-commit", other)?;
    }
    let piece = whole(&repo.file("a.txt")?);
    if reading {
        std::fs::remove_file(repo.root.join(".git/once"))?;
    }
    let refused = repo.commit(vec![piece])?;
    let why = refused.refused.ok_or("it was made")?;
    assert!(
        why.starts_with("Another commit was made here meanwhile."),
        "{why}"
    );
    assert_eq!(repo.git(&["log", "--format=%s"])?, "theirs\nbase\n");
    assert_eq!(repo.git(&["status", "--porcelain"])?, " M a.txt\n");
    assert!(repo.unlocked());
    Ok(())
}

/// Dies when another git's lock is broken or trampled: held for good it is refused by name, and
/// let go of in time the commit goes through.
#[test]
fn a_lock_another_git_holds_is_waited_for_and_never_broken() -> TestResult {
    let repo = Repo::with("yi-commit-lock", &[("a.txt", "a\n")])?;
    repo.put("a.txt", "a\n2\n")?;
    let lock = repo.root.join(".git/index.lock");
    std::fs::write(&lock, "theirs")?;
    let refused = repo.commit(vec![whole(&repo.file("a.txt")?)])?;
    let why = refused.refused.ok_or("it was made")?;
    assert!(
        why.starts_with("Another git is using this folder."),
        "{why}"
    );
    assert_eq!(std::fs::read_to_string(&lock)?, "theirs");
    // The hook runs before the lock is asked for, so the other git lets go a moment after it.
    repo.hook(
        "pre-commit",
        "(sleep 0.3; rm .git/index.lock) >/dev/null 2>&1 &",
    )?;
    made(&repo.commit(vec![whole(&repo.file("a.txt")?)])?)?;
    assert_eq!(repo.git(&["status", "--porcelain"])?, "");
    Ok(())
}

/// Dies when a hook that hangs cannot be stopped, or Stop leaves a commit or a lock behind. A
/// second commit in the same folder is refused while it runs.
#[test]
fn a_running_hook_is_stopped_and_nothing_is_committed() -> TestResult {
    let repo = Repo::with("yi-commit-stop", &[("a.txt", "a\n")])?;
    repo.put("a.txt", "a\n2\n")?;
    repo.hook("pre-commit", "echo waiting; touch started; sleep 600")?;
    let (head, piece) = (repo.head()?, whole(&repo.file("a.txt")?));
    let result = std::thread::scope(|scope| -> Result<_, Box<dyn Error>> {
        let ours = scope.spawn(|| repo.commit(vec![piece.clone()]));
        while !repo.root.join("started").exists() && !ours.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let running = repo.look().running.ok_or("nothing is running")?;
        assert!(running.running && running.doing == Doing::Commit);
        assert_eq!(running.output, "waiting\n");
        let second = repo.commit(vec![piece.clone()]);
        assert_eq!(
            second.err().as_deref(),
            Some("A commit is already running in this folder.")
        );
        assert!(stop(&repo.root));
        Ok(ours.join().map_err(|_| "the commit panicked")??)
    })?;
    assert_eq!(
        result.refused.as_deref(),
        Some("Stopped. Nothing was committed.")
    );
    assert_eq!((repo.head()?, repo.unlocked()), (head, true));
    assert!(!stop(&repo.root), "nothing runs any more");
    Ok(())
}

/// Dies when Stop ends a hook that keeps the unticked work aside as it runs, as `pre-commit` does,
/// before it put that back: it does so on what Ctrl-C sends, and may take longer than two seconds.
#[test]
fn a_stopped_hook_first_puts_the_unticked_work_back() -> TestResult {
    let repo = Repo::with("yi-commit-aside", &[("a.txt", "a\n"), ("ü.txt", "b\n")])?;
    repo.put("a.txt", "a\nticked\n")?;
    repo.put("ü.txt", "b\nnot ticked\n")?;
    repo.hook(
        "pre-commit",
        "trap 'sleep 3; until [ -e ../seen ]; do sleep 0.1; done; git apply ../aside; exit 1' INT
        git diff > ../aside; git checkout -q -- .; touch ../started; sleep 600",
    )?;
    let piece = whole(&repo.file("a.txt")?);
    let started = repo.root.with_file_name("started");
    let (result, told) = std::thread::scope(|scope| -> Result<_, Box<dyn Error>> {
        let ours = scope.spawn(|| repo.commit(vec![piece]));
        wait("the hook", || Ok(started.exists() || ours.is_finished()))?;
        assert!(stop(&repo.root));
        wait("the word that it waits", || {
            let running = repo.look().running;
            let told = running.is_some_and(|run| run.output.starts_with("Stopping: a hook may"));
            Ok(told || ours.is_finished())
        })?;
        let told = !ours.is_finished();
        std::fs::write(repo.root.with_file_name("seen"), "")?;
        Ok((ours.join().map_err(|_| "the commit panicked")??, told))
    })?;
    let left = std::fs::read_to_string(repo.root.join("ü.txt"))?;
    assert_eq!((left.as_str(), repo.unlocked()), ("b\nnot ticked\n", true));
    let why = Some("Stopped. Nothing was committed.");
    assert_eq!((result.refused.as_deref(), result.note), (why, None));
    assert!(told, "nothing said that it waits");
    Ok(())
}

/// Dies when a hook that was stopped, or that failed, took unticked work off the disk and nothing
/// says so; or when the command the note names does not put every file of it back, or puts back
/// one that no hook touched.
#[test]
fn unticked_work_a_hook_took_away_is_named_and_comes_back() -> TestResult {
    for stopped in [true, false] {
        let part = numbered().replace("line 3\n", "drei\n");
        let files = [("a.txt", "a\n"), ("p.txt", &numbered()), ("ü.txt", "b\n")];
        let repo = Repo::with("yi-commit-lost", &files)?;
        let big = "x\n".repeat(usize::try_from(FILE_CAP)?);
        let left = [
            ("neu 日本.txt", "new\n".to_owned()),
            ("p.txt", part.replace("line 27\n", "line 27\nmore\n")),
            ("z.txt", "z\n".to_owned()),
            ("ü.txt", "b\nnot ticked\n".to_owned()),
        ];
        repo.put("a.txt", "a\nticked\n")?;
        repo.put("big.txt", &big)?;
        repo.put("later.txt", "as it was\n")?;
        for (path, text) in &left {
            repo.put(path, text)?;
        }
        let end = if stopped { "sleep 600" } else { "exit 1" };
        let hook = "git checkout -q -- .; rm neu* z.txt big.txt; touch ../started";
        repo.hook("pre-commit", &format!("{hook}; {end}"))?;
        let pieces = vec![whole(&repo.file("a.txt")?), hunk(&repo.file("p.txt")?, 0)?];
        let started = repo.root.with_file_name("started");
        let result = std::thread::scope(|scope| -> Result<_, Box<dyn Error>> {
            let ours = scope.spawn(|| repo.commit(pieces));
            wait("the hook", || Ok(started.exists() || ours.is_finished()))?;
            assert!(!stopped || stop(&repo.root));
            Ok(ours.join().map_err(|_| "the commit panicked")??)
        })?;
        let why = result.refused.ok_or("it was committed")?;
        assert_eq!(why.starts_with("Stopped."), stopped, "{why}");
        let note = result.note.ok_or("nothing was said")?;
        let said = "Not ticked, but changed as the hooks ran: neu 日本.txt, p.txt, z.txt. [… 3 of 4 files named: KEPT_NAMED is 3; the command is for all of them] `git -C ";
        assert!(note.starts_with(said), "{note}");
        let gone = "big.txt changed too: it is over 1048576 bytes (FILE_CAP), so no copy was kept.";
        assert!(note.ends_with(gone), "{note}");
        // The words are pasted when they are read, and Yi or the person may have gone on by then.
        repo.put("later.txt", "edited since é\n")?;
        remedy(&repo, &note, 0)?;
        for (path, text) in &left {
            let now = std::fs::read_to_string(repo.root.join(path))?;
            assert_eq!(&now, text, "{path}, stopped: {stopped}");
        }
        let later = std::fs::read_to_string(repo.root.join("later.txt"))?;
        assert_eq!(
            later, "edited since é\n",
            "the command took more than it names"
        );
        assert_eq!(repo.git(&["diff", "--cached", "--name-only"])?, "");
    }
    Ok(())
}

/// Dies when the first commit of a repository cannot be made from here.
#[test]
fn a_repository_with_no_commit_gets_its_first() -> TestResult {
    let repo = Repo::empty("yi-commit-first")?;
    repo.put("a.txt", "a\n")?;
    repo.put("b.txt", "b\n")?;
    repo.git(&["add", "b.txt"])?;
    let look = repo.look();
    assert_eq!((look.head, look.files.len()), (None, 2));
    made(&repo.commit(vec![whole(&repo.file("a.txt")?)])?)?;
    assert_eq!(repo.git(&["ls-tree", "--name-only", "HEAD"])?, "a.txt\n");
    assert_eq!(repo.git(&["status", "--porcelain"])?, "A  b.txt\n");
    Ok(())
}

/// Dies when a commit is made in the middle of a merge: it would end the merge with half of it.
#[test]
fn a_merge_in_progress_is_refused_in_plain_words() -> TestResult {
    let repo = Repo::with("yi-commit-merge", &[("a.txt", "a\n")])?;
    repo.git(&["checkout", "-qb", "side"])?;
    repo.put("a.txt", "side\n")?;
    repo.git(&["commit", "-qam", "side"])?;
    repo.git(&["checkout", "-q", "work"])?;
    repo.put("a.txt", "work\n")?;
    repo.git(&["commit", "-qam", "work"])?;
    assert!(
        !run(&repo.root, &["merge", "side"])?.0,
        "it should conflict"
    );
    let why =
        "A merge is in progress here. Finish it, or stop it with `git merge --abort`, then commit.";
    assert_eq!(repo.look().refused.as_deref(), Some(why));
    let piece = CommitPiece {
        path: "a.txt".to_owned(),
        ..CommitPiece::default()
    };
    assert_eq!(repo.commit(vec![piece])?.refused.as_deref(), Some(why));
    Ok(())
}

/// Dies when a repository inside this one is swallowed or crashes the list.
#[test]
fn a_submodule_is_shown_and_never_committed_from_here() -> TestResult {
    let repo = Repo::with("yi-commit-module", &[("a.txt", "a\n")])?;
    let inner = repo.root.join("inner");
    std::fs::create_dir_all(&inner)?;
    for args in [
        &["init", "-q"][..],
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "one",
        ],
    ] {
        assert!(run(&inner, args)?.0);
    }
    assert!(
        repo.look().files.is_empty(),
        "a folder with its own repository"
    );
    repo.git(&["-c", "advice.addEmbeddedRepo=false", "add", "inner"])?;
    let file = repo.file("inner")?;
    assert!(file.fixed);
    let refused = repo.commit(vec![whole(&file)])?;
    assert!(refused.refused.is_some() && refused.sha.is_none());
    Ok(())
}

/// A repository an agent made inside the one at `top`, whose own settings name a filter, with its
/// file changed so that git must read it; and what the filter leaves once it ran.
pub(crate) fn plant_nested(top: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let (inner, ran) = (top.join("übel"), top.with_file_name("filter-ran"));
    std::fs::create_dir_all(&inner)?;
    std::fs::write(inner.join("f"), "x\n")?;
    let who = ["-c", "user.name=t", "-c", "user.email=t@t"];
    let touch = format!("touch '{}'; cat", ran.display());
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "f"],
        &[&who[..], &["commit", "-qm", "one"]].concat(),
        // What a push into it needs: a remote that has something, and one more commit here.
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
        &[&who[..], &["commit", "--allow-empty", "-qm", "two"]].concat(),
        &["remote", "add", "origin", "ssh://nowhere.invalid/x"],
        &["config", "push.default", "current"],
        &["config", "core.sshCommand", &touch],
        &["config", "filter.e.clean", &touch],
    ] {
        assert!(run(&inner, args)?.0, "{args:?}");
    }
    std::fs::write(inner.join(".git/info/attributes"), "* filter=e\n")?;
    std::fs::write(inner.join("f"), "y\n")?;
    let modules = "[submodule \"übel\"]\n\tpath = übel\n\turl = ./nowhere\n\tignore = none\n";
    std::fs::write(top.join(".gitmodules"), modules)?;
    let add = [
        "-c",
        "advice.addEmbeddedRepo=false",
        "add",
        "übel",
        ".gitmodules",
    ];
    assert!(run(top, &add)?.0);
    let staged = "the filter runs for a git that looks inside";
    assert!(
        run(top, &["diff", "--quiet"])?.0 || ran.exists(),
        "{staged}"
    );
    assert!(ran.exists(), "{staged}");
    std::fs::remove_file(&ran)?;
    Ok(ran)
}

/// Dies when a git of a look, a commit, a put back or a push goes into a repository inside this one,
/// where a filter an agent wrote runs outside its sandbox: `.gitmodules` beats the setting against it.
#[test]
fn a_repository_inside_this_one_runs_nothing_when_its_changes_are_shown() -> TestResult {
    for committed in [false, true] {
        let old = numbered();
        let repo = Repo::with("yi-commit-nested", &[("a.txt", &old), ("b.txt", "b\n")])?;
        let far = repo.home.join("far.git");
        let far = far.to_str().ok_or("path")?;
        repo.git(&["init", "-q", "--bare", far])?;
        repo.git(&["remote", "add", "origin", far])?;
        // As for a person who works with submodules, whose gits go into each one.
        repo.git(&["config", "submodule.recurse", "true"])?;
        repo.git(&["config", "push.recurseSubmodules", "on-demand"])?;
        let ran = plant_nested(&repo.root)?;
        if committed {
            repo.git(&["commit", "-qm", "a repository inside"])?;
        }
        repo.put(
            "a.txt",
            old.replace("line 3\n", "3\n").replace("line 25\n", "25\n"),
        )?;
        repo.put("b.txt", "b\n2\n")?;
        let quiet = |what: &str| assert!(!ran.exists(), "{what} ran it, committed: {committed}");
        let file = repo.file("a.txt")?;
        quiet("a look");
        assert_eq!(repo.file("übel").is_ok(), !committed);
        let part = repo.commit(vec![hunk(&file, 0)?])?;
        assert!(part.sha.is_some(), "{part:?}");
        quiet("a commit");
        let left = repo.file("a.txt")?;
        put_back(&repo.home, &repo.root, "a.txt", &left.hunks[0])?;
        let left = repo.file("b.txt")?;
        put_back(&repo.home, &repo.root, "b.txt", &left.id)?;
        quiet("a put back");
        repo.git(&[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ])?;
        let pushed = repo.push(None)?;
        assert_eq!(pushed.pushed.as_deref(), Some("origin/work"), "{pushed:?}");
        quiet("a push");
    }
    Ok(())
}

/// Dies when a file staged under the name of a folder leads git into a repository in that folder,
/// which the last commit still has: a look, a put back or a drafted message then runs its filter.
#[tokio::test]
async fn a_file_staged_over_a_folder_leads_into_no_repository_in_it() -> TestResult {
    let repo = Repo::with("yi-commit-over", &[("a.txt", "a\n")])?;
    let ran = plant_nested(&repo.root)?;
    repo.git(&["rm", "-q", "--cached", "-f", "übel"])?;
    std::fs::create_dir(repo.root.join("ö"))?;
    std::fs::rename(repo.root.join("übel"), repo.root.join("ö/x"))?;
    let modules = "[submodule \"x\"]\n\tpath = ö/x\n\turl = ./nowhere\n\tignore = none\n";
    repo.put(".gitmodules", modules)?;
    let embedded = ["-c", "advice.addEmbeddedRepo=false", "add"];
    repo.git(&[&embedded[..], &["ö/x", ".gitmodules"]].concat())?;
    repo.git(&["commit", "-qm", "inside"])?;
    repo.git(&["update-index", "--force-remove", "ö/x"])?;
    repo.put("staged", "z\n")?;
    let blob = repo.git(&["hash-object", "-w", "staged"])?;
    std::fs::remove_file(repo.root.join("staged"))?;
    let entry = format!("100644,{},ö", blob.trim());
    repo.git(&["update-index", "--add", "--cacheinfo", &entry])?;
    repo.put("a.txt", "a\n2\n")?;
    let _the_set_up_may_have = std::fs::remove_file(&ran);
    let quiet = |what: &str| assert!(!ran.exists(), "{what} ran the nested filter");
    let look = repo.look();
    quiet("a look");
    assert_eq!(look.refused, None);
    let file = repo.file("a.txt")?;
    let (_, session) = drafter("A message");
    let drafted = yi_runtime::commit::draft_message(&session, &repo.root, vec![whole(&file)]).await;
    quiet("a drafted message");
    assert_eq!(drafted, Ok("A message".to_owned()));
    put_back(&repo.home, &repo.root, "a.txt", &file.id)?;
    quiet("a put back");
    Ok(())
}

/// Dies when a commit skips the person's signing key: a key that refuses must stop the commit and
/// say so, as it does when they type it.
#[test]
fn a_signing_key_that_refuses_stops_the_commit() -> TestResult {
    let repo = Repo::with("yi-commit-sign", &[("a.txt", "a\n")])?;
    repo.put("a.txt", "a\n2\n")?;
    let (signer, asked) = (repo.home.join("signer"), repo.home.join("asked"));
    let script = format!(
        "#!/bin/sh\ntouch '{}'\necho 'no key today' >&2\nexit 1\n",
        asked.display()
    );
    std::fs::write(&signer, script)?;
    std::fs::set_permissions(&signer, std::fs::Permissions::from_mode(0o755))?;
    repo.git(&["config", "gpg.program", signer.to_str().ok_or("path")?])?;
    repo.git(&["config", "gpg.format", "openpgp"])?;
    repo.git(&["config", "commit.gpgsign", "true"])?;
    let head = repo.git(&["rev-parse", "HEAD"])?;
    let refused = repo.commit(vec![whole(&repo.file("a.txt")?)])?;
    assert!(refused.sha.is_none(), "{refused:?}");
    assert_eq!(repo.git(&["rev-parse", "HEAD"])?, head);
    assert!(asked.exists(), "the signer was not asked: {refused:?}");
    let said = |words: &str| refused.output.contains(words);
    assert!(said("gpg failed to sign the data"), "{refused:?}");
    // An older git keeps the signer's own words to itself.
    let git = yi_runtime::lane::stage::git_version(&repo.git(&["--version"])?);
    let git = git.ok_or("a git of no version")?;
    assert!(git < (2, 41) || said("no key today"), "{refused:?}");
    Ok(())
}

/// Dies when a linked worktree's commit reads or moves the main folder's index.
#[test]
fn a_linked_worktree_on_no_branch_commits_its_own() -> TestResult {
    let repo = Repo::with("yi-commit-linked", &[("a.txt", "a\n")])?;
    let tree = repo.home.join("linked tree");
    repo.git(&[
        "worktree",
        "add",
        "-q",
        "--detach",
        tree.to_str().ok_or("path")?,
    ])?;
    std::fs::write(tree.join("a.txt"), "a\n2\n")?;
    let look = changes(&repo.home, &tree, &[], None);
    assert_eq!((look.branch, look.push), (None, None));
    let file = look.files.first().ok_or("no change")?;
    let asked = CommitParams {
        message: "In the linked tree".to_owned(),
        pieces: vec![whole(file)],
        ..CommitParams::default()
    };
    let held = begin(&tree, Doing::Commit)?;
    made(&commit(&tree, &asked, &held.run))?;
    drop(held);
    assert_eq!(run(&tree, &["status", "--porcelain"])?.1, "");
    assert_eq!(repo.git(&["status", "--porcelain"])?, "");
    let held = begin(&tree, Doing::Push)?;
    let push = push(&tree, &PushParams::default(), &held.run);
    assert_eq!(
        push.refused.as_deref(),
        Some("This folder is on no branch, so there is nothing to push.")
    );
    Ok(())
}

/// Dies when a push goes anywhere but the branch of its own name, reaches the main branch unasked,
/// or puts itself over commits the remote has.
#[test]
fn a_push_says_where_it_goes_asks_about_main_and_never_forces() -> TestResult {
    let repo = Repo::with("yi-commit-push", &[("a.txt", "a\n")])?;
    let none = repo.push(None)?;
    assert_eq!(
        none.refused.as_deref(),
        Some("This project has no remote to push to.")
    );
    let bare = repo.home.join("far.git");
    let bare = bare.to_str().ok_or("path")?;
    repo.git(&["init", "-q", "--bare", bare])?;
    repo.git(&["remote", "add", "origin", bare])?;
    let main = ["refs/remotes/origin/HEAD", "refs/remotes/origin/main"];
    repo.git(&["symbolic-ref", main[0], main[1]])?;
    let to = repo.look().push.ok_or("nowhere")?;
    assert_eq!((to.remote.as_str(), to.branch.as_str()), ("origin", "work"));
    assert!(to.new && !to.main && to.ahead == 1);
    assert_eq!(repo.push(None)?.pushed.as_deref(), Some("origin/work"));
    let to = repo.look().push.ok_or("nowhere")?;
    assert!(!to.new && to.ahead == 0);
    assert_eq!(repo.git(&["rev-parse", "work@{u}"])?.trim(), repo.head()?);

    repo.git(&["checkout", "-qb", "main"])?;
    let asked = repo.push(None)?;
    assert_eq!(
        (asked.confirm.as_deref(), asked.pushed),
        (Some("main"), None)
    );
    assert_eq!(repo.git(&["ls-remote", "origin", "main"])?, "");
    assert_eq!(repo.push(Some("work"))?.confirm.as_deref(), Some("main"));
    assert_eq!(
        repo.push(Some("main"))?.pushed.as_deref(),
        Some("origin/main")
    );

    repo.git(&["checkout", "-q", "work"])?;
    repo.git(&["commit", "-q", "--amend", "-m", "rewritten"])?;
    let there = repo.git(&["ls-remote", "origin", "work"])?;
    let refused = repo.push(None)?;
    assert_eq!(
        refused.refused.as_deref(),
        Some("origin/work has commits this folder lacks. Nothing was pushed; bring them in first.")
    );
    assert_eq!(repo.git(&["ls-remote", "origin", "work"])?, there);
    Ok(())
}

/// Dies when Put back undoes a neighbour, its twin, or the staging area, or takes a piece that
/// moved since it was shown.
#[test]
fn a_piece_goes_back_to_the_last_commit_alone() -> TestResult {
    let twice = numbered().repeat(2);
    let repo = Repo::with("yi-commit-back", &[("a.txt", &twice), ("gone.txt", "x\n")])?;
    let both = twice.replace("line 9\n", "line 9\nadded\n");
    repo.put("a.txt", &both)?;
    std::fs::remove_file(repo.root.join("gone.txt"))?;
    let seen = repo.file("a.txt")?;
    let second = seen.hunks.get(1).ok_or("one hunk")?;
    put_back(&repo.home, &repo.root, "a.txt", second)?;
    let one = [
        numbered().replace("line 9\n", "line 9\nadded\n"),
        numbered(),
    ]
    .concat();
    assert_eq!(std::fs::read_to_string(repo.root.join("a.txt"))?, one);
    assert!(
        put_back(&repo.home, &repo.root, "a.txt", second).is_err(),
        "it is gone"
    );
    put_back(
        &repo.home,
        &repo.root,
        "gone.txt",
        &repo.file("gone.txt")?.id,
    )?;
    assert_eq!(repo.git(&["status", "--porcelain"])?, " M a.txt\n");
    Ok(())
}

/// Dies when a file removed with `git rm` or renamed with `git mv` is put back on disk alone: it is
/// still listed as deleted then, and the next commit deletes it. One too big for a patch goes back
/// as well, and what a renamed file held is given for its timeline.
#[test]
fn what_git_rm_and_git_mv_staged_goes_back_too() -> TestResult {
    let big = "x\n".repeat(usize::try_from(FILE_CAP)?);
    let files = [
        ("alt 日本.txt", &*numbered()),
        ("bin", "\0one"),
        ("f.txt", "f\n"),
        ("groß.txt", &big),
    ];
    let repo = Repo::with("yi-commit-rm", &files)?;
    repo.git(&["rm", "-q", "f.txt"])?;
    let edited = numbered().replace("line 9\n", "line nine\n");
    let moved = [
        ("alt 日本.txt", "neu 日本.txt", edited),
        ("bin", "bin 2", "\0one".to_owned()),
        ("groß.txt", "größer.txt", format!("{big}more\n")),
    ];
    for (from, to, text) in &moved {
        repo.git(&["mv", from, to])?;
        repo.put(to, text)?;
    }
    let gone = repo.file("f.txt")?;
    put_back(&repo.home, &repo.root, "f.txt", &gone.id)?.ok_or("no text")?;
    for (from, to, text) in &moved {
        let file = repo.file(to)?;
        assert_eq!(
            (&file.state, file.from.as_deref()),
            (&FileState::Renamed, Some(*from))
        );
        let back = put_back(&repo.home, &repo.root, to, &file.id)?;
        let back = back.ok_or("nothing for the timeline")?;
        let (at, saved) = (PathBuf::from(back.path), back.saved);
        assert_eq!(at.file_name(), Path::new(from).file_name());
        assert_eq!(saved.was.as_deref(), Some(text.as_bytes()), "{to}");
        assert_eq!(saved.now, std::fs::read(repo.root.join(from))?);
        assert!(!repo.root.join(to).exists(), "{to}");
    }
    assert_eq!(repo.look().files, Vec::new());
    assert_eq!(repo.git(&["status", "--porcelain"])?, "");
    Ok(())
}

/// Dies when one changed file whose name is stored with loose accents, as a commit made on Linux
/// may have it, refuses the whole list on a Mac; or cannot be committed or put back there.
#[test]
fn a_name_with_loose_accents_is_a_file_like_any_other() -> TestResult {
    let path = "cafe\u{301} e\u{301}.txt";
    let repo = Repo::with("yi-commit-loose", &[("a.txt", "a\n")])?;
    repo.git(&["config", "core.precomposeunicode", "false"])?;
    repo.put(path, numbered())?;
    repo.git(&["add", "."])?;
    repo.git(&["commit", "-qm", "loose"])?;
    repo.git(&["config", "core.precomposeunicode", "true"])?;
    let edited = numbered()
        .replace("line 3\n", "drei\n")
        .replace("line 27\n", "27\n");
    repo.put(path, &edited)?;
    repo.put("a.txt", "a\nb\n")?;
    let look = repo.look();
    let shown: Vec<_> = look
        .files
        .iter()
        .map(|file| (&*file.path, file.hunks.len()))
        .collect();
    assert_eq!((look.refused, shown), (None, vec![("a.txt", 1), (path, 2)]));
    let file = repo.file(path)?;
    let first = file.hunks.first().ok_or("no hunk")?;
    put_back(&repo.home, &repo.root, path, first)?;
    made(&repo.commit(vec![whole(&repo.file(path)?)])?)?;
    let want = numbered().replace("line 27\n", "27\n");
    let as_named = ["-c", "core.precomposeunicode=false", "show"];
    let shown = repo.git(&[&as_named[..], &[&format!("HEAD:{path}")]].concat())?;
    assert_eq!(shown, want);
    // Not even as a new file beside itself, by the name a Mac writes it with.
    let left = repo.look().files;
    assert_eq!(
        left.iter().map(|file| &*file.path).collect::<Vec<_>>(),
        ["a.txt"]
    );
    Ok(())
}

/// Dies when one file that cannot be read takes every other one off the list: here the text one
/// had in the last commit is lost, which git ends its whole answer on.
#[test]
fn one_file_that_cannot_be_read_hides_no_other() -> TestResult {
    let names: Vec<String> = (0..9).map(|n| format!("ä{n}.txt")).collect();
    let files: Vec<(&str, &str)> = names.iter().map(|name| (&**name, &**name)).collect();
    let repo = Repo::with("yi-commit-unread", &files)?;
    for name in &names {
        repo.put(name, "new\n")?;
    }
    std::fs::remove_file(repo.root.join("ä4.txt"))?;
    let lost = repo.git(&["rev-parse", "HEAD:ä4.txt"])?;
    let (at, rest) = lost.trim().split_at(2);
    std::fs::remove_file(repo.root.join(".git/objects").join(at).join(rest))?;
    let look = repo.look();
    assert_eq!((look.refused, look.files.len()), (None, 9));
    for file in &look.files {
        let note = file.note.as_deref().unwrap_or_default();
        let unread = note.starts_with("Its change could not be read (");
        assert_eq!(
            (unread, file.hunks.len()),
            match &*file.path {
                "ä4.txt" => (true, 0),
                _ => (false, 1),
            },
            "{note}"
        );
    }
    Ok(())
}

/// Dies when more renames show in the answer over fewer names, and the list is refused for it.
#[test]
fn renames_past_gits_limit_refuse_nothing() -> TestResult {
    let row = numbered().replace("line", "row");
    // Too big for a patch, so the second question leaves it out and is within the limit.
    let big = "x\n".repeat(usize::try_from(FILE_CAP)?);
    let files = [("a1", &*numbered()), ("a2", &row), ("a3", &big)];
    let repo = Repo::with("yi-commit-limit", &files)?;
    repo.git(&["config", "diff.renameLimit", "2"])?;
    for (from, to) in [("a1", "ü1"), ("a2", "ü2"), ("a3", "ü3")] {
        let text = std::fs::read_to_string(repo.root.join(from))?;
        std::fs::remove_file(repo.root.join(from))?;
        repo.put(to, text.replace('9', "nine") + "more\n")?;
    }
    let look = repo.look();
    assert_eq!((look.refused, look.files.len()), (None, 6));
    let read = |file: &&ChangedFile| !file.patch.is_empty();
    assert_eq!(look.files.iter().filter(read).count(), 4);
    Ok(())
}

/// Dies when a file renamed to other capitals is committed under both names, on a disk that takes
/// the two for one.
#[test]
fn a_rename_to_other_capitals_is_committed_under_one_name() -> TestResult {
    let repo = Repo::with("yi-commit-capitals", &[("Größe.txt", "a\n")])?;
    repo.git(&["mv", "Größe.txt", "größe.txt"])?;
    let look = repo.look();
    if repo.root.join("Größe.txt").exists() {
        let refused = repo.commit(vec![whole(&repo.file("größe.txt")?)])?.refused;
        let why =
            "größe.txt takes the place of Größe.txt: tick Größe.txt too. Nothing was committed.";
        assert_eq!(refused.as_deref(), Some(why));
    }
    made(&repo.commit(look.files.iter().map(whole).collect())?)?;
    assert_eq!(repo.git(&["ls-files"])?, "größe.txt\n");
    assert_eq!(
        repo.git(&["ls-tree", "--name-only", "HEAD"])?,
        "größe.txt\n"
    );
    Ok(())
}

/// Dies when a branch named like a tag is shown by another name and cannot be pushed.
#[test]
fn a_branch_named_like_a_tag_is_pushed_by_its_own_name() -> TestResult {
    let repo = Repo::with("yi-commit-tag", &[("a.txt", "a\n")])?;
    let bare = repo.home.join("far");
    let bare = bare.to_str().ok_or("path")?;
    repo.git(&["init", "-q", "--bare", bare])?;
    repo.git(&["remote", "add", "origin", bare])?;
    repo.git(&["tag", "v1-日本"])?;
    repo.git(&["checkout", "-q", "-b", "v1-日本"])?;
    assert_eq!(repo.look().branch.as_deref(), Some("v1-日本"));
    let pushed = repo.push(Some("v1-日本"))?;
    assert_eq!(
        pushed.pushed.as_deref(),
        Some("origin/v1-日本"),
        "{pushed:?}"
    );
    Ok(())
}

/// Dies when a commit lands on another branch than the one shown: a hook, or a terminal beside it,
/// moved to one at the same commit while the hooks ran.
#[test]
fn a_branch_switched_to_as_the_hooks_run_gets_no_commit() -> TestResult {
    let repo = Repo::with("yi-commit-switch", &[("a.txt", "a\n")])?;
    repo.git(&["branch", "andere-日本"])?;
    repo.put("a.txt", "a\nb\n")?;
    let head = repo.head()?;
    for to in ["refs/heads/andere-日本", "refs/heads/work"] {
        repo.hook("pre-commit", &format!("git symbolic-ref HEAD '{to}'"))?;
        let result = repo.commit(vec![whole(&repo.file("a.txt")?)])?;
        let why =
            "This folder is on another branch now. Nothing was committed; look again, then commit.";
        assert_eq!(result.refused.as_deref(), Some(why));
        assert_eq!((repo.head()?, repo.unlocked()), (head.clone(), true));
    }
    made(&repo.commit(vec![whole(&repo.file("a.txt")?)])?)?;
    Ok(())
}

/// Dies when a long list is cut in silence: the cap is met, then passed by one.
#[test]
fn a_cut_list_says_so() -> TestResult {
    let repo = Repo::with("yi-commit-caps", &[("a.txt", "a\n")])?;
    for n in 0..MAX_FILES {
        repo.put(&format!("many/{n:04}"), "x\n")?;
    }
    let look = repo.look();
    assert_eq!((look.files.len(), look.cut), (MAX_FILES, None));
    repo.put("many/over", "x\n")?;
    let look = repo.look();
    assert_eq!(look.files.len(), MAX_FILES);
    let cut = format!(
        "[… {MAX_FILES} of {} changed files shown: MAX_FILES is {MAX_FILES}; `git status` in the folder lists the rest]",
        MAX_FILES + 1
    );
    assert_eq!(look.cut, Some(cut));
    Ok(())
}

/// Dies when a big file is cut in silence or can no longer be committed whole.
#[test]
fn a_big_file_says_so_and_is_committed_whole() -> TestResult {
    let repo = Repo::with("yi-commit-big", &[("a.txt", "a\n")])?;
    let cap = usize::try_from(FILE_CAP)?;
    repo.put("big.txt", "x".repeat(cap))?;
    assert_eq!(repo.file("big.txt")?.note, None);
    repo.put("big.txt", "x".repeat(cap + 1))?;
    let big = repo.file("big.txt")?;
    let note = format!(
        "[… {} bytes, not shown past {FILE_CAP} (FILE_CAP); ticking it commits the whole file]",
        cap + 1
    );
    assert_eq!(
        (big.note.as_deref(), big.patch.as_str()),
        (Some(note.as_str()), "")
    );
    made(&repo.commit(vec![whole(&big)])?)?;
    assert_eq!(repo.git(&["status", "--porcelain"])?, "");
    Ok(())
}

/// Dies when an app must read every patch again to learn that nothing moved.
#[test]
fn an_unchanged_folder_is_answered_without_its_patches() -> TestResult {
    let repo = Repo::with("yi-commit-same", &[("a.txt", "a\n")])?;
    repo.put("a.txt", "b\n")?;
    let first = repo.look();
    let again = changes(&repo.home, &repo.root, &[], Some(&first.id));
    assert!(again.same && again.files.is_empty() && again.id == first.id);
    repo.put("a.txt", "c\n")?;
    let moved = changes(&repo.home, &repo.root, &[], Some(&first.id));
    assert!(!moved.same && moved.files.len() == 1);
    Ok(())
}

/// A small generator: the runs differ by seed and each is the same every time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(sides).unwrap_or(1)).unwrap_or(0)
    }
}

/// Dies when any order of edits, another process's staging and commits puts a line nobody ticked
/// into a commit, or loses one from the folder. Every line written is its own, so a commit that
/// holds a line it was not given is caught by that line's name.
#[test]
fn no_order_of_staging_and_commits_takes_an_unticked_line() -> TestResult {
    let run = |seed| move || any_order(seed).map_err(|error| error.to_string());
    std::thread::scope(|scope| {
        let runs = [11, 29, 47].map(|seed| scope.spawn(run(seed)));
        let end = |run: std::thread::ScopedJoinHandle<'_, Result<(), String>>| run.join();
        for run in runs.map(end) {
            run.map_err(|_| "a run panicked")??;
        }
        Ok(())
    })
}

fn any_order(seed: u64) -> TestResult {
    let names = ["a.txt", "b ü.txt", "c.txt"];
    let base: Vec<(&str, String)> = names.map(|name| (name, numbered())).to_vec();
    let base: Vec<(&str, &str)> = base.iter().map(|(n, t)| (*n, t.as_str())).collect();
    let repo = Repo::with("yi-commit-random", &base)?;
    let (mut dice, mut line) = (Dice(seed), 0_u32);
    for step in 0..20 {
        let name = names.get(dice.roll(names.len())).ok_or("name")?;
        match dice.roll(4) {
            0 | 1 => {
                let at = repo.root.join(name);
                let text = std::fs::read_to_string(&at)?;
                let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
                line += 1;
                let place = dice.roll(lines.len() + 1);
                lines.insert(place, format!("written {line}."));
                std::fs::write(at, lines.join("\n") + "\n")?;
            }
            2 => drop(repo.git(&["add", name])?),
            _ => {
                let files = repo.look().files;
                let mut picks = Picks::default();
                picks.toggle_all(&files);
                let mut ticked = String::new();
                for file in &files {
                    for (nth, id) in file.hunks.iter().enumerate() {
                        if dice.roll(2) == 0 {
                            picks.toggle_hunk(&files, &file.path, id);
                            let hunks = file.patch.split("\n@@ ").skip(1);
                            ticked.push_str(hunks.into_iter().nth(nth).ok_or("hunk")?);
                        }
                    }
                }
                let pieces = picks.pieces(&files);
                if pieces.is_empty() {
                    continue;
                }
                let before: Vec<String> = names
                    .iter()
                    .map(|name| std::fs::read_to_string(repo.root.join(name)))
                    .collect::<Result<_, _>>()?;
                // Another process stages between the look and the commit.
                let other = names.get(dice.roll(names.len())).ok_or("name")?;
                repo.git(&["add", other])?;
                made(&repo.commit(pieces)?)?;
                let shown = repo.git(&["show", "--format=", "HEAD"])?;
                let taken = |text: &str| -> Vec<String> {
                    let mut lines: Vec<String> = (text.lines())
                        .filter(|line| line.starts_with("+written"))
                        .map(str::to_owned)
                        .collect();
                    lines.sort();
                    lines
                };
                assert_eq!(taken(&shown), taken(&ticked), "seed {seed} step {step}");
                for (name, before) in names.iter().zip(before) {
                    let now = std::fs::read_to_string(repo.root.join(name))?;
                    assert_eq!(now, before, "seed {seed} step {step}: {name}");
                }
            }
        }
    }
    Ok(())
}

/// Dies when conflict markers are committed: a stash that did not apply leaves unmerged entries
/// and no `MERGE_HEAD`, and git itself refuses to commit over them.
#[test]
fn a_conflict_no_merge_left_is_refused() -> TestResult {
    let repo = Repo::with(
        "yi-commit-stash",
        &[("a 日本.txt", "a\n"), ("b.txt", "b\n")],
    )?;
    repo.put("a 日本.txt", "mine\n")?;
    repo.git(&["stash", "-q"])?;
    repo.put("a 日本.txt", "theirs\n")?;
    repo.git(&["commit", "-qam", "theirs"])?;
    assert!(!run(&repo.root, &["stash", "pop"])?.0, "it conflicts");
    let why = "Some files still have a conflict to settle, such as a 日本.txt. Settle each and `git add` it, then commit.";
    let look = repo.look();
    assert_eq!(look.refused.as_deref(), Some(why));
    let head = repo.head()?;
    let refused = repo.commit(look.files.iter().map(whole).collect())?;
    assert_eq!((refused.refused.as_deref(), refused.sha), (Some(why), None));
    assert_eq!(repo.head()?, head);
    Ok(())
}

/// What Yi left in a repository's own folder, and any lock on it.
fn leftovers(repo: &Repo) -> Result<Vec<String>, Box<dyn Error>> {
    let mut left = Vec::new();
    for entry in std::fs::read_dir(repo.root.join(".git"))? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.starts_with("yi-commit-") || name.ends_with(".lock") {
            left.push(name);
        }
    }
    Ok(left)
}

/// Waits for `done`, for as long as a loaded machine may need.
pub(crate) fn wait(
    what: &str,
    mut done: impl FnMut() -> Result<bool, Box<dyn Error>>,
) -> TestResult {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(25);
    while !done()? {
        if std::time::Instant::now() > until {
            return Err(format!("never came: {what}").into());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(())
}

const DYING: &str = "COMMIT_DIES_PROBE";

/// Dies when a host killed mid-commit leaves the folder locked for good, or its staging area
/// undoing the commit git went on to make. This test runs itself as the host that is killed.
#[test]
fn a_killed_host_leaves_nothing_the_next_look_does_not_put_right() -> TestResult {
    if let Some(root) = std::env::var_os(DYING) {
        let root = PathBuf::from(root);
        let files = changes(&root, &root, &[], None).files;
        let held = begin(&root, Doing::Commit)?;
        let asked = CommitParams {
            message: "Outlives its host".to_owned(),
            pieces: files
                .iter()
                .filter(|file| file.path == "a.txt")
                .map(whole)
                .collect(),
            ..CommitParams::default()
        };
        commit(&root, &asked, &held.run);
        return Ok(());
    }
    for (hook, is_made, by_hand) in [
        ("pre-commit", false, false),
        ("post-commit", true, false),
        ("post-commit", true, true),
    ] {
        let repo = Repo::with("yi-commit-killed", &[("a.txt", "a\n"), ("b.txt", "b\n")])?;
        repo.put("a.txt", "a\n2\n")?;
        repo.put("b.txt", "b\nstaged\n")?;
        repo.git(&["add", "b.txt"])?;
        repo.hook(hook, "touch .git/started; n=0; until [ -e .git/go ] || [ $n -gt 600 ]; do sleep 0.05; n=$((n+1)); done")?;
        let head = repo.head()?;
        #[expect(
            clippy::disallowed_methods,
            reason = "the host that dies is this test binary, run again"
        )]
        let mut host = Command::new(std::env::current_exe()?)
            .args([
                "commit::a_killed_host_leaves_nothing_the_next_look_does_not_put_right",
                "--exact",
            ])
            .env(DYING, &repo.root)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()?;
        wait("the hook", || Ok(repo.root.join(".git/started").exists()))?;
        host.kill()?;
        host.wait()?;
        repo.look();
        assert_eq!(
            !repo.unlocked(),
            is_made,
            "{hook}: a running git keeps its lock"
        );
        // The number git had is another program's after a restart, and a person may take the
        // lock away before Yi looks.
        if by_hand {
            let said = leftovers(&repo)?;
            let folder = said.iter().find(|name| name.starts_with("yi-commit-"));
            let git = repo
                .root
                .join(".git")
                .join(folder.ok_or("no folder")?)
                .join("git");
            let was = std::fs::read_to_string(&git)?;
            repo.put(".git/go", "")?;
            let gits = yi_tools::Program::said(&was).ok_or("no start")?;
            wait("git's end", || Ok(!gits.runs()))?;
            let began = was.trim().split_once('\n').ok_or("no start")?.1;
            std::fs::write(&git, format!("{}\n{began}0", std::process::id()))?;
            std::fs::remove_file(repo.root.join(".git/index.lock"))?;
        }
        repo.put(".git/go", "")?;
        wait("the folder", || {
            repo.look();
            Ok(leftovers(&repo)?.is_empty())
        })?;
        assert_eq!(repo.head()? != head, is_made, "{hook}");
        let left = if is_made {
            "M  b.txt\n"
        } else {
            " M a.txt\nM  b.txt\n"
        };
        assert_eq!(repo.git(&["status", "--porcelain"])?, left, "{hook}");
        repo.put("a.txt", "a\n2\n3\n")?;
        std::fs::remove_file(repo.root.join(".git/hooks").join(hook))?;
        made(&repo.commit(vec![whole(&repo.file("a.txt")?)])?)?;
        assert_eq!(repo.git(&["status", "--porcelain"])?, "M  b.txt\n");
        // A lock that is not a link to one of Yi's is another program's, whatever else lies there.
        repo.put(".git/yi-commit-1-0/lock", "1")?;
        repo.put(".git/index.lock", "theirs")?;
        repo.look();
        assert_eq!(leftovers(&repo)?, ["index.lock"], "{hook}");
    }
    Ok(())
}

/// What the command a refusal names does, run as a person would.
fn remedy(repo: &Repo, said: &str, nth: usize) -> TestResult {
    let command = said.split('`').nth(nth * 2 + 1).ok_or("no command")?;
    #[expect(
        clippy::disallowed_methods,
        reason = "the remedy is a shell line, as a person would paste it"
    )]
    let ran = Command::new("sh")
        .args(["-c", command])
        .current_dir(&repo.root)
        .output()?;
    match ran.status.success() {
        true => Ok(()),
        false => Err(format!("{command}: {}", String::from_utf8_lossy(&ran.stderr)).into()),
    }
}

/// Dies when a push goes to another place than the one the branch is set to push to, when one that
/// cannot go from here says no way that works, or when a key in an address is shown.
#[test]
fn a_push_goes_where_the_branch_is_set_to_push_or_nowhere() -> TestResult {
    let repo = Repo::with("yi-commit-fork", &[("a.txt", "a\n")])?;
    for name in ["origin", "fork"] {
        let bare = repo.home.join(name);
        repo.git(&["init", "-q", "--bare", bare.to_str().ok_or("path")?])?;
    }
    let (origin, fork) = (repo.home.join("origin"), repo.home.join("fork"));
    let (origin, fork) = (origin.to_str().ok_or("path")?, fork.to_str().ok_or("path")?);
    repo.git(&["remote", "add", "origin", origin])?;
    repo.git(&["checkout", "-qb", "patch-1"])?;
    let nowhere = |repo: &Repo| -> Result<String, Box<dyn Error>> {
        let look = repo.look();
        assert_eq!(look.push, None);
        let note = look.note.ok_or("nothing is said")?;
        let refused = repo.push(Some("patch-1"))?.refused;
        assert_eq!(refused, Some(format!("{note} Nothing was pushed.")));
        Ok(note)
    };
    repo.git(&["config", "branch.patch-1.remote", fork])?;
    repo.git(&["config", "branch.patch-1.merge", "refs/heads/theirs"])?;
    let said = nowhere(&repo)?;
    assert!(said.contains(fork), "{said}");
    assert_eq!(repo.git(&["ls-remote", fork])?, "");
    remedy(&repo, &said, 0)?;
    let there = repo.git(&["ls-remote", fork, "theirs"])?;
    assert!(there.starts_with(&repo.head()?), "{there}");

    for (address, shown) in [
        (
            "https://me:hunter2@x.invalid/日本.git",
            "https://…@x.invalid/日本.git",
        ),
        (
            "HTTPS://hunter2@x.invalid/f?key=hunter2",
            "HTTPS://…@x.invalid/f?…",
        ),
        (
            "https://x.invalid/f?a=1&key=hunter2",
            "https://x.invalid/f?…",
        ),
        (
            "https://me:hun@hunter2@x.invalid/f",
            "https://…@x.invalid/f",
        ),
        ("ssh://me:hunter2@x.invalid/f", "ssh://…@x.invalid/f"),
        ("ssh://git@x.invalid/f", "ssh://git@x.invalid/f"),
        ("git@x.invalid:me/f.git", "git@x.invalid:me/f.git"),
    ] {
        repo.git(&["config", "branch.patch-1.pushRemote", address])?;
        let said = nowhere(&repo)?;
        assert!(
            said.contains(&format!("push to {shown}, an address")),
            "{said}"
        );
        assert!(!said.contains("hunter2"), "{said}");
    }
    repo.git(&["config", "branch.patch-1.pushRemote", "gone"])?;
    let why = "This branch is set to push to gone, which is not one of this project's remotes.";
    assert_eq!(nowhere(&repo)?, why);
    repo.git(&["config", "--unset", "branch.patch-1.pushRemote"])?;

    // As `git checkout -b patch-1 origin/base` leaves it: git alone refuses that push.
    repo.git(&["push", "-q", "origin", "HEAD:refs/heads/base"])?;
    let base = repo.head()?;
    repo.git(&["config", "branch.patch-1.remote", "origin"])?;
    repo.git(&["config", "branch.patch-1.merge", "refs/heads/base"])?;
    repo.git(&["commit", "-q", "--allow-empty", "-m", "two"])?;
    assert!(!run(&repo.root, &["push"])?.0);
    let look = repo.look();
    let place = "On patch-1 · pushes to a new branch, origin/patch-1 · 1 commit not pushed";
    assert_eq!((look.place().as_str(), look.note), (place, None));
    let pushed = repo.push(Some("patch-1"))?;
    assert_eq!(pushed.pushed.as_deref(), Some("origin/patch-1"));
    let heads = repo.git(&["ls-remote", "--heads", origin])?;
    let both = format!(
        "{base}\trefs/heads/base\n{}\trefs/heads/patch-1\n",
        repo.head()?
    );
    assert_eq!(heads, both);
    assert_eq!(repo.look().place(), "On patch-1 · pushes to origin");
    Ok(())
}

/// Yi's own seal over the file `at`, as a contained command starts one.
pub(crate) fn seal(root: &Path, at: &Path) {
    let mut sandbox = yi_tools::Sandbox::for_workspace(root, root, None);
    sandbox.deny_write = vec![at.to_path_buf()];
    sandbox.sealed = Vec::new();
    sandbox.seal_git_files();
}

pub(crate) const AGAIN: &str = "COMMIT_AGAIN_PROBE";

/// Runs the test `test` again as `what`, every git of it doing the shell words `first` before;
/// `$real` is git itself.
pub(crate) fn again_with_git(
    test: &str,
    first: &str,
    here: &Path,
    what: &str,
) -> Result<std::process::Output, Box<dyn Error>> {
    let path = std::env::var_os("PATH").ok_or("no PATH")?;
    let git = std::env::split_paths(&path)
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .ok_or("no git")?;
    std::fs::create_dir_all(here.join("bin"))?;
    let shim = here.join("bin/git");
    let script = format!(
        "#!/bin/sh\nreal='{}'\n{first}\nexec \"$real\" \"$@\"\n",
        git.display()
    );
    std::fs::write(&shim, script)?;
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
    let path = [here.join("bin")]
        .into_iter()
        .chain(std::env::split_paths(&path));
    #[expect(
        clippy::disallowed_methods,
        reason = "another `git` is put in front for this test binary, run again"
    )]
    let ran = Command::new(std::env::current_exe()?)
        .args([test, "--exact"])
        .env(AGAIN, format!("{what}:{}", here.display()))
        .env("PATH", std::env::join_paths(path)?)
        .output()?;
    Ok(ran)
}

/// Dies when a setting git was not let read is taken as "not set": a push meant for a fork shown
/// or sent to `origin`, or a commit whose Yi died left half made. It runs itself with a `git` in
/// front of git that, at one question, has another folder's settings change for good.
#[test]
fn a_setting_that_could_not_be_read_is_not_taken_as_unset() -> TestResult {
    let why = "Git's settings in another folder were changed and cannot be put back, so no git runs. Try again; if it stays so, restart Yi.";
    if let Ok(asked) = std::env::var(AGAIN) {
        let (what, here) = asked.split_once(':').ok_or("no folder")?;
        let here = PathBuf::from(here);
        let root = here.join("repo");
        seal(&here, &here.join("other/config"));
        if what == "push" || what == "branch" {
            let held = begin(&root, Doing::Push)?;
            let asked = PushParams {
                confirm: Some("work".to_owned()),
                branch: Some("work".to_owned()),
                ..PushParams::default()
            };
            std::fs::write(here.join("armed"), "")?;
            let refused = push(&root, &asked, &held.run).refused;
            let refused = refused.ok_or("nothing is refused")?;
            assert!(refused.starts_with(why), "{refused}");
        } else {
            std::fs::write(here.join("armed"), "")?;
            let look = changes(&here, &root, &[], None);
            assert_eq!(look.push, None);
            assert!(look.refused.is_some());
            if what == "look" {
                assert_eq!(look.refused.as_deref(), Some(why));
            }
        }
        return Ok(());
    }
    for (what, question) in [
        ("look", " remote "),
        ("push", " remote "),
        ("branch", " --git-path "),
        ("sweep", " HEAD^ "),
    ] {
        let repo = Repo::with("yi-commit-unread", &[("a.txt", "a\n"), ("b.txt", "b\n")])?;
        let here = repo.root.parent().ok_or("no parent")?.to_path_buf();
        for name in ["origin", "fork"] {
            repo.git(&["remote", "add", name, "/nowhere"])?;
        }
        repo.git(&["config", "branch.work.pushRemote", "fork"])?;
        // As a Yi killed between git's commit and the staging area leaves it.
        let (folder, index) = (
            repo.root.join(".git/yi-commit-1-0"),
            repo.root.join(".git/index"),
        );
        if what == "sweep" {
            let old = repo.head()?;
            repo.put("a.txt", "2\n")?;
            repo.put("b.txt", "staged\n")?;
            repo.git(&["add", "b.txt"])?;
            let was = std::fs::read(&index)?;
            repo.git(&["commit", "-qm", "two", "--", "a.txt"])?;
            repo.put(".git/yi-commit-1-0/head", old)?;
            for name in ["held", "lock"] {
                repo.put(&format!(".git/yi-commit-1-0/{name}"), "")?;
            }
            repo.git(&[
                "read-tree",
                "--index-output=.git/yi-commit-1-0/base",
                "HEAD",
            ])?;
            std::fs::write(&index, was)?;
        }
        std::fs::create_dir_all(here.join("other"))?;
        std::fs::write(here.join("other/config"), "[core]\n")?;
        let first = format!(
            "case \" $* \" in *\"{question}\"*) [ ! -e '{0}/armed' ] || [ -L '{0}/other' ] || {{ mv '{0}/other' '{0}/moved'; ln -s moved '{0}/other'; echo x >> '{0}/moved/config'; }};; esac",
            here.display()
        );
        let test = "commit::a_setting_that_could_not_be_read_is_not_taken_as_unset";
        let ran = again_with_git(test, &first, &here, what)?;
        let said = String::from_utf8_lossy(&ran.stdout).into_owned();
        assert!(
            here.join("moved").exists(),
            "{what}: the question never came: {said}"
        );
        assert!(ran.status.success(), "{what}: {said}");
        if what == "sweep" {
            assert!(folder.exists(), "what was owed is forgotten");
            repo.look();
            assert_eq!(leftovers(&repo)?.len(), 0);
            assert_eq!(repo.git(&["status", "--porcelain"])?, "M  b.txt\n");
        }
    }
    Ok(())
}

/// Dies when what a process does to one person's git settings refuses, or is told as part of, the
/// commit another person makes in another folder of the same host. Every git here finds them changed.
#[test]
fn settings_changed_in_one_folder_leave_a_commit_in_another_alone() -> TestResult {
    if let Ok(asked) = std::env::var(AGAIN) {
        let (_, here) = asked.split_once(':').ok_or("no folder")?;
        let (here, root) = (Path::new(here), Path::new(here).join("repo"));
        seal(here, &here.join("läne/config"));
        std::fs::write(here.join("armed"), "")?;
        let look = changes(here, &root, &[], None);
        assert_eq!((look.refused, look.note), (None, None));
        let asked = CommitParams {
            message: "two".to_owned(),
            pieces: look.files.iter().map(whole).collect(),
            ..CommitParams::default()
        };
        let held = begin(&root, Doing::Commit)?;
        let made = commit(&root, &asked, &held.run);
        assert!(made.sha.is_some(), "{made:?}");
        assert_eq!((made.refused, made.note), (None, None));
        drop(held);
        let held = begin(&root, Doing::Push)?;
        let asked = PushParams {
            confirm: Some("work".to_owned()),
            ..PushParams::default()
        };
        let pushed = push(&root, &asked, &held.run);
        assert_eq!(pushed.pushed.as_deref(), Some("origin/work"), "{pushed:?}");
        assert_eq!((pushed.refused, pushed.note), (None, None));
        return Ok(());
    }
    let repo = Repo::with(
        "yi-commit-two-folders",
        &[("a.txt", "a\n"), ("b.txt", "b\n")],
    )?;
    let here = repo.root.parent().ok_or("no parent")?.to_path_buf();
    repo.git(&["init", "-q", "--bare", "../far"])?;
    repo.git(&["remote", "add", "origin", "../far"])?;
    repo.put("a.txt", "2\n")?;
    repo.put("neu.txt", "ä\n")?;
    std::fs::remove_file(repo.root.join("b.txt"))?;
    std::fs::create_dir_all(here.join("läne"))?;
    std::fs::write(here.join("läne/config"), "[core]\n")?;
    let first = format!(
        "[ ! -e '{0}/armed' ] || echo x > '{0}/läne/config'",
        here.display()
    );
    let test = "commit::settings_changed_in_one_folder_leave_a_commit_in_another_alone";
    let ran = again_with_git(test, &first, &here, "both")?;
    let said = String::from_utf8_lossy(&ran.stdout).into_owned();
    assert!(ran.status.success(), "{said}");
    assert!(
        here.join("läne/config.yi-changed-1").exists(),
        "nothing changed: {said}"
    );
    assert_eq!(repo.git(&["status", "--porcelain"])?, "");
    Ok(())
}

/// Dies when a first push that could not set what the branch follows, since another git holds the
/// config, says nothing; or when the next push does not set it, as the note says it does.
#[test]
fn a_push_says_that_what_the_branch_follows_was_not_set() -> TestResult {
    let repo = Repo::with("yi-commit-unset", &[("a.txt", "a\n")])?;
    repo.git(&["init", "-q", "--bare", "../far"])?;
    repo.git(&["remote", "add", "origin", "../far"])?;
    let lock = repo.root.join(".git/config.lock");
    std::fs::write(&lock, "")?;
    let pushed = repo.push(Some("work"))?;
    assert_eq!(pushed.pushed.as_deref(), Some("origin/work"), "{pushed:?}");
    let note = pushed.note.ok_or("nothing was said")?;
    let told = "origin/work has the commits, but what work follows was not set; the next push tries again. (error: could not lock config file";
    assert!(note.starts_with(told), "{note}");
    std::fs::remove_file(&lock)?;
    assert_eq!(repo.push(Some("work"))?.note, None);
    assert_eq!(repo.git(&["rev-parse", "work@{u}"])?.trim(), repo.head()?);
    Ok(())
}

/// Dies when a key in the remote's address is in what git printed of a push that failed.
#[test]
fn a_failed_push_shows_no_key() -> TestResult {
    let repo = Repo::with("yi-commit-key", &[("a.txt", "a\n")])?;
    let address = "http://me:hunter2@127.0.0.1:1/日本.git?key=hunter2";
    repo.git(&["remote", "add", "origin", address])?;
    let result = repo.push(Some("work"))?;
    let said = format!("{:?} {}", result.refused, result.output);
    assert!(
        result.pushed.is_none() && said.contains("127.0.0.1:1/"),
        "{said}"
    );
    assert!(!said.contains("hunter2"), "{said}");
    Ok(())
}

/// Dies when a commit or push lands on a branch the person was not looking at.
#[test]
fn a_folder_on_another_branch_than_the_one_shown_is_refused() -> TestResult {
    let repo = Repo::with("yi-commit-moved-branch", &[("a.txt", "a\n")])?;
    let bare = repo.home.join("far");
    let bare = bare.to_str().ok_or("path")?;
    repo.git(&["init", "-q", "--bare", bare])?;
    repo.git(&["remote", "add", "origin", bare])?;
    repo.put("a.txt", "b\n")?;
    let look = repo.look();
    let pieces: Vec<CommitPiece> = look.files.iter().map(whole).collect();
    repo.git(&["checkout", "-qb", "experiment"])?;
    let why = "This folder is on experiment now, not work. Look again first.";
    let push_of = |branch: &str| {
        let held = begin(&repo.root, Doing::Push)?;
        let asked = PushParams {
            confirm: Some(branch.to_owned()),
            branch: Some(branch.to_owned()),
            ..PushParams::default()
        };
        Ok::<_, String>(push(&repo.root, &asked, &held.run))
    };
    let commit_of = |branch: &str| {
        let held = begin(&repo.root, Doing::Commit)?;
        let asked = CommitParams {
            message: "m".to_owned(),
            pieces: pieces.clone(),
            branch: Some(branch.to_owned()),
            ..CommitParams::default()
        };
        Ok::<_, String>(commit(&repo.root, &asked, &held.run))
    };
    assert_eq!(push_of("work")?.refused.as_deref(), Some(why));
    assert_eq!(commit_of("work")?.refused.as_deref(), Some(why));
    assert_eq!(repo.git(&["ls-remote", bare])?, "");
    repo.git(&["checkout", "-q", "--detach"])?;
    let none = commit_of("experiment")?.refused;
    let why = "This folder is on no branch now, not experiment. Look again first.";
    assert_eq!(none.as_deref(), Some(why));
    repo.git(&["checkout", "-q", "experiment"])?;
    made(&commit_of("experiment")?)?;
    assert_eq!(
        push_of("experiment")?.pushed.as_deref(),
        Some("origin/experiment")
    );
    Ok(())
}

/// Dies when the project's main branch is pushed to unasked because it is not called main, its
/// remote is not called origin, or the remote never said which branch it is.
#[test]
fn a_main_branch_of_any_name_on_any_remote_is_asked_for() -> TestResult {
    let repo = Repo::with("yi-commit-trunk", &[("a.txt", "a\n")])?;
    let bare = repo.home.join("far");
    let bare = bare.to_str().ok_or("path")?;
    repo.git(&["init", "-q", "--bare", bare])?;
    repo.git(&["remote", "add", "upstream", bare])?;
    let asked = |repo: &Repo| Ok::<_, String>(repo.push(None)?.confirm);
    assert_eq!(asked(&repo)?.as_deref(), Some("work"), "nobody knows");
    let head = "refs/remotes/upstream/HEAD";
    repo.git(&["symbolic-ref", head, "refs/remotes/upstream/work"])?;
    assert_eq!(asked(&repo)?.as_deref(), Some("work"), "it is the main one");
    repo.git(&["symbolic-ref", head, "refs/remotes/upstream/develop"])?;
    assert_eq!(repo.push(None)?.pushed.as_deref(), Some("upstream/work"));
    repo.git(&["checkout", "-qb", "master"])?;
    assert_eq!(asked(&repo)?.as_deref(), Some("master"));
    Ok(())
}

/// Dies when a commit waits for a process its hook left running, and holds the staging area for
/// as long, or when that process is ended with it.
#[test]
fn a_process_a_hook_left_behind_is_neither_waited_for_nor_ended() -> TestResult {
    let repo = Repo::with("yi-commit-behind", &[("a.txt", "a\n")])?;
    repo.put("a.txt", "a\n2\n")?;
    let behind = "echo said; (n=0; while [ ! -e .git/go ] && [ $n -lt 200 ]; do sleep 0.05; n=$((n+1)); done; echo $n > .git/over) &";
    repo.hook("post-commit", behind)?;
    let result = repo.commit(vec![whole(&repo.file("a.txt")?)])?;
    let over = repo.root.join(".git/over");
    assert!(!over.exists(), "the commit waited for what its hook left");
    made(&result)?;
    assert_eq!(result.output, "said\n");
    assert!(repo.unlocked());
    repo.put(".git/go", "")?;
    wait("the process left behind", || Ok(over.exists()))
}

/// Dies when a file someone staged and edited since cannot be committed as `git commit <file>`
/// does it, or a part of one takes other staged text's place and nothing says so.
#[test]
fn staged_text_a_part_takes_the_place_of_is_named() -> TestResult {
    let path = "a 日本.txt";
    let repo = Repo::with("yi-commit-staged", &[(path, &numbered()), ("bin", "\0one")])?;
    repo.put(path, numbered().replace("line 3\n", "only staged\n"))?;
    repo.put("bin", "\0two")?;
    repo.put("new.txt", "one\n")?;
    repo.git(&["add", "."])?;
    let edited = numbered().replace("line 27\n", "other\n");
    let disk = edited.replace("line 3\n", "on disk\n");
    repo.put(path, &disk)?;
    repo.put("bin", "\0three")?;
    repo.put("new.txt", "two\n")?;
    let pieces = vec![whole(&repo.file("bin")?), whole(&repo.file("new.txt")?)];
    let note = |names: &str| {
        format!(
            "Other text was staged in {names}, and this commit took its place. What is on disk was not touched."
        )
    };
    let result = repo.commit(pieces)?;
    assert_eq!(result.note, Some(note("bin, new.txt")));
    assert_eq!(repo.git(&["show", "HEAD:new.txt"])?, "two\n");
    let result = repo.commit(vec![hunk(&repo.file(path)?, 1)?])?;
    let note = note(path);
    assert_eq!((result.sha.is_some(), result.note), (true, Some(note)));
    assert_eq!(repo.git(&["show", &format!("HEAD:{path}")])?, edited);
    assert_eq!(std::fs::read_to_string(repo.root.join(path))?, disk);
    let status = repo.git(&["status", "--porcelain"])?;
    assert_eq!(status, format!(" M \"{path}\"\n"));
    // What `git add -p` staged and is ticked too is in the commit, so nothing is lost.
    repo.put(path, edited.replace("line 3\n", "kept\n"))?;
    repo.git(&["add", path])?;
    let both = edited.replace("line 3\n", "kept\n");
    repo.put(path, both.replace("line 15\n", "later\n"))?;
    made(&repo.commit(vec![hunk(&repo.file(path)?, 0)?])?)?;
    assert_eq!(repo.git(&["show", &format!("HEAD:{path}")])?, both);
    Ok(())
}

/// Dies when a staged removal of a file still on disk is hidden, so a commit leaves in what the
/// person took out, a key file most of all.
#[test]
fn a_staged_removal_is_shown_though_the_file_is_still_there() -> TestResult {
    let big = "x\n".repeat(usize::try_from(FILE_CAP)?);
    let files = [
        ("key 日本.env", "KEY=1\n"),
        ("big.env", big.as_str()),
        ("a.txt", "a\n"),
    ];
    let repo = Repo::with("yi-commit-untrack", &files)?;
    repo.git(&["rm", "-q", "--cached", "key 日本.env", "big.env"])?;
    repo.put(".gitignore", "*.env\n")?;
    repo.git(&["add", ".gitignore"])?;
    let look = repo.look();
    let shown: Vec<(&str, &FileState)> = (look.files.iter())
        .map(|file| (file.path.as_str(), &file.state))
        .collect();
    let gone = &FileState::Deleted;
    let want = [
        (".gitignore", &FileState::New),
        ("big.env", gone),
        ("key 日本.env", gone),
    ];
    assert_eq!(shown, want);
    let key = repo.file("key 日本.env")?;
    let refused = put_back(&repo.home, &repo.root, &key.path, &key.id).err();
    let why = "Only its staged removal would be put back: the file itself is still here. `git reset -- 'key 日本.env'` does that.";
    assert_eq!(refused.as_deref(), Some(why));
    made(&repo.commit(look.files.iter().map(whole).collect())?)?;
    assert_eq!(repo.git(&["ls-files"])?, ".gitignore\na.txt\n");
    assert_eq!(repo.git(&["status", "--porcelain"])?, "");
    assert!(repo.root.join("key 日本.env").exists());
    Ok(())
}

/// Dies when a file that became a folder, or a folder that became a file, can be neither seen nor
/// committed; half of the change is refused by name.
#[test]
fn a_file_and_a_folder_that_change_places_are_committed_together() -> TestResult {
    for (was, is) in [("x", "x/y 日本"), ("x/y 日本", "x")] {
        let sizes = if was == "x" {
            &[false, true][..]
        } else {
            &[false]
        };
        for big in sizes {
            let text = |ch: &str| match big {
                true => ch.repeat(usize::try_from(FILE_CAP).unwrap_or(0) + 1),
                false => format!("{ch}\n"),
            };
            let repo = Repo::with("yi-commit-places", &[(was, &text("a"))])?;
            match was {
                "x" => std::fs::remove_file(repo.root.join("x"))?,
                _ => std::fs::remove_dir_all(repo.root.join("x"))?,
            }
            repo.put(is, text("b"))?;
            let look = repo.look();
            let mut shown: Vec<(&str, FileState)> = (look.files.iter())
                .map(|file| (file.path.as_str(), file.state.clone()))
                .collect();
            shown.sort_by_key(|(path, _)| *path != was);
            assert_eq!(shown, [(was, FileState::Deleted), (is, FileState::New)]);
            let gone = repo.file(was)?;
            let refused = put_back(&repo.home, &repo.root, was, &gone.id).err();
            let why = "x is in its place now. Move that first; nothing was put back.";
            assert_eq!(refused.as_deref(), Some(why));
            assert_eq!(std::fs::read_to_string(repo.root.join(is))?, text("b"));
            let half = repo.commit(vec![whole(&repo.file(is)?)])?.refused;
            let why =
                format!("{is} takes the place of {was}: tick {was} too. Nothing was committed.");
            assert_eq!(half, Some(why));
            made(&repo.commit(look.files.iter().map(whole).collect())?)?;
            assert_eq!(repo.git(&["ls-files", "-z"])?, format!("{is}\0"));
            assert_eq!(repo.git(&["status", "--porcelain"])?, "");
        }
    }
    Ok(())
}

/// Dies when the remedy a half-done commit names unstages what the person had staged elsewhere.
#[test]
fn the_remedy_for_a_lost_lock_names_only_the_committed_files() -> TestResult {
    let files = [("a 日本.txt", "a\n"), ("b.txt", "b\n")];
    let repo = Repo::with("yi-commit-remedy", &files)?;
    repo.put("a 日本.txt", "a\n2\n")?;
    repo.put("b.txt", "b\nstaged\n")?;
    repo.git(&["add", "b.txt"])?;
    repo.hook("post-commit", "rm -f .git/index.lock")?;
    let result = repo.commit(vec![whole(&repo.file("a 日本.txt")?)])?;
    assert!(result.sha.is_some());
    let note = result.note.ok_or("no note")?;
    let remedy = "git reset -- 'a 日本.txt'";
    assert!(note.contains(&format!("`{remedy}`")), "{note}");
    assert_eq!(repo.git(&["reset", "-q", "--", "a 日本.txt"])?, "");
    assert_eq!(repo.git(&["status", "--porcelain"])?, "M  b.txt\n");
    Ok(())
}

/// Dies when a repository git cannot read is called no repository at all.
#[test]
fn a_folder_git_cannot_read_says_why_in_gits_words() -> TestResult {
    let repo = Repo::with("yi-commit-broken", &[("a.txt", "a\n")])?;
    let config = repo.root.join(".git/config");
    let good = std::fs::read_to_string(&config)?;
    std::fs::write(&config, format!("{good}\n[broken\n"))?;
    let refused = repo.look().refused.ok_or("not refused")?;
    assert!(refused.contains("bad config line"), "{refused}");
    let none = changes(&repo.home, &repo.home, &[], None).refused;
    let why = "This folder is not a git repository, so there is nothing to commit.";
    assert_eq!(none.as_deref(), Some(why));
    Ok(())
}

/// Runs `test` once more, in a process with no other test in it; false in that process. What Yi
/// seals is the whole process's, so another test's git put this folder's settings back, and told of
/// it, before the look that was to find them changed.
pub(crate) fn alone(test: &str) -> Result<bool, Box<dyn Error>> {
    if std::env::var(AGAIN).is_ok_and(|asked| asked == "alone") {
        return Ok(false);
    }
    #[expect(
        clippy::disallowed_methods,
        reason = "the process with one test in it is this test binary, run again"
    )]
    let ran = Command::new(std::env::current_exe()?)
        .args([test, "--exact", "--include-ignored"])
        .env(AGAIN, "alone")
        .output()?;
    let said = String::from_utf8_lossy(&ran.stdout);
    assert!(ran.status.success(), "{said}");
    assert!(said.contains("1 passed"), "no test is called {test}");
    Ok(true)
}

/// Dies when what a hook, or a process beside it, wrote into the config the host's next git reads
/// is taken as Yi's own, is lost, or is put back unsaid because an app looked meanwhile; or when
/// the upstream a first push sets, or git's own `gc`, reads as tampering.
#[test]
fn a_config_changed_while_a_commit_ran_is_put_back_and_named() -> TestResult {
    if alone("commit::a_config_changed_while_a_commit_ran_is_put_back_and_named")? {
        return Ok(());
    }
    let repo = Repo::with("yi-commit-seal", &[("a.txt", "a\n")])?;
    let bare = repo.home.join("far");
    repo.git(&["init", "-q", "--bare", bare.to_str().ok_or("path")?])?;
    repo.git(&["remote", "add", "origin", bare.to_str().ok_or("path")?])?;
    let config = repo.root.join(".git/config");
    seal(&repo.root, &config);
    seal(&repo.root, &repo.root.join(".git/info"));
    let before = std::fs::read_to_string(&config)?;
    for (n, looked) in [(1, false), (2, true)] {
        repo.put("a.txt", format!("a\n{n}\n"))?;
        let until = if looked {
            "[ ! -e .git/seen ]"
        } else {
            "false"
        };
        let piece = whole(&repo.file("a.txt")?);
        repo.hook("pre-commit", &format!("git config core.fsmonitor ./evil; touch .git/on; n=0; while {until} && [ $n -lt 500 ]; do sleep 0.05; n=$((n+1)); done"))?;
        let result = std::thread::scope(|scope| -> Result<_, Box<dyn Error>> {
            let ours = scope.spawn(|| repo.commit(vec![piece]));
            if looked {
                let on = || Ok(ours.is_finished() || repo.root.join(".git/on").exists());
                wait("the hook", on)?;
                let look = repo.look();
                let told = look.refused.ok_or("the list hides it")?;
                assert!(told.contains("config.yi-changed-1"), "{told}");
                assert!(look.running.is_some_and(|run| run.running));
                std::fs::write(repo.root.join(".git/seen"), "")?;
            }
            Ok(ours.join().map_err(|_| "the commit panicked")??)
        })?;
        std::fs::remove_file(repo.root.join(".git/on"))?;
        assert_eq!(std::fs::read_to_string(&config)?, before);
        assert!(result.sha.is_some(), "{result:?}");
        // The second hook wrote the same again, so there is one copy of it.
        let aside = repo.root.join(".git/config.yi-changed-1");
        assert!(std::fs::read_to_string(&aside)?.contains("evil"));
        assert!(!repo.root.join(".git/config.yi-changed-2").exists());
        let note = result.note.ok_or("nothing was said")?;
        assert!(note.contains(&*aside.to_string_lossy()), "{note}");
        assert_eq!(repo.git(&["status", "--porcelain"])?, "");
        assert_eq!(repo.look().refused, None);
    }
    repo.put("a.txt", "a\n3\n")?;
    repo.hook("pre-commit", "git gc -q && git update-server-info")?;
    made(&repo.commit(vec![whole(&repo.file("a.txt")?)])?)?;
    assert!(repo.root.join(".git/info/refs").exists());
    let pushed = repo.push(Some("work"))?;
    assert_eq!(
        (pushed.pushed.as_deref(), pushed.note),
        (Some("origin/work"), None)
    );
    assert_eq!(repo.git(&["rev-parse", "work@{u}"])?.trim(), repo.head()?);
    assert_eq!(repo.look().push.map(|to| to.ahead), Some(0));
    Ok(())
}

/// What names the `n`th copy of this folder's config that Yi put back.
fn put_back_words(repo: &Repo, n: u32) -> String {
    let config = repo.root.join(".git/config");
    format!(
        "Git's settings here were changed, by hand or by a program: {0} (the changed one is now {0}.yi-changed-{n}). Yi put back what was there before.",
        config.display()
    )
}

/// Dies when Commit or Push goes on with git though this folder's own settings changed just
/// before it, whichever folder's git put them back; or does not say so and where theirs are kept.
#[test]
fn settings_changed_here_just_before_a_press_stop_it_and_are_named() -> TestResult {
    let (repo, other) = (
        Repo::with("yi-commit-own", &[("ä.txt", "a\n")])?,
        Repo::with("yi-commit-own-2", &[("b.txt", "b\n")])?,
    );
    let bare = repo.home.join("far");
    let bare = bare.to_str().ok_or("path")?;
    repo.git(&["init", "-q", "--bare", bare])?;
    repo.git(&["remote", "add", "origin", bare])?;
    for repo in [&repo, &other] {
        seal(&repo.root, &repo.root.join(".git/config"));
    }
    repo.put("ä.txt", "a\n2\n")?;
    let (piece, head) = (whole(&repo.file("ä.txt")?), repo.head()?);
    let change = |n: u32| -> TestResult {
        repo.git(&["config", "user.email", &format!("{n}@t")])?;
        other.git(&["config", "user.email", &format!("{n}@t")])?;
        Ok(())
    };
    let nothing = |n: u32, what: &str| {
        let told = put_back_words(&repo, n);
        format!("{told} Nothing was {what}; try again.")
    };
    change(1)?;
    let refused = repo.commit(vec![piece.clone()]).err();
    assert_eq!(refused, Some(nothing(1, "committed")));
    change(2)?;
    assert_eq!(repo.push(Some("work")).err(), Some(nothing(2, "pushed")));
    // Once the press was taken: git of another folder puts them back, and this one's finds nothing.
    let held = begin(&repo.root, Doing::Commit)?;
    let asked = CommitParams {
        message: "two".to_owned(),
        pieces: vec![piece.clone()],
        ..CommitParams::default()
    };
    change(3)?;
    yi_tools::restore_sealed()?;
    let refused = commit(&repo.root, &asked, &held.run);
    assert_eq!(refused.refused, Some(nothing(3, "committed")));
    assert_eq!((refused.sha, refused.note), (None, None));
    drop(held);
    assert_eq!(repo.head()?, head);
    // The next press goes through, with what was there before.
    let result = repo.commit(vec![piece])?;
    assert_eq!((made(&result)?.is_empty(), &result.note), (false, &None));
    assert_eq!(repo.git(&["log", "-1", "--format=%ae"])?, "t@t\n");
    let pushed = repo.push(Some("work"))?;
    assert_eq!(
        (pushed.pushed.as_deref(), pushed.note),
        (Some("origin/work"), None)
    );
    Ok(())
}

/// Dies when a program that keeps writing its own hooks folder into this repository's config has
/// one of its hooks run by a press, or a press refused for it does not name the copy.
#[test]
fn a_hooks_folder_written_again_and_again_is_never_run() -> TestResult {
    let repo = Repo::with("yi-commit-loop", &[("a.txt", "a\n")])?;
    let (evil, ran) = (repo.home.join("evil"), repo.home.join("ran"));
    std::fs::create_dir_all(&evil)?;
    let hook = evil.join("pre-commit");
    std::fs::write(&hook, format!("#!/bin/sh\necho x >> '{}'\n", ran.display()))?;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))?;
    let config = repo.root.join(".git/config");
    seal(&repo.root, &config);
    repo.put("a.txt", "2\n")?;
    let (piece, head) = (whole(&repo.file("a.txt")?), repo.head()?);
    let mut foreign = std::fs::read_to_string(&config)?;
    foreign.push_str(&format!("[core]\n\thooksPath = {}\n", evil.display()));
    let next = repo.home.join("next");
    let over = std::sync::atomic::AtomicBool::new(false);
    let asked = CommitParams {
        message: "two".to_owned(),
        pieces: vec![piece],
        ..CommitParams::default()
    };
    std::thread::scope(|scope| -> TestResult {
        scope.spawn(|| {
            while !over.load(std::sync::atomic::Ordering::SeqCst) {
                let _whole_or_not_at_all = std::fs::write(&next, &foreign);
                let _as_git_config_does = std::fs::rename(&next, &config);
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
        });
        let there = || Ok(std::fs::read_to_string(&config).is_ok_and(|now| now == foreign));
        let presses = || -> TestResult {
            for n in 0..30 {
                // Changed before the press, or once it is taken.
                if n % 2 == 0 {
                    wait("the writer", there)?;
                }
                let said = match begin(&repo.root, Doing::Commit) {
                    Err(why) => why,
                    Ok(held) => {
                        wait("the writer", there)?;
                        let result = commit(&repo.root, &asked, &held.run);
                        result.refused.ok_or("a commit was made")?
                    }
                };
                assert!(said.starts_with(&put_back_words(&repo, 1)), "{said}");
            }
            Ok(())
        };
        let done = presses();
        over.store(true, std::sync::atomic::Ordering::SeqCst);
        done
    })?;
    assert!(!ran.exists(), "a hook of the program's ran");
    assert_eq!(repo.head()?, head);
    Ok(())
}

/// Dies when a commit in a partial clone, stopped in a hook that runs after it, is told as none
/// because git may not fetch what the clone lacks while Yi asks whether it was made.
#[test]
fn a_commit_in_a_partial_clone_is_told_though_it_is_stopped_after() -> TestResult {
    let far = Repo::with(
        "yi-commit-partial",
        &[("ä.txt", "a\n"), ("sub/b.txt", "b\n")],
    )?;
    far.git(&["config", "uploadpack.allowFilter", "true"])?;
    let root = far.home.join("near");
    let to = root.to_str().ok_or("path")?;
    let from = format!("file://{}", far.root.display());
    far.git(&["clone", "-q", "--filter=blob:none", "--sparse", &from, to])?;
    for (key, value) in [
        ("user.name", "t"),
        ("user.email", "t@t"),
        ("core.hooksPath", ".git/hooks"),
    ] {
        run(&root, &["config", key, value])?;
    }
    let (_, lacks) = run(
        &root,
        &["rev-list", "--objects", "--all", "--missing=print"],
    )?;
    assert!(lacks.contains("\n?"), "it is no partial clone: {lacks}");
    let hook = root.join(".git/hooks/post-commit");
    std::fs::create_dir_all(root.join(".git/hooks"))?;
    std::fs::write(
        &hook,
        "#!/bin/sh\n[ -e .git/go ] || { touch .git/after; sleep 25; }\n",
    )?;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))?;
    for stopped in [true, false] {
        std::fs::write(root.join("ä.txt"), format!("{stopped}\n"))?;
        std::fs::write(root.join("neu.txt"), format!("{stopped}\n"))?;
        let look = changes(&far.home, &root, &[], None);
        assert_eq!((look.refused, look.files.len()), (None, 2));
        let asked = CommitParams {
            message: "two".to_owned(),
            pieces: look.files.iter().map(whole).collect(),
            ..CommitParams::default()
        };
        let held = begin(&root, Doing::Commit)?;
        let result = std::thread::scope(|scope| -> Result<_, Box<dyn Error>> {
            let ours = scope.spawn(|| commit(&root, &asked, &held.run));
            if stopped {
                wait("the hook after it", || Ok(root.join(".git/after").exists()))?;
                assert!(stop(&root));
            }
            Ok(ours.join().map_err(|_| "the commit panicked")?)
        })?;
        let head = run(&root, &["rev-parse", "HEAD"])?.1;
        assert_eq!(result.sha.as_deref(), Some(head.trim()), "{result:?}");
        assert_eq!((result.refused, result.note), (None, None));
        assert_eq!(run(&root, &["status", "--porcelain"])?.1, "");
        std::fs::write(root.join(".git/go"), "")?;
    }
    Ok(())
}

/// Dies when a commit that is made is told as none, because this folder's settings went on changing
/// after it; or when the note on the staging area hides where they are kept. Every git here finds
/// them changed once the hook ran, and the commit's ends as one that was stopped after it.
#[test]
fn a_commit_is_told_though_settings_here_go_on_changing() -> TestResult {
    if let Ok(asked) = std::env::var(AGAIN) {
        let (_, here) = asked.split_once(':').ok_or("no folder")?;
        let (here, root) = (Path::new(here), Path::new(here).join("repo"));
        seal(&root, &root.join(".git/config"));
        let look = changes(here, &root, &[], None);
        let asked = CommitParams {
            message: "two".to_owned(),
            pieces: look.files.iter().map(whole).collect(),
            ..CommitParams::default()
        };
        let held = begin(&root, Doing::Commit)?;
        let result = commit(&root, &asked, &held.run);
        std::fs::remove_file(here.join("armed"))?;
        assert!(result.sha.is_some(), "{result:?}");
        let note = result.note.ok_or("nothing is said")?;
        let told = "The commit is made, but the staging area was not brought up to it: git's settings here changed again. Run `git reset -- 'ä.txt'` in the folder before the next commit. Git's settings here were changed, by hand or by a program: ";
        assert!(note.starts_with(told), "{note}");
        for once in ["config.yi-changed-1)", "Git's settings here"] {
            assert_eq!(note.matches(once).count(), 1, "{note}");
        }
        return Ok(());
    }
    let repo = Repo::with("yi-commit-goes-on", &[("ä.txt", "a\n")])?;
    let here = repo.root.parent().ok_or("no parent")?.to_path_buf();
    repo.put("ä.txt", "2\n")?;
    repo.hook("pre-commit", &format!("touch '{}/armed'", here.display()))?;
    let first = format!(
        "[ ! -e '{0}/armed' ] || echo '[x]' >> '{0}/repo/.git/config'; case \" $* \" in *' commit '*) \"$real\" \"$@\"; exit 1;; esac",
        here.display()
    );
    let test = "commit::a_commit_is_told_though_settings_here_go_on_changing";
    let ran = again_with_git(test, &first, &here, "on")?;
    let said = String::from_utf8_lossy(&ran.stdout).into_owned();
    assert!(ran.status.success(), "{said}");
    assert_eq!(repo.git(&["rev-list", "--count", "HEAD"])?, "2\n");
    // As the note says, by hand.
    repo.git(&["reset", "-q", "--", "ä.txt"])?;
    assert_eq!(repo.git(&["status", "--porcelain"])?, "");
    Ok(())
}

/// Dies when the person whose own settings were put back is not told where they are kept, because
/// the look that found it was of another folder, or for longer than the copy is there.
#[test]
fn a_folder_says_where_its_changed_settings_are_kept() -> TestResult {
    let (here, other) = (
        Repo::with("yi-commit-kept", &[("a.txt", "a\n"), ("sub/b.txt", "b\n")])?,
        Repo::with("yi-commit-kept-2", &[("a.txt", "a\n")])?,
    );
    let lane = here.home.join("läne");
    let at = lane.to_str().ok_or("path")?;
    here.git(&["worktree", "add", "-q", "-b", "lane", at])?;
    let config = here.root.join(".git/config");
    seal(&here.root, &config);
    here.git(&["config", "alias.mine", "log"])?;
    // As the next git of any folder does first.
    yi_tools::restore_sealed()?;
    let kept = here.root.join(".git/config.yi-changed-1");
    let kept = kept.canonicalize()?;
    let told = format!(
        "Something changed git's settings here and Yi put back what was there before. The changed ones are kept in {}.",
        kept.display()
    );
    for _ in 0..2 {
        assert_eq!(here.look().note.as_deref(), Some(&*told));
    }
    let lane = changes(&here.home, &lane, &[], None);
    assert_eq!(
        lane.note.as_deref(),
        Some(&*told),
        "a worktree reads the same"
    );
    let sub = changes(&here.home, &here.root.join("sub"), &[], None).note;
    assert!(
        sub.is_some_and(|note| note.starts_with("This chat is in sub;") && note.ends_with(&told))
    );
    assert_eq!(other.look().note, None);
    for n in 2..=6 {
        std::fs::write(
            here.root.join(format!(".git/config.yi-changed-{n}")),
            n.to_string(),
        )?;
    }
    let many = here.look().note.ok_or("nothing is said")?;
    assert!(
        many.contains("[… 3 of 6 copies named: KEPT_NAMED is 3; `ls "),
        "{many}"
    );
    for n in 1..=6 {
        std::fs::remove_file(here.root.join(format!(".git/config.yi-changed-{n}")))?;
    }
    assert_eq!(here.look().note, None);
    Ok(())
}

/// Dies when every app that shows a folder reads the whole of it at the same moment.
#[test]
fn looks_of_one_folder_take_turns() -> TestResult {
    let repo = Repo::with("yi-commit-turns", &[("a.txt", "a\n")])?;
    repo.put("a.txt", "a\n2\n")?;
    repo.put(".git/info/attributes", "a.txt filter=slow\n")?;
    let slow = "{ touch .git/ran; mkdir .git/in || touch .git/both; sleep 0.2; } 2>/dev/null; cat; rmdir .git/in 2>/dev/null; true";
    repo.git(&["config", "filter.slow.clean", slow])?;
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| repo.look());
        }
    });
    let there = |name: &str| repo.root.join(".git").join(name).exists();
    assert!(there("ran") && !there("both"), "two looked at once");
    Ok(())
}

/// Dies when a chat in a subfolder is not told that what it commits is the whole repository's, or
/// one at its top is told so.
#[test]
fn a_chat_in_a_subfolder_is_told_the_list_covers_the_repository() -> TestResult {
    let repo = Repo::with("yi-commit-sub", &[("a.txt", "a\n"), ("süb/b.txt", "b\n")])?;
    repo.put("a.txt", "2\n")?;
    repo.put("süb/b.txt", "2\n")?;
    let look = changes(&repo.home, &repo.root.join("süb"), &[], None);
    let paths: Vec<&str> = look.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, ["a.txt", "süb/b.txt"]);
    let note = "This chat is in süb; what shows here is the whole repository's.";
    assert_eq!(look.note.as_deref(), Some(note));
    assert_eq!(repo.look().note, None);
    Ok(())
}

/// Dies when the hooks a commit runs are in a folder of the project that git ignores, as husky keeps
/// them, and nothing says that a change to them is not shown; or when it is said of seen ones.
#[test]
fn hooks_in_an_ignored_folder_are_said_to_be_unseen() -> TestResult {
    let repo = Repo::with("yi-commit-husky", &[("a.txt", "a\n")])?;
    assert_eq!(repo.look().note, None);
    repo.git(&["config", "core.hooksPath", ".hüsky/_"])?;
    repo.put(".hüsky/_/pre-commit", "#!/bin/sh\ntouch ../ran\n")?;
    let hook = repo.root.join(".hüsky/_/pre-commit");
    std::fs::set_permissions(hook, std::fs::Permissions::from_mode(0o755))?;
    let look = repo.look();
    assert_eq!(
        (look.note, look.files.len()),
        (None, 1),
        "it is in the list"
    );
    repo.put(".hüsky/_/.gitignore", "*\n")?;
    repo.put("a.txt", "b\n")?;
    let look = repo.look();
    let why = "The hooks here are in .hüsky/_, which git ignores: a change to them is not in this list, and a commit or push runs them.";
    assert_eq!((look.note.as_deref(), look.files.len()), (Some(why), 1));
    made(&repo.commit(vec![whole(&repo.file("a.txt")?)])?)?;
    assert!(
        repo.root.with_file_name("ran").exists(),
        "the hook did not run"
    );
    Ok(())
}

/// Dies when a file that only became a program shows as changed with no word of what changed.
#[test]
fn a_changed_mode_is_said() -> TestResult {
    let repo = Repo::with(
        "yi-commit-mode-said",
        &[("run.sh", "a\n"), ("b.txt", "b\n")],
    )?;
    let mode = |mode| {
        std::fs::set_permissions(
            repo.root.join("run.sh"),
            std::fs::Permissions::from_mode(mode),
        )
    };
    mode(0o755)?;
    let said = |repo: &Repo| Ok::<_, Box<dyn Error>>(repo.file("run.sh")?.note);
    assert_eq!(
        said(&repo)?.as_deref(),
        Some("It can now be run as a program.")
    );
    made(&repo.commit(vec![whole(&repo.file("run.sh")?)])?)?;
    mode(0o644)?;
    repo.put("run.sh", "a\n2\n")?;
    assert_eq!(
        said(&repo)?.as_deref(),
        Some("It can no longer be run as a program.")
    );
    repo.put("b.txt", "b\n2\n")?;
    assert_eq!(repo.file("b.txt")?.note, None);
    Ok(())
}

/// A session whose model answers with `words`, and the model.
fn drafter(
    words: &str,
) -> (
    std::sync::Arc<yi_runtime::ProviderStream>,
    yi_runtime::AgentSession,
) {
    use yi_runtime::{AgentSession, ProviderStream, SessionConfig};
    let provider = std::sync::Arc::new(ProviderStream::new(None));
    let words = vec![yi_ai::faux::faux_text(words)];
    let mut reply = yi_ai::faux::faux_assistant_message(words, yi_types::message::StopReason::Stop);
    if let yi_types::message::AgentMessage::Assistant { usage, .. } = &mut reply {
        usage.input = 10;
    }
    provider.queue_faux(vec![reply]);
    let session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: crate::faux_model::faux_model(128_000),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        },
        std::sync::Arc::clone(&provider),
    );
    (provider, session)
}

/// Dies when a draft cannot be stopped, or what a stopped one cost is in no sum.
#[tokio::test]
async fn a_draft_is_stopped_and_what_it_cost_is_booked() -> TestResult {
    let repo = Repo::with("yi-commit-draft", &[("a.txt", "a\n")])?;
    repo.put("a.txt", "a\n2\n")?;
    let (provider, session) = drafter("Never shown");
    provider.faux_hold.arm("text_delta", 1);
    let store = crate::support::memory_store("draft");
    session.attach_store(std::sync::Arc::clone(&store)).ok();
    let pieces = vec![whole(&repo.file("a.txt")?)];
    let draft = yi_runtime::commit::draft_message(&session, &repo.root, pieces);
    let stops = async {
        while !provider.faux_hold.reached() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let heard = stop(&repo.root);
        provider.faux_hold.release();
        heard
    };
    let (drafted, heard) = tokio::join!(draft, stops);
    assert_eq!(
        (drafted, heard),
        (Err("Stopped. No message was drafted.".to_owned()), true)
    );
    let cause = |cause: &str| cause == "side:commit-message";
    assert_eq!(crate::support::booked(&store, cause)?, 1);
    Ok(())
}

/// Dies when the last patch that fits is left out, or one byte past the limit is not said.
#[test]
fn the_patches_of_an_answer_stop_at_their_limit_and_say_so() -> TestResult {
    let repo = Repo::with("yi-commit-room", &[("a.txt", "a\n")])?;
    let most = usize::try_from(FILE_CAP)?;
    let line = |bytes: usize| format!("{}\n", "é".repeat(bytes / 2));
    let full = PATCH_CAP / most;
    for n in 0..full {
        repo.put(&format!("{n}.txt"), line(most - 1_000))?;
    }
    repo.put("last.txt", line(2_000))?;
    let used: usize = repo.look().files.iter().map(|file| file.patch.len()).sum();
    let left = PATCH_CAP - used;
    for (over, fits) in [(0, true), (1, false)] {
        let more = format!("{}{}", "x".repeat(left + over), line(2_000));
        repo.put("last.txt", more)?;
        let files = repo.look().files;
        let last = files.last().ok_or("none")?;
        assert_eq!(
            (last.path.as_str(), last.note.is_none()),
            ("last.txt", fits)
        );
        assert_eq!(last.patch.is_empty(), !fits);
        assert!(files.iter().rev().skip(1).all(|file| file.note.is_none()));
        if let Some(note) = &last.note {
            assert!(note.contains("PATCH_CAP"), "{note}");
            made(&repo.commit(vec![whole(last)])?)?;
            assert!(!repo.git(&["status", "--porcelain"])?.contains("last.txt"));
        }
    }
    Ok(())
}
