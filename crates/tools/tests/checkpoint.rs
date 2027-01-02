use std::fs;

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn std::error::Error>>;

const FOREIGN_INDEX: &str = "yi-checkpoint-foreign-index";

#[test]
fn undo_restores_and_removes_non_ascii_paths() -> TestResult {
    let root = Scratch::new("yi-checkpoint-non-ascii")?;
    let project = root.join("project");
    fs::create_dir_all(&project)?;
    fs::write(project.join("naïve.txt"), "before\n")?;
    let checkpoints = yi_tools::Checkpoints::open(&root.join("shadow"), &project)?;
    let turn_start = checkpoints.capture()?;
    fs::write(project.join("naïve.txt"), "after\n")?;
    fs::write(project.join("日本.txt"), "new\n")?;

    let mut changed = checkpoints.restore(&turn_start, None)?;
    changed.sort_by(|left, right| left.path.cmp(&right.path));
    let names: Vec<String> = changed
        .iter()
        .map(|change| change.path.display().to_string())
        .collect();
    assert_eq!(names, ["naïve.txt", "日本.txt"]);
    assert_eq!(fs::read_to_string(project.join("naïve.txt"))?, "before\n");
    assert!(
        !project.join("日本.txt").exists(),
        "the added file is removed"
    );
    Ok(())
}

mod preview {
    use super::*;
    use yi_tools::{Change, ChangeKind, Checkpoints, TreeId};

    struct Fixture {
        _root: Scratch,
        project: std::path::PathBuf,
        checkpoints: Checkpoints,
        start: TreeId,
        end: TreeId,
    }

    /// One turn that changed a file, added one and deleted one, then a hand edit after it ended.
    fn fixture() -> TestResult2<Fixture> {
        let root = Scratch::new("yi-checkpoint-preview")?;
        let project = root.join("project");
        fs::create_dir_all(&project)?;
        for (name, body) in [
            ("restored.txt", "v1\n"),
            ("gone.txt", "g1\n"),
            ("kept.txt", "k1\n"),
        ] {
            fs::write(project.join(name), body)?;
        }
        let checkpoints = Checkpoints::open(&root.join("store"), &project)?;
        let start = checkpoints.capture()?;
        fs::write(project.join("restored.txt"), "v2\n")?;
        fs::write(project.join("added.txt"), "a1\n")?;
        fs::remove_file(project.join("gone.txt"))?;
        fs::write(project.join("kept.txt"), "k2\n")?;
        let end = checkpoints.capture()?;
        fs::write(project.join("kept.txt"), "k3\n")?;
        Ok(Fixture {
            _root: root,
            project,
            checkpoints,
            start,
            end,
        })
    }

    type TestResult2<T> = Result<T, Box<dyn std::error::Error>>;

    fn named(changes: &[Change]) -> Vec<(String, ChangeKind)> {
        let mut named: Vec<(String, ChangeKind)> = changes
            .iter()
            .map(|change| (change.path.display().to_string(), change.kind))
            .collect();
        named.sort_by(|left, right| left.0.cmp(&right.0));
        named
    }

    fn read(fixture: &Fixture, file: &str) -> Option<String> {
        fs::read_to_string(fixture.project.join(file)).ok()
    }

    /// Dies with a preview that promises a path the act leaves alone, or writes one: the picker's
    /// whole promise is that the two are the same list.
    #[test]
    fn a_preview_names_exactly_what_a_restore_moves() -> TestResult {
        let fixture = fixture()?;
        let preview = fixture
            .checkpoints
            .plan(&fixture.start, Some(&fixture.end))?;
        assert_eq!(
            read(&fixture, "restored.txt").as_deref(),
            Some("v2\n"),
            "the preview wrote the work tree"
        );
        assert!(fixture.project.join("added.txt").exists());
        assert!(!fixture.project.join("gone.txt").exists());
        let acted = fixture
            .checkpoints
            .restore(&fixture.start, Some(&fixture.end))?;
        assert_eq!(named(&preview), named(&acted));
        Ok(())
    }

