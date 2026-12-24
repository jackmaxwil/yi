//! A person's commit of chosen pieces over real repositories: what `git show` and `git status`
//! say afterwards is the judge, never what the code under test says of itself.
use std::error::Error;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use yi_runtime::commit::{FILE_CAP, MAX_FILES, begin, changes, commit, push, put_back, stop};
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

/// Dies when a commit skips the person's signing key: a key that refuses must stop the commit and
/// say so, as it does when they type it.
#[test]
fn a_signing_key_that_refuses_stops_the_commit() -> TestResult {
    let repo = Repo::with("yi-commit-sign", &[("a.txt", "a\n")])?;
    repo.put("a.txt", "a\n2\n")?;
    let signer = repo.home.join("signer");
    std::fs::write(&signer, "#!/bin/sh\necho 'no key today' >&2\nexit 1\n")?;
    std::fs::set_permissions(&signer, std::fs::Permissions::from_mode(0o755))?;
    repo.git(&["config", "gpg.program", signer.to_str().ok_or("path")?])?;
    repo.git(&["config", "gpg.format", "openpgp"])?;
    repo.git(&["config", "commit.gpgsign", "true"])?;
    let refused = repo.commit(vec![whole(&repo.file("a.txt")?)])?;
    assert!(
        refused.sha.is_none() && refused.output.contains("no key today"),
        "{refused:?}"
    );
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

/// Dies when a push goes anywhere but the branch of its own name, reaches the main branch on one
/// press, or puts itself over commits the remote has.
#[test]
fn a_push_says_where_it_goes_asks_twice_for_main_and_never_forces() -> TestResult {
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
    put_back(&repo.root, "a.txt", second)?;
    let one = [
        numbered().replace("line 9\n", "line 9\nadded\n"),
        numbered(),
    ]
    .concat();
    assert_eq!(std::fs::read_to_string(repo.root.join("a.txt"))?, one);
    assert!(put_back(&repo.root, "a.txt", second).is_err(), "it is gone");
    put_back(&repo.root, "gone.txt", &repo.file("gone.txt")?.id)?;
    assert_eq!(repo.git(&["status", "--porcelain"])?, " M a.txt\n");
    Ok(())
}

/// Dies when a long list or a big file is cut in silence: each cap is met, then passed by one.
#[test]
fn a_cut_list_and_a_big_file_say_so() -> TestResult {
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
    std::fs::remove_dir_all(repo.root.join("many"))?;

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
    // Six files under the file cap are past the answer's: the last ones lose only their patch.
    for n in 0..6 {
        repo.put(&format!("wide-{n}"), "y\n".repeat(cap / 2 - 1))?;
    }
    let files = repo.look().files;
    let shown = files.iter().filter(|file| file.note.is_none()).count();
    assert!((1..6).contains(&shown), "{shown} shown");
    let last = files.last().ok_or("none")?;
    assert!(
        last.note
            .as_deref()
            .is_some_and(|note| note.contains("PATCH_CAP"))
    );
    made(&repo.commit(files.iter().map(whole).collect())?)?;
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
    let names = ["a.txt", "b ü.txt", "c.txt"];
    let base: Vec<(&str, String)> = names.map(|name| (name, numbered())).to_vec();
    let base: Vec<(&str, &str)> = base.iter().map(|(n, t)| (*n, t.as_str())).collect();
    for seed in [11, 29, 47_u64] {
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
    }
    Ok(())
}