    /// Dies with a preview that reports a hand-edited path as moved: the act would then be read as
    /// safe for a file it keeps, which is D248's rule seen from the preview side.
    #[test]
    fn a_path_changed_after_the_turn_is_previewed_as_kept_and_the_file_is_left_alone() -> TestResult
    {
        let fixture = fixture()?;
        let preview = fixture
            .checkpoints
            .plan(&fixture.start, Some(&fixture.end))?;
        assert!(
            named(&preview).contains(&("kept.txt".to_owned(), ChangeKind::Kept)),
            "{preview:?}"
        );
        fixture
            .checkpoints
            .restore(&fixture.start, Some(&fixture.end))?;
        assert_eq!(read(&fixture, "kept.txt").as_deref(), Some("k3\n"));
        assert_eq!(read(&fixture, "restored.txt").as_deref(), Some("v1\n"));
        assert_eq!(read(&fixture, "gone.txt").as_deref(), Some("g1\n"));
        assert!(!fixture.project.join("added.txt").exists());
        Ok(())
    }
}

#[test]
fn a_capture_leaves_the_callers_git_index_untouched() -> TestResult {
    let foreign = std::env::var_os("GIT_INDEX_FILE")
        .filter(|path| path.to_string_lossy().ends_with(FOREIGN_INDEX));
    let Some(index) = foreign else {
        let root = Scratch::new("yi-checkpoint-index-rerun")?;
        let test = crate::exact_path(
            module_path!(),
            "a_capture_leaves_the_callers_git_index_untouched",
        );
        let rerun = yi_tools::command(std::env::current_exe()?)
            .args(["--exact", &test])
            .env("GIT_INDEX_FILE", root.join(FOREIGN_INDEX))
            .output()?;
        let said = String::from_utf8_lossy(&rerun.stdout) + String::from_utf8_lossy(&rerun.stderr);
        assert!(
            rerun.status.success() && said.contains("1 passed"),
            "{said}"
        );
        return Ok(());
    };
    let root = Scratch::new("yi-checkpoint-index")?;
    let project = root.join("project");
    fs::create_dir_all(&project)?;
    fs::write(project.join("kept.txt"), "before\n")?;
    let checkpoints = yi_tools::Checkpoints::open(&root.join("shadow"), &project)?;
    let tree = checkpoints.capture()?;
    fs::write(project.join("kept.txt"), "after\n")?;
    checkpoints.restore(&tree, None)?;
    assert_eq!(fs::read_to_string(project.join("kept.txt"))?, "before\n");
    assert!(
        !std::path::Path::new(&index).exists(),
        "the shadow git wrote the caller's GIT_INDEX_FILE"
    );
    Ok(())
}

mod one_store {
    use super::*;
    use yi_tools::Checkpoints;

    fn git(dir: &std::path::Path, args: &[&str]) -> TestResult {
        let status = yi_tools::keyless_command("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .current_dir(dir)
            .status()?;
        assert!(status.success(), "git {args:?}");
        Ok(())
    }

    fn repo(root: &std::path::Path) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
        let main = root.join("main");
        std::fs::create_dir_all(&main)?;
        git(&main, &["init", "-q", "-b", "main"])?;
        git(&main, &["commit", "-q", "--allow-empty", "-m", "first"])?;
        Ok(main)
    }

    fn stores(checkpoints: &std::path::Path) -> Result<usize, std::io::Error> {
        Ok(std::fs::read_dir(checkpoints)?.count())
    }

    /// Dies with an index per store, not per tree: a capture took a sibling's staged files.
    #[test]
    fn parallel_trees_share_one_store_and_each_captures_only_its_own() -> TestResult {
        let root = Scratch::new("yi-one-store")?;
        let main = repo(&root)?;
        let store = root.join("checkpoints");
        let mut trees = Vec::new();
        for at in 0..8 {
            let tree = root.join(format!("tree-{at}"));
            git(
                &main,
                &["worktree", "add", "-q", "--detach", &tree.to_string_lossy()],
            )?;
            std::fs::write(tree.join(format!("only-{at}.txt")), "mine\n")?;
            trees.push(tree);
        }
        let handles: Vec<_> = trees
            .iter()
            .cloned()
            .enumerate()
            .map(|(at, tree)| {
                let store = store.clone();
                crate::threads::spawn(move || -> Result<(), String> {
                    let checkpoints =
                        Checkpoints::open(&store, &tree).map_err(|e| e.to_string())?;
                    let captured = checkpoints.capture().map_err(|e| e.to_string())?;
                    for other in 0..8 {
                        let shown = checkpoints.show(&captured, &format!("only-{other}.txt"));
                        assert_eq!(shown.is_ok(), other == at, "tree {at} holding only-{other}");
                    }
                    Ok(())
                })
            })
            .collect();
        for handle in handles {
            handle.join().map_err(|_| "a capture panicked")??;
        }
        assert_eq!(stores(&store)?, 1, "one store per repository");
        Ok(())
    }

    /// An old session's `/undo` names a tree in the per-path store, which ages out on its own.
    #[test]
    fn a_tree_from_before_the_shared_store_is_served_from_the_old_one() -> TestResult {
        let root = Scratch::new("yi-legacy-store")?;
        let store = root.join("checkpoints");
        let project = root.join("project");
        std::fs::create_dir_all(&project)?;
        std::fs::write(project.join("old.txt"), "before\n")?;
        // A directory that is no repository keys by its path, which is the old store's name.
        let old = Checkpoints::open(&store, &project)?.capture()?;
        git(&project, &["init", "-q", "-b", "main"])?;
        std::fs::write(project.join("old.txt"), "after\n")?;
        let held = Checkpoints::open_holding(&store, &project, &old)?;
        assert_eq!(held.show(&old, "old.txt")?, "before\n");
        Ok(())
    }

    /// Retention ages a store by its directory's mtime: an index in a subdirectory would let a
    /// prune race captures.
    #[test]
    fn a_capture_moves_the_store_dirs_mtime() -> TestResult {
        let root = Scratch::new("yi-store-mtime")?;
        let main = repo(&root)?;
        let store = root.join("checkpoints");
        let checkpoints = Checkpoints::open(&store, &main)?;
        let dir = std::fs::read_dir(&store)?.next().ok_or("no store")??.path();
        let then = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        std::fs::File::open(&dir)?.set_modified(then)?;
        checkpoints.capture()?;
        assert!(
            std::fs::metadata(&dir)?.modified()? > then,
            "the mtime stayed"
        );
        Ok(())
    }

    #[test]
    fn the_repositorys_exclude_list_reaches_the_shared_store() -> TestResult {
        let root = Scratch::new("yi-store-exclude")?;
        let main = repo(&root)?;
        let store = root.join("checkpoints");
        std::fs::write(main.join("secret.env"), "x\n")?;
        std::fs::write(main.join(".git/info/exclude"), "secret.env\n")?;
        let tree = Checkpoints::open(&store, &main)?.capture()?;
        assert!(
            Checkpoints::open(&store, &main)?
                .show(&tree, "secret.env")
                .is_err()
        );
        std::fs::write(main.join("later.env"), "x\n")?;
        std::fs::write(main.join(".git/info/exclude"), "secret.env\nlater.env\n")?;
        let checkpoints = Checkpoints::open(&store, &main)?;
        let tree = checkpoints.capture()?;
        assert!(
            checkpoints.show(&tree, "later.env").is_err(),
            "an edit reached the next open"
        );
        Ok(())
    }

    /// The prototype's `checkStat=minimal` missed this rewrite, so it is not ported.
    #[test]
    fn a_same_size_same_mtime_rewrite_is_seen() -> TestResult {
        let root = Scratch::new("yi-store-racy")?;
        let main = repo(&root)?;
        let file = main.join("data.txt");
        std::fs::write(&file, "aaaa\n")?;
        let stamp =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options()
            .write(true)
            .open(&file)?
            .set_modified(stamp)?;
        let checkpoints = Checkpoints::open(&root.join("checkpoints"), &main)?;
        let before = checkpoints.capture()?;
        // Git reads ctime in whole seconds, so a rewrite within one is out of this store's reach.
        std::thread::sleep(std::time::Duration::from_millis(1100));
        std::fs::write(&file, "bbbb\n")?;
        std::fs::File::options()
            .write(true)
            .open(&file)?
            .set_modified(stamp)?;
        let after = checkpoints.capture()?;
        assert_ne!(before, after, "the rewrite was missed");
        Ok(())
    }
}

mod deadline {
    use crate::scratch::Scratch;
    use std::error::Error;
    use std::time::Duration;
    use yi_tools::{CheckpointError, Checkpoints};

    /// A git ahead of the real one on PATH, slow only for `add`. nextest gives each test its own
    /// process, so it reaches no other test.
    fn slow_add(dir: &Scratch) -> Result<(), Box<dyn Error>> {
        let marker = dir.join("slow");
        shimmed(
            dir,
            &format!(
                "if [ -e '{}' ]; then case \"$*\" in *' add '*) touch \"$GIT_INDEX_FILE.lock\"; sleep 30;; esac; fi",
                marker.display()
            ),
        )
    }

    /// `before` runs ahead of every git, with the real one in `$real` and git's own arguments.
    fn shimmed(dir: &Scratch, before: &str) -> Result<(), Box<dyn Error>> {
        use std::os::unix::fs::PermissionsExt;
        let path = std::env::var_os("PATH").ok_or("no PATH")?;
        let real = (std::env::split_paths(&path).map(|dir| dir.join("git")))
            .find(|candidate| candidate.is_file())
            .ok_or("no git on PATH")?;
        let body = format!(
            "#!/bin/sh\nreal='{}'\n{before}\nexec \"$real\" \"$@\"\n",
            real.display()
        );
        let shim = dir.join("git");
        std::fs::write(&shim, body)?;
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755))?;
        let joined = std::env::join_paths(
            std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&path)),
        )?;
        unsafe { std::env::set_var("PATH", joined) };
        Ok(())
    }

    /// Dies with the lock left behind: every capture after a kill would fail on `index.lock`.
    #[test]
    fn a_killed_capture_clears_its_lock_and_the_next_one_works() -> Result<(), Box<dyn Error>> {
        let (root, shim) = (
            Scratch::new("yi-capture-kill")?,
            Scratch::new("yi-capture-shim")?,
        );
        let project = root.join("project");
        std::fs::create_dir_all(&project)?;
        std::fs::write(project.join("a.txt"), "a\n")?;
        slow_add(&shim)?;
        let checkpoints = Checkpoints::open(&root.join("store"), &project)?;
        std::fs::write(shim.join("slow"), "")?;
        let begun = std::time::Instant::now();
        let killed = checkpoints.capture_within(Duration::from_millis(200));
        assert!(
            matches!(killed, Err(CheckpointError::Deadline { .. })),
            "{killed:?}"
        );
        assert!(
            begun.elapsed() < Duration::from_secs(20),
            "the kill did not end it"
        );
        std::fs::remove_file(shim.join("slow"))?;
        assert!(checkpoints.capture_within(Duration::from_secs(30)).is_ok());
        assert!(checkpoints.capture().is_ok());
        Ok(())
    }

    /// Dies with the clean-up taking any lock: another process's would go, and two gits write one index.
    #[test]
    fn a_killed_capture_leaves_a_lock_that_was_there_before_it() -> Result<(), Box<dyn Error>> {
        let (root, shim) = (
            Scratch::new("yi-capture-other")?,
            Scratch::new("yi-capture-shim2")?,
        );
        let project = root.join("project");
        std::fs::create_dir_all(&project)?;
        std::fs::write(project.join("a.txt"), "a\n")?;
        slow_add(&shim)?;
        let store = root.join("store");
        let checkpoints = Checkpoints::open(&store, &project)?;
        // The index exists only once a capture has written it.
        checkpoints.capture()?;
        let repo = store_dir(&store)?;
        let theirs = repo.join(format!("{}.lock", index_name(&repo)?));
        std::fs::write(&theirs, "")?;
        std::fs::write(shim.join("slow"), "")?;
        let killed = checkpoints.capture_within(Duration::from_millis(200));
        assert!(killed.is_err(), "{killed:?}");
        assert!(theirs.exists(), "another process's lock went");
        Ok(())
    }

    /// A git killed with its Yi left its lock, and every later capture of that project failed unseen.
    #[test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the lock is aged by the file's own clock"
    )]
    fn a_capture_clears_a_lock_no_git_can_still_hold_and_leaves_a_younger_one()
    -> Result<(), Box<dyn Error>> {
        let root = Scratch::new("yi-capture-stale")?;
        let project = root.join("project");
        std::fs::create_dir_all(&project)?;
        std::fs::write(project.join("a.txt"), "a\n")?;
        let store = root.join("store");
        let checkpoints = Checkpoints::open(&store, &project)?;
        checkpoints.capture()?;
        let repo = store_dir(&store)?;
        let lock = repo.join(format!("{}.lock", index_name(&repo)?));
        let left = |minutes: u64| -> Result<(), Box<dyn Error>> {
            let at = std::time::SystemTime::now() - Duration::from_secs(minutes * 60);
            Ok(std::fs::File::create(&lock)?.set_modified(at)?)
        };
        left(9)?;
        let held = checkpoints.capture();
        assert!(held.is_err(), "another git may still hold it: {held:?}");
        assert!(lock.exists(), "another git's lock went");
        left(11)?;
        // Another Yi, whose capture of this store is slow and not dead.
        let other = std::fs::File::open(&repo)?;
        other.lock_shared()?;
        let held = checkpoints.capture();
        assert!(held.is_err(), "another Yi's git still holds it: {held:?}");
        assert!(lock.exists(), "a live git's lock went");
        drop(other);
        checkpoints.capture()?;
        assert!(!lock.exists());
        Ok(())
    }

    /// Incident: a per-call index named `index-<hash>.call` had its lock derived by replacing that
    /// extension, so a kill cleared the shared index's lock and left the capture's own behind.
    #[test]
    fn a_killed_per_call_capture_clears_its_own_lock() -> Result<(), Box<dyn Error>> {
        let (root, shim) = (
            Scratch::new("yi-capture-call")?,
            Scratch::new("yi-capture-shim3")?,
        );
        let project = root.join("project");
        std::fs::create_dir_all(&project)?;
        std::fs::write(project.join("a.txt"), "a\n")?;
        slow_add(&shim)?;
        let store = root.join("store");
        let checkpoints = Checkpoints::open(&store, &project)?;
        let repo = store_dir(&store)?;
        std::fs::write(shim.join("slow"), "")?;
        let killed = checkpoints
            .own_index()
            .capture_within(Duration::from_millis(200));
        assert!(
            matches!(killed, Err(CheckpointError::Deadline { .. })),
            "{killed:?}"
        );
        std::fs::remove_file(shim.join("slow"))?;
        let stale: Vec<String> = (std::fs::read_dir(&repo)?.flatten())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".call.lock"))
            .collect();
        assert!(
            stale.is_empty(),
            "a killed per-call capture left its own lock: {stale:?}"
        );
        assert!(
            checkpoints
                .own_index()
                .capture_within(Duration::from_secs(30))
                .is_ok()
        );
        Ok(())
    }

    /// The store's own directory, found from the `HEAD` a capture leaves in it.
    fn store_dir(store: &std::path::Path) -> Result<std::path::PathBuf, Box<dyn Error>> {
        let head = (std::fs::read_dir(store)?.flatten())
            .flat_map(|repo| {
                std::fs::read_dir(repo.path())
                    .into_iter()
                    .flatten()
                    .flatten()
            })
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("HEAD"))
            });
        head.and_then(|head| head.parent().map(std::path::Path::to_path_buf))
            .ok_or_else(|| "no store".into())
    }

    /// Dies with a person's own git settings deciding the patch: its readers find a file by the
    /// `a/` and `b/` in its header, and miss it in a coloured, unprefixed or handed-off one.
    #[test]
    fn a_persons_git_settings_do_not_shape_the_patch() -> Result<(), Box<dyn Error>> {
        for (key, value) in [
            ("diff.noprefix", "true"),
            ("diff.mnemonicPrefix", "true"),
            ("color.ui", "always"),
            ("diff.external", "true"),
            ("diff.words.textconv", "true"),
        ] {
            let (root, store) = (
                Scratch::new("yi-own-git")?,
                Scratch::new("yi-own-git-store")?,
            );
            std::fs::write(root.join(".gitattributes"), "*.txt diff=words\n")?;
            std::fs::write(root.join("notes.txt"), "alpha\n")?;
            let checkpoints = yi_tools::Checkpoints::open(&store, &root)?;
            let first = checkpoints.capture()?;
            let config = store_dir(&store)?.join("config");
            let set = yi_tools::host_command("git", &root)?
                .args(["config", "--file"])
                .arg(config)
                .args([key, value])
                .status()?;
            assert!(set.success(), "{key}");
            std::fs::write(root.join("notes.txt"), "beta\n")?;
            let patch = checkpoints.diff(&first, &checkpoints.capture()?)?;
            let patch = patch.as_str();
            let head = "diff --git a/notes.txt b/notes.txt\n";
            assert!(patch.starts_with(head), "{key}: {patch:?}");
            assert!(patch.ends_with("\n-alpha\n+beta\n"), "{key}: {patch:?}");
        }
        Ok(())
    }

    fn index_name(repo: &std::path::Path) -> Result<String, Box<dyn Error>> {
        let found = (std::fs::read_dir(repo)?.flatten())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .find(|name| name.starts_with("index-"));
        Ok(found.ok_or("no index in the store")?)
    }

    #[test]
    fn within_its_deadline_a_capture_is_the_plain_one() -> Result<(), Box<dyn Error>> {
        let root = Scratch::new("yi-capture-within")?;
        let project = root.join("project");
        std::fs::create_dir_all(&project)?;
        std::fs::write(project.join("a.txt"), "a\n")?;
        let checkpoints = Checkpoints::open(&root.join("store"), &project)?;
        let bound = checkpoints.capture_within(Duration::from_secs(30))?;
        assert_eq!(bound, checkpoints.capture()?);
        Ok(())
    }

    /// Dies with the drop refused once a journal grew past what was staged, and with the tree
    /// read from the index a turn's own capture stages into, which puts the plan store back.
    #[test]
    fn a_turn_capture_between_the_drop_and_the_tree_puts_nothing_back() -> Result<(), Box<dyn Error>>
    {
        let (root, shim) = (
            Scratch::new("yi-capture-excluding")?,
            Scratch::new("yi-capture-shim4")?,
        );
        let project = root.join("project");
        std::fs::create_dir_all(project.join(".yi/plans"))?;
        std::fs::write(project.join("a.txt"), "a\n")?;
        let bare = Checkpoints::open(&root.join("bare"), &project)?.capture()?;
        let ops = project.join(".yi/plans/ops.jsonl");
        std::fs::write(&ops, "init\n")?;
        let store = root.join("store");
        let checkpoints = Checkpoints::open(&store, &project)?;
        assert_ne!(checkpoints.capture()?, bare, "a turn's tree has the plans");
        let repo = store_dir(&store)?;
        let shared = repo.join(index_name(&repo)?);
        shimmed(
            &shim,
            &format!(
                "case \"$*\" in *' rm '*) echo grew >> '{}'; \"$real\" \"$@\" || exit; \
                 GIT_INDEX_FILE='{}' exec \"$real\" --git-dir '{}' --work-tree . add --all -- . ;; esac",
                ops.display(),
                shared.display(),
                repo.display()
            ),
        )?;
        let tree = checkpoints.capture_excluding(&[std::path::Path::new(".yi/plans")])?;
        assert_eq!(tree, bare, "the plan store came back into the tree");
        assert!(std::fs::read_to_string(&ops)?.contains("grew"));
        let indexes = (std::fs::read_dir(&repo)?.flatten())
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("index-"));
        assert_eq!(indexes.count(), 1, "the capture's own index is gone");
        Ok(())
    }
}

/// Dies with a person's save waiting out a snapshot of the whole project.
#[test]
fn a_kept_file_waits_for_no_capture() -> TestResult {
    let root = Scratch::new("yi-checkpoint-keep")?;
    let project = root.join("project");
    fs::create_dir_all(&project)?;
    // Bytes that do not compress, so the capture is at it far longer than a few git calls.
    let mut seed = 1_u32;
    let noise = (0..96 << 20).map(|_| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        seed.to_le_bytes()[3]
    });
    fs::write(project.join("big.bin"), noise.collect::<Vec<u8>>())?;
    let shadow = root.join("shadow");
    let store = yi_tools::Checkpoints::open(&shadow, &project)?;
    let locked = || {
        let stores = fs::read_dir(&shadow).into_iter().flatten().flatten();
        let mut files = stores
            .flat_map(|store| fs::read_dir(store.path()))
            .flatten();
        files
            .any(|file| file.is_ok_and(|file| file.path().extension().is_some_and(|e| e == "lock")))
    };
    std::thread::scope(|scope| -> TestResult {
        let capture = scope.spawn(|| store.capture().is_ok());
        while !locked() && !capture.is_finished() {
            std::thread::yield_now();
        }
        let kept = store.keep("src/日本.rs", b"mine\n")?;
        assert!(locked(), "the save was kept only once the capture was done");
        let name = store.spelled("src/cafe\u{301}.rs");
        assert!(
            locked(),
            "{name} was spelled only once the capture was done"
        );
        assert_eq!(store.show(&kept, "src/日本.rs")?, "mine\n");
        assert!(
            store.show(&kept, "big.bin").is_err(),
            "it holds that file alone"
        );
        assert!(capture.join().is_ok_and(|done| done));
        Ok(())
    })
}

/// Dies when a copy of git's index gets the time it was made: a file changed in the second of the
/// commit then reads as unchanged. The copy lands on an old one, as macOS keeps the time of a new.
#[test]
fn a_copied_index_still_shows_a_change_made_in_the_second_of_the_commit() -> TestResult {
    let root = Scratch::new("yi-index-copy")?;
    let git =
        |index: &std::path::Path, args: &[&str]| -> Result<String, Box<dyn std::error::Error>> {
            let mut git = yi_tools::host_command("git", &root)?;
            let named = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
            git.current_dir(&*root).args(named).args(args);
            let out = git.env("GIT_INDEX_FILE", index).output()?;
            assert!(out.status.success(), "{args:?}: {out:?}");
            Ok(String::from_utf8(out.stdout)?)
        };
    let (own, copy) = (root.join(".git/index"), root.join("copy"));
    let second = || {
        std::time::SystemTime::UNIX_EPOCH
            .elapsed()
            .map(|t| t.as_secs())
    };
    git(&own, &["init", "-q"])?;
    let mut same = false;
    for turn in 0..20 {
        fs::write(root.join("日本.txt"), format!("{turn:02}\n"))?;
        git(&own, &["add", "日本.txt"])?;
        let staged = second()?;
        fs::write(root.join("日本.txt"), "xx\n")?;
        let at = |path: &std::path::Path| fs::metadata(path)?.modified();
        same = second()? == staged && at(&own)? <= at(&root.join("日本.txt"))?;
        if same {
            break;
        }
    }
    assert!(same, "no stage and change fell into one second");
    fs::write(&copy, "an older copy")?;
    let next = second()?;
    while second()? < next + 1 {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    yi_tools::copy_index(&own, &copy)?;
    let shown = git(
        &copy,
        &[
            "-c",
            "core.quotePath=false",
            "diff",
            "--name-only",
            "日本.txt",
        ],
    )?;
    assert_eq!(shown, "日本.txt\n");
    Ok(())
}
