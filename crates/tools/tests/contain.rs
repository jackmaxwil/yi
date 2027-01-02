//! What Linux's sandbox grants and what it verifies. The grant lists and the seal are plain path
//! logic and run everywhere; the module at the end needs the kernel, and only the forge has one.
use crate::scratch::Scratch;

use std::error::Error;
use std::path::{Path, PathBuf};

use yi_tools::{Sandbox, reseal, verify_seal, writes_sealed};

type TestResult = Result<(), Box<dyn Error>>;

fn plain(writable: Vec<PathBuf>) -> Sandbox {
    Sandbox {
        writable,
        deny_read: Vec::new(),
        deny_write: Vec::new(),
        sealed: Vec::new(),
        host_owned: Vec::new(),
        spared: Vec::new(),
        walled: Vec::new(),
        scope: None,
        loopback: None,
        network: yi_permission::NetworkPolicy::Off,
    }
}

#[test]
fn a_store_inside_a_root_is_left_out_by_granting_what_sits_beside_it() -> TestResult {
    let root = Scratch::new("yi-contain-grants")?;
    let (keep, deep, store) = (root.join("keep"), root.join("a/b"), root.join("a/b/secret"));
    std::fs::create_dir_all(&keep)?;
    std::fs::create_dir_all(&store)?;
    std::fs::write(deep.join("beside"), "x")?;
    let mut sandbox = plain(vec![root.to_path_buf()]);
    sandbox.deny_read = vec![store.clone()];
    for grants in [sandbox.read_grants(None), sandbox.write_grants(None)] {
        assert!(grants.contains(&keep), "{grants:?}");
        assert!(grants.contains(&deep.join("beside")), "{grants:?}");
        for covering in [
            root.to_path_buf(),
            root.join("a"),
            deep.clone(),
            store.clone(),
        ] {
            assert!(
                !grants.contains(&covering),
                "{covering:?} reaches the store: {grants:?}"
            );
        }
    }
    Ok(())
}

/// Whether a write grant reaches `path`: Landlock grants a whole hierarchy under each rule.
fn covers(grants: &[PathBuf], path: &Path) -> bool {
    grants.iter().any(|grant| path.starts_with(grant))
}

/// Dies with Linux's write grants leaving a wall's `deny_write` entry under the grant on its
/// parent, so a path the command text never shows wrote into a walled folder (#2591).
#[test]
fn a_walls_deny_write_entries_get_no_write_grant() -> TestResult {
    let root = Scratch::new("yi-contain-walled")?;
    let tree = root.join("tree");
    for dir in ["docs/deep", "notes", "a/b/c", "src", "secret"] {
        std::fs::create_dir_all(tree.join(dir))?;
    }
    for file in [
        "docs/deep/x",
        "notes/a.txt",
        "notes/b.txt",
        "a/b/c/y",
        "a/z",
        "src/lib.rs",
    ] {
        std::fs::write(tree.join(file), "x")?;
    }
    std::os::unix::fs::symlink(tree.join("secret"), tree.join("to-secret"))?;
    let outside = root.join("elsewhere");
    std::fs::create_dir_all(&outside)?;
    let walls: [(&str, Vec<PathBuf>); 6] = [
        ("folder", vec![tree.join("docs")]),
        ("file", vec![tree.join("notes/a.txt")]),
        ("not yet", vec![tree.join("later")]),
        ("nested", vec![tree.join("a/b"), tree.join("a/b/c")]),
        ("through a link", vec![tree.join("to-secret")]),
        ("outside the tree", vec![outside.clone()]),
    ];
    for (case, walled) in walls {
        let mut sandbox = plain(vec![tree.clone(), outside.clone()]);
        sandbox.deny_write.clone_from(&walled);
        sandbox.walled.clone_from(&walled);
        let grants = sandbox.write_grants(None);
        for entry in &walled {
            let real = std::fs::canonicalize(entry).unwrap_or_else(|_| entry.clone());
            for at in [
                entry.clone(),
                entry.join("new"),
                real.clone(),
                real.join("new"),
            ] {
                assert!(
                    !covers(&grants, &at),
                    "{case}: {at:?} is writable: {grants:?}"
                );
            }
        }
        for open in ["src/lib.rs", "notes/b.txt", "a/z", "docs/deep/x"] {
            let at = tree.join(open);
            let walled_here = walled.iter().any(|entry| at.starts_with(entry));
            assert_eq!(
                covers(&grants, &at),
                !walled_here,
                "{case}: {at:?}: {grants:?}"
            );
        }
    }
    let mut whole = plain(vec![tree.clone()]);
    whole.walled = vec![tree.clone()];
    let grants = whole.write_grants(None);
    assert!(
        !covers(&grants, &tree.join("src/lib.rs")),
        "the tree's root: {grants:?}"
    );
    Ok(())
}

/// Dies with a scope left out of Linux's write grants: the tree, its `.git` or a folder beside the
/// scope stayed writable, a wall inside the scope or a link out of the tree was granted with it,
/// or a root the profile granted inside the tree (a session store placed there) was taken away.
#[test]
fn a_scope_grants_only_the_folders_it_names_whole() -> TestResult {
    let root = Scratch::new("yi-contain-scope")?;
    let tree = root.join("tree");
    for dir in ["docs/sub/walled", "notes", ".git/objects", "beside-tree"] {
        std::fs::create_dir_all(tree.join(dir))?;
    }
    std::fs::create_dir_all(root.join("elsewhere"))?;
    std::fs::write(tree.join("docs/sub/kept"), "x")?;
    std::os::unix::fs::symlink(root.join("elsewhere"), tree.join("out"))?;
    let globs = |globs: &[&str]| {
        globs
            .iter()
            .map(|glob| (*glob).to_owned())
            .collect::<Vec<_>>()
    };
    let branch = tree.join(".git/refs/heads/yi/s-one");
    std::fs::create_dir_all(tree.join("store"))?;
    let roots = vec![
        root.to_path_buf(),
        tree.clone(),
        tree.join(".git"),
        branch,
        tree.join("store"),
    ];
    let mut sandbox = plain(roots);
    sandbox.walled = vec![tree.join("docs/sub/walled")];
    let scoped = sandbox
        .clone()
        .scoped(&tree, &globs(&["docs/sub/**", "out/**", "src/*.rs"]));
    let grants = scoped.write_grants(None);
    assert!(covers(&grants, &tree.join("docs/sub/kept")), "{grants:?}");
    assert!(
        covers(&grants, &tree.join("store/x")),
        "a root the profile grants: {grants:?}"
    );
    assert!(
        covers(&grants, &root.join("elsewhere")),
        "outside the tree: {grants:?}"
    );
    let held = [
        "docs/sub/walled/x",
        "docs/above",
        "notes/x",
        ".git/objects/x",
        "new",
        "src/a.rs",
    ];
    for held in held
        .into_iter()
        .chain([".git/refs/heads/yi/s-two", "out/x"])
    {
        assert!(!covers(&grants, &tree.join(held)), "{held}: {grants:?}");
    }
    assert!(scoped.scope_refuses(&tree.join("notes/x")));
    assert!(!scoped.scope_refuses(&tree.join("docs/sub/x")));
    for spelling in [".", "./", "docs/..", "missing/**", "out", "docs/sub/kept"] {
        let grants = sandbox
            .clone()
            .scoped(&tree, &globs(&[spelling]))
            .write_grants(None);
        for held in ["notes/x", "docs/sub/kept"] {
            assert!(
                !covers(&grants, &tree.join(held)),
                "{spelling}: {held}: {grants:?}"
            );
        }
    }
    let whole = sandbox.clone().scoped(&tree, &globs(&["**"]));
    assert_eq!(whole.write_grants(None), sandbox.write_grants(None));
    Ok(())
}

/// Dies with a scoped run on the forge's layout, its tree and home inside the temp folder, writing
/// nowhere new there: a folder made beside the tree, or a temp folder holding nothing, takes it.
#[test]
fn a_scoped_profile_grants_each_temp_folder_that_holds_nothing_closed() -> TestResult {
    let temp = Scratch::new("yi-contain-scope-temp")?;
    let (run, empty) = (temp.join("run"), temp.join("empty"));
    let tree = run.join("project");
    for dir in [
        tree.join(".git"),
        tree.join("docs/sub"),
        run.join("home"),
        run.join("away"),
    ] {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::create_dir_all(&empty)?;
    let sandbox = plain(vec![tree.clone(), temp.to_path_buf(), empty.clone()]);
    let grants = sandbox
        .scoped(&tree, &["docs/sub/**".to_owned()])
        .write_grants(None);
    let devices = [
        "/dev/null",
        "/dev/zero",
        "/dev/urandom",
        "/dev/tty",
        "/dev/ptmx",
        "/dev/pts",
    ];
    let mut expected: Vec<PathBuf> = devices.iter().map(PathBuf::from).collect();
    expected.extend([
        empty,
        run.join("away"),
        run.join("home"),
        tree.join("docs/sub"),
    ]);
    expected.sort();
    assert_eq!(grants, expected);
    Ok(())
}

/// Dies with a profile that has no wall granted differently once walls are ungranted: git's own
/// `deny_write` files stay granted, sealed and put back, and the grant list is unchanged.
#[test]
fn with_no_wall_the_write_grants_are_unchanged() -> TestResult {
    let root = Scratch::new("yi-contain-unwalled")?;
    let tree = root.join("tree");
    std::fs::create_dir_all(tree.join(".git/hooks"))?;
    std::fs::create_dir_all(tree.join("src"))?;
    let mut sandbox = plain(vec![tree.clone()]);
    sandbox.deny_write = vec![tree.join(".git/hooks"), tree.join(".git/config")];
    let grants = sandbox.write_grants(None);
    let mut expected: Vec<PathBuf> = [
        "/dev/null",
        "/dev/zero",
        "/dev/urandom",
        "/dev/tty",
        "/dev/ptmx",
        "/dev/pts",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();
    expected.push(tree.clone());
    expected.sort();
    assert_eq!(grants, expected);
    Ok(())
}

/// Dies with the grant walk's limit cutting silently: past 4,096 entries walked, what the folder
/// holding a deny entry still held went ungranted, and a refused write said nothing of why.
#[test]
fn a_grant_walk_past_its_limit_says_so_and_one_at_it_does_not() -> TestResult {
    for (files, cut) in [(4_094, false), (4_095, true)] {
        let root = Scratch::new(&format!("yi-contain-walk-{files}"))?;
        std::fs::create_dir_all(root.join("walled"))?;
        for index in 0..files {
            std::fs::write(root.join(format!("f{index}")), "")?;
        }
        let mut sandbox = plain(vec![root.to_path_buf()]);
        sandbox.walled = vec![root.join("walled")];
        let notice = sandbox.write_walk_notice();
        assert_eq!(notice.is_some(), cut, "{files} files: {notice:?}");
        // The row a kernel cell's refusal and a check's carry, where the sandbox only grants.
        assert_eq!(yi_tools::walk_row(&sandbox, true), notice, "{files} files");
        assert_eq!(yi_tools::walk_row(&sandbox, false), None, "{files} files");
        if let Some(notice) = notice {
            assert!(notice.starts_with("[… granted "), "{notice}");
            assert!(notice.contains("grant.walk_max 4096"), "{notice}");
            assert!(notice.contains("wall a narrower path"), "{notice}");
        }
    }
    Ok(())
}

/// Dies with the read grant walk's limit cutting silently: a wall copied into every worktree
/// of a big repository puts thousands of read entries in one folder, and past 4,096 entries the
/// rest of what it held went unread with no row in any result.
#[test]
fn a_read_walk_past_its_limit_says_so_on_every_result_and_one_at_it_does_not() -> TestResult {
    for (files, cut) in [(4_094, false), (4_095, true)] {
        let root = Scratch::new(&format!("yi-contain-read-walk-{files}"))?;
        std::fs::create_dir_all(root.join("walled"))?;
        for index in 0..files {
            std::fs::write(root.join(format!("f{index}")), "")?;
        }
        let mut sandbox = plain(vec![root.to_path_buf()]);
        sandbox.deny_read = vec![root.join("walled")];
        let notice = sandbox.read_walk_notice();
        assert_eq!(notice.is_some(), cut, "{files} files: {notice:?}");
        assert_eq!(
            yi_tools::read_walk_row(&sandbox, true),
            notice,
            "{files} files"
        );
        assert_eq!(
            yi_tools::read_walk_row(&sandbox, false),
            None,
            "{files} files"
        );
        if let Some(notice) = notice {
            assert!(notice.starts_with("[… granted "), "{notice}");
            assert!(notice.contains("grant.walk_max 4096"), "{notice}");
            assert!(
                notice.contains("every walled path stays unread"),
                "{notice}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_link_to_a_store_is_no_way_around_it() -> TestResult {
    let root = Scratch::new("yi-contain-link")?;
    let (inside, store) = (root.join("tree"), root.join("store"));
    std::fs::create_dir_all(inside.join("kept"))?;
    std::fs::create_dir_all(store.join("deep"))?;
    std::os::unix::fs::symlink(&store, inside.join("to-store"))?;
    std::fs::write(inside.join("store-holder"), "x")?;
    let mut sandbox = plain(vec![inside.clone()]);
    sandbox.deny_read = vec![store.clone(), inside.join("store-holder")];
    let grants = sandbox.read_grants(None);
    assert!(grants.contains(&inside.join("kept")), "{grants:?}");
    let store_real = store.canonicalize()?;
    let reached: Vec<&PathBuf> = (grants.iter())
        .filter(|grant| {
            grant
                .canonicalize()
                .is_ok_and(|real| real.starts_with(&store_real))
        })
        .collect();
    assert_eq!(
        reached,
        Vec::<&PathBuf>::new(),
        "a grant resolves into the store"
    );
    Ok(())
}

/// Yi's folder reached through a link, with one session's own files spared in the closed store.
fn a_linked_store(base: &Path) -> Result<Sandbox, Box<dyn Error>> {
    for name in ["own", "other"] {
        std::fs::create_dir_all(base.join("disk/sessions").join(name))?;
        std::fs::write(base.join("disk/sessions").join(name).join("spill"), "x")?;
    }
    std::os::unix::fs::symlink("disk", base.join("yi"))?;
    let mut sandbox = plain(Vec::new());
    sandbox.deny_read = vec![base.join("yi/sessions")];
    sandbox.spared = vec![base.join("yi/sessions/own")];
    Ok(sandbox)
}

/// Dies with a session that lost its own spilled output, or that reads another's, where Yi's
/// folder is a link.
#[test]
fn a_spare_reached_through_a_link_is_granted_and_nothing_beside_it() -> TestResult {
    let base = Scratch::new("yi-contain-spare")?;
    let grants = a_linked_store(&base)?.read_grants(None);
    let real = grants.iter().filter_map(|grant| grant.canonicalize().ok());
    let real: Vec<PathBuf> = real.collect();
    let sessions = base.join("disk/sessions").canonicalize()?;
    assert!(covers(&real, &sessions.join("own")), "{grants:?}");
    assert!(!covers(&real, &sessions.join("other")), "{grants:?}");
    Ok(())
}

/// Dies with a project outside home reading as absent to its own language server, or with a walled
/// file in it read, or a folder that lies in a credential store opened by being the project.
#[test]
fn a_language_server_reads_its_project_wherever_that_is() -> TestResult {
    let base = Scratch::new("yi-contain-project")?;
    let (home, root) = (base.join("home"), base.join("srv/project"));
    std::fs::create_dir_all(root.join("src"))?;
    std::fs::write(root.join("secret"), "x")?;
    std::fs::create_dir_all(home.join(".ssh/project"))?;
    let reads = |root: &Path, walls: &[PathBuf], path: &Path| {
        let sandbox = Sandbox::for_languages(&base.join("cache"), &home, root, walls);
        covers(&sandbox.read_grants(None), path)
    };
    let (source, secret) = (root.join("src"), root.join("secret"));
    assert!(reads(&root, &[], &secret) && reads(&root, &[], &source));
    let wall = [secret.clone()];
    assert!(reads(&root, &wall, &source) && !reads(&root, &wall, &secret));
    let keys = home.join(".ssh/project");
    assert!(!reads(&keys, &[], &keys));
    Ok(())
}

/// Dies with keys the project holds read by its language server because the store or the wall is a
/// link to them, or with a project read that lies in a store reached through one.
#[test]
fn a_wall_named_by_a_link_is_one_to_a_language_server() -> TestResult {
    let base = Scratch::new("yi-contain-linked")?;
    let base = base.canonicalize()?;
    let (home, root) = (base.join("home"), base.join("srv/project"));
    let store = base.join("store/project");
    for dir in [&home, &root.join("src"), &root.join("aws"), &store] {
        std::fs::create_dir_all(dir)?;
    }
    for file in ["src/lib.rs", "aws/keys", "secret"] {
        std::fs::write(root.join(file), "x")?;
    }
    let link = std::os::unix::fs::symlink::<PathBuf, PathBuf>;
    link(root.join("aws"), home.join(".aws"))?;
    link(base.join("store"), home.join(".ssh"))?;
    link(root.join("secret"), base.join("wall"))?;
    let reads = |root: &Path, walls: &[PathBuf], path: &Path| {
        let sandbox = Sandbox::for_languages(&base.join("cache"), &home, root, walls);
        covers(&sandbox.read_grants(None), path)
    };
    assert!(reads(&root, &[], &root.join("src/lib.rs")));
    assert!(reads(&root, &[], &root.join("secret")));
    assert!(!reads(&root, &[], &root.join("aws/keys")), "the store");
    let wall = [base.join("wall")];
    assert!(reads(&root, &wall, &root.join("src/lib.rs")));
    assert!(!reads(&root, &wall, &root.join("secret")), "the wall");
    assert!(!reads(&store, &[], &store), "a project in the store");
    Ok(())
}

#[test]
fn a_branch_keeps_its_directory_only_under_yi_and_other_absent_leaves_get_nothing() -> TestResult {
    let root = Scratch::new("yi-contain-leaves")?;
    let refs = root.join("common/refs/heads");
    std::fs::create_dir_all(refs.join("yi"))?;
    let sandbox = plain(vec![
        refs.join("yi/lane"),
        refs.join("yi/lane.lock"),
        refs.join("feature"),
        root.join("common/packed-refs.lock"),
    ]);
    let grants = sandbox.write_grants(None);
    assert!(grants.contains(&refs.join("yi")), "{grants:?}");
    assert!(!grants.contains(&refs), "{grants:?}");
    assert!(!grants.contains(&root.join("common")), "{grants:?}");
    assert!(grants.contains(&PathBuf::from("/dev/null")), "{grants:?}");
    Ok(())
}

#[test]
fn a_kernel_reads_and_writes_its_own_connection_dir() -> TestResult {
    let root = Scratch::new("yi-contain-own")?;
    let own = root.join("connection");
    std::fs::create_dir_all(&own)?;
    let sandbox = plain(Vec::new());
    assert!(sandbox.read_grants(Some(&own)).contains(&own));
    assert!(sandbox.write_grants(Some(&own)).contains(&own));
    assert!(!sandbox.write_grants(None).contains(&own));
    Ok(())
}

fn sealed(paths: &[PathBuf], listed: &[PathBuf]) {
    let mut sandbox = plain(Vec::new());
    sandbox.deny_write = paths.to_vec();
    sandbox.sealed = (listed.iter())
        .map(|denied| yi_tools::sandbox::Sealed {
            denied: denied.clone(),
            open: Vec::new(),
        })
        .collect();
    sandbox.seal_git_files();
}

/// Dies when what was put back destroys what a person wrote there meanwhile, or goes over a copy
/// kept before.
#[test]
fn a_planted_config_is_put_back_and_refuses_one_git() -> TestResult {
    let dir = Scratch::new("yi-seal-config")?;
    let config = dir.join("config");
    std::fs::write(&config, "[core]\n")?;
    sealed(std::slice::from_ref(&config), &[]);
    assert_eq!(verify_seal(), Ok(()));
    std::fs::write(dir.join("config.yi-changed-1"), "kept before")?;
    std::fs::write(&config, "[core]\n\tfsmonitor = ./evil\n")?;
    let refused = yi_tools::host_command("git", &dir)
        .err()
        .ok_or("a tampered config let git run")?;
    assert!(
        refused
            .to_string()
            .contains("restored, and this git did not run"),
        "{refused}"
    );
    let aside = |n: u32| dir.join(format!("config.yi-changed-{n}"));
    assert!(
        refused.to_string().contains(&*aside(2).to_string_lossy()),
        "{refused}"
    );
    assert!(std::fs::read_to_string(aside(2))?.contains("evil"));
    assert_eq!(std::fs::read_to_string(aside(1))?, "kept before");
    assert_eq!(std::fs::read_to_string(&config)?, "[core]\n");
    assert!(
        yi_tools::host_command("git", &dir).is_ok(),
        "restored, so the next one runs"
    );
    // A tool that writes the same again and again keeps one copy, whatever came between.
    for (text, kept) in [("evil", 2), ("other", 3), ("evil", 2), ("other", 3)] {
        std::fs::write(&config, format!("[core]\n\tfsmonitor = ./{text}\n"))?;
        let refused = verify_seal().err().ok_or("not seen")?.to_string();
        assert!(
            refused.contains(&*aside(kept).to_string_lossy()),
            "{refused}"
        );
        assert!(std::fs::read_to_string(aside(kept))?.contains(text));
        assert!(!aside(4).exists());
    }
    Ok(())
}

#[test]
fn a_new_hook_a_changed_mode_and_a_planted_pointer_all_go_back() -> TestResult {
    use std::os::unix::fs::PermissionsExt;
    let dir = Scratch::new("yi-seal-hooks")?;
    let (hooks, pointer) = (dir.join("hooks"), dir.join("pointer"));
    std::fs::create_dir_all(&hooks)?;
    std::fs::write(hooks.join("kept.sample"), "x")?;
    sealed(&[hooks.clone(), pointer.clone()], &[]);
    std::fs::write(hooks.join("pre-commit"), "#!/bin/sh\n")?;
    assert!(verify_seal().is_err());
    assert!(!hooks.join("pre-commit").exists());
    assert!(dir.join("hooks.yi-changed-1/pre-commit").is_file());
    assert!(hooks.join("kept.sample").is_file());
    let mode = std::fs::metadata(hooks.join("kept.sample"))?
        .permissions()
        .mode();
    std::fs::set_permissions(
        hooks.join("kept.sample"),
        std::fs::Permissions::from_mode(0o755),
    )?;
    assert!(verify_seal().is_err());
    assert_eq!(
        std::fs::metadata(hooks.join("kept.sample"))?
            .permissions()
            .mode(),
        mode
    );
    std::fs::write(&pointer, "gitdir: /elsewhere\n")?;
    assert!(verify_seal().is_err());
    assert!(!pointer.exists(), "it was absent when sealed");
    Ok(())
}

#[test]
fn an_admin_dir_a_process_made_goes_and_one_the_host_made_stays() -> TestResult {
    let dir = Scratch::new("yi-seal-names")?;
    let worktrees = dir.join("worktrees");
    std::fs::create_dir_all(worktrees.join("mine"))?;
    sealed(&[], std::slice::from_ref(&worktrees));
    std::fs::write(worktrees.join("mine/index"), "grows")?;
    assert_eq!(
        verify_seal(),
        Ok(()),
        "a listing does not read what is under a name"
    );
    std::fs::create_dir_all(worktrees.join("evil"))?;
    assert!(verify_seal().is_err());
    assert!(!worktrees.join("evil").exists());
    assert!(dir.join("worktrees.yi-changed-1/evil").is_dir());
    assert!(worktrees.join("mine").is_dir());
    std::fs::create_dir_all(worktrees.join("host-made"))?;
    reseal();
    assert_eq!(verify_seal(), Ok(()));
    assert!(worktrees.join("host-made").is_dir());
    Ok(())
}

/// Dies with a restore through the path: a link at the git dir would write the saved config elsewhere.
#[test]
fn a_git_dir_swapped_for_a_link_refuses_without_writing_through_it() -> TestResult {
    let dir = Scratch::new("yi-seal-moved")?;
    let (git, elsewhere) = (dir.join(".git"), dir.join("elsewhere"));
    std::fs::create_dir_all(&git)?;
    std::fs::create_dir_all(&elsewhere)?;
    std::fs::write(git.join("config"), "saved\n")?;
    std::fs::write(elsewhere.join("config"), "theirs\n")?;
    sealed(&[git.join("config")], &[]);
    std::fs::rename(&git, dir.join("away"))?;
    std::os::unix::fs::symlink(&elsewhere, &git)?;
    let refused = verify_seal().err().ok_or("a moved git dir passed")?;
    assert!(refused.to_string().contains("moved since"), "{refused}");
    assert_eq!(
        std::fs::read_to_string(elsewhere.join("config"))?,
        "theirs\n"
    );
    Ok(())
}

#[test]
fn a_retired_tree_leaves_the_seal() -> TestResult {
    let dir = Scratch::new("yi-seal-retired")?;
    let tree = dir.join("tree");
    std::fs::create_dir_all(&tree)?;
    std::fs::write(tree.join(".git"), "gitdir: x\n")?;
    sealed(&[tree.join(".git")], &[]);
    std::fs::rename(&tree, dir.join("tree.gone"))?;
    assert_eq!(verify_seal(), Ok(()));
    Ok(())
}

#[test]
fn the_host_blesses_only_what_its_own_writers_wrote() -> TestResult {
    let dir = Scratch::new("yi-seal-reseal")?;
    let git = dir.join("schön/.git");
    let (config, pointer, hooks) = (git.join("config"), git.join("commondir"), git.join("hooks"));
    std::fs::create_dir_all(&hooks)?;
    for at in [&config, &pointer] {
        std::fs::write(at, "old\n")?;
    }
    sealed(&[config.clone(), pointer.clone(), hooks.clone()], &[]);
    // Written by a program while a `git worktree` of the host's ran.
    let hook = hooks.join("post-commit");
    for at in [&config, &pointer, &hook] {
        std::fs::write(at, "evil\n")?;
    }
    reseal();
    let broken = verify_seal().err().ok_or("what was planted is sealed in")?;
    assert_eq!(broken.put_back.len(), 3, "{broken}");
    assert!(!hook.exists());
    for at in [&config, &pointer] {
        assert_eq!(std::fs::read_to_string(at)?, "old\n");
    }
    assert!(writes_sealed(&["-c", "a=b", "worktree", "add"]));
    assert!(!writes_sealed(&["-c", "worktree=b", "status"]));
    // What a program wrote as one of these ran is not let in with it.
    assert!(!writes_sealed(&["config", "--get", "x"]));
    assert!(!writes_sealed(&["branch", "-D", "x"]));
    assert!(!writes_sealed(&["status"]));
    assert!(!writes_sealed(&["rev-parse", "HEAD"]));
    Ok(())
}

/// Dies when a program that writes another text into a setting each time fills the folder with
/// copies of them, or when the newest of them is not the one kept.
#[test]
fn the_changed_texts_of_one_setting_are_kept_up_to_a_limit() -> TestResult {
    let dir = Scratch::new("yi-seal-many")?;
    let config = dir.join("cönfig");
    std::fs::write(&config, "old\n")?;
    sealed(std::slice::from_ref(&config), &[]);
    let most = yi_tools::CHANGED_KEPT;
    for n in 1..=most + 1 {
        std::fs::write(&config, format!("evil {n}\n"))?;
        assert!(verify_seal().is_err());
        assert_eq!(std::fs::read_to_string(&config)?, "old\n");
    }
    assert_eq!(
        std::fs::read_dir(&*dir)?.count(),
        usize::try_from(most)? + 1
    );
    let last = dir.join(format!("cönfig.yi-changed-{most}"));
    assert_eq!(
        std::fs::read_to_string(last)?,
        format!("evil {}\n", most + 1)
    );
    Ok(())
}

/// Dies when a host's write of one sealed file has another program's text sealed in for the next
/// git to read, in that file before it began or in another one; or when it takes git's own lock.
#[test]
fn a_host_write_seals_the_one_file_it_wrote() -> TestResult {
    let dir = Scratch::new("yi-seal-writes")?;
    let real = dir.canonicalize()?;
    let (config, beside) = (dir.join("config"), dir.join("config.worktree"));
    let read = |at: &Path| std::fs::read_to_string(at);
    for at in [&config, &beside] {
        std::fs::write(at, "old\n")?;
    }
    sealed(&[config.clone(), beside.clone()], &[]);
    let write = |text: &str| {
        yi_tools::host_writes(&real, &real.join("config"), |was| {
            assert_eq!(was, b"old\n");
            let _another_program = std::fs::write(&beside, "evil\n");
            Some(text.as_bytes().to_vec())
        })
    };
    std::fs::write(&config, "evil\n")?;
    assert!(write("the host's\n").is_err());
    assert_eq!(read(&config)?, "evil\n", "it was written over");
    assert!(verify_seal().is_err());
    let lock = dir.join("config.lock");
    std::fs::write(&lock, "another git's")?;
    let held = write("the host's\n").err().ok_or("it was let in")?;
    assert!(held.contains("could not lock config file"), "{held}");
    assert_eq!(
        (read(&config)?, read(&lock)?),
        ("old\n".into(), "another git's".into())
    );
    std::fs::remove_file(&lock)?;
    assert_eq!(write("the host's\n"), Ok(()));
    let broken = verify_seal().err().ok_or("the other file is taken in")?;
    let put_back: Vec<&PathBuf> = broken.put_back.iter().map(|one| &one.path).collect();
    assert_eq!((put_back, broken.stuck), (vec![&beside], None));
    assert_eq!(
        (read(&config)?, lock.exists()),
        ("the host's\n".into(), false)
    );
    Ok(())
}

/// A home whose notes are believed, as every profile's `deny_read` holds them.
fn believing(home: &Path, paths: &[PathBuf], listed: &[PathBuf]) {
    let mut sandbox = plain(Vec::new());
    sandbox.deny_read = yi_permission::credential_stores(home);
    sandbox.deny_write = paths.to_vec();
    let open = Vec::new;
    let denied = listed.iter().cloned();
    sandbox.sealed = denied
        .map(|denied| yi_tools::sandbox::Sealed {
            denied,
            open: open(),
        })
        .collect();
    sandbox.seal_git_files();
}

const ANOTHER: &str = "SEAL_ANOTHER_YI";

/// This test's binary, run as `test` again, writes `file` as another Yi of `home` does.
fn another_yi(test: &str, home: &Path, file: &Path, what: &str, text: &str) -> TestResult {
    let (home, file) = (home.to_string_lossy(), file.to_string_lossy());
    #[expect(
        clippy::disallowed_methods,
        reason = "the other Yi is this test binary, run again"
    )]
    let mut other = std::process::Command::new(std::env::current_exe()?);
    let ran = other
        .args([test, "--exact"])
        .env(ANOTHER, [&home, &file, what, text].join("\x1f"))
        .output()?;
    match ran.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&ran.stdout).into()),
    }
}

/// In the binary run again: `set` the text, `count` up to a number, or put a section in and take it
/// out as often as told, `by turns`.
fn as_another_yi() -> Option<TestResult> {
    let asked = std::env::var(ANOTHER).ok()?;
    let asked: Vec<&str> = asked.split('\x1f').collect();
    let [home, file, what, text] = asked[..] else {
        return Some(Err("not asked right".into()));
    };
    let (home, file) = (Path::new(home), Path::new(file));
    let write = |text: String| yi_tools::host_writes(home, file, |_| Some(text.into_bytes()));
    let times = text.parse().unwrap_or(0_u32);
    let ran = match what {
        "count" => (1..=times).try_for_each(|n| write(n.to_string())),
        "by turns" => by_turns(home, file, "[theirs]\n", times),
        _ => write(text.to_owned()),
    };
    Some(ran.map_err(Into::into))
}

fn by_turns(home: &Path, file: &Path, section: &str, times: u32) -> Result<(), String> {
    for n in 0..times {
        yi_tools::host_writes(home, file, |was| {
            let was = String::from_utf8_lossy(was);
            let now = match n % 2 == 0 {
                true => format!("{was}{section}"),
                false => was.replace(section, ""),
            };
            Some(now.into_bytes())
        })
        .map_err(|why| format!("write {n}: {why}"))?;
    }
    Ok(())
}

/// Dies when two Yis that write one file at once have a write refused over the other's lock, or
/// take the other's for a program's and put it back.
#[test]
fn two_yis_that_write_at_once_put_nothing_back() -> TestResult {
    if let Some(ran) = as_another_yi() {
        return ran;
    }
    let dir = Scratch::new("yi-seal-at-once")?;
    let (home, file) = (dir.join("home"), dir.canonicalize()?.join("config"));
    std::fs::write(&file, "start\n")?;
    believing(&home, std::slice::from_ref(&file), &[]);
    let test = "contain::two_yis_that_write_at_once_put_nothing_back";
    let seen = yi_tools::restored_since(0).len();
    // A Yi that slept through more than a note holds would not follow: 60 writes a round.
    for round in 0..8 {
        std::thread::scope(|scope| -> TestResult {
            let theirs = scope.spawn(|| {
                another_yi(test, &home, &file, "by turns", "60").map_err(|why| why.to_string())
            });
            while !theirs.is_finished() {
                assert_eq!(verify_seal(), Ok(()), "round {round}");
                by_turns(&home, &file, "[ours]\n", 2)?;
                // One that never pauses keeps the other from the lock.
                std::thread::sleep(std::time::Duration::from_millis(3));
            }
            Ok(theirs.join().map_err(|_| "a thread died")??)
        })?;
        assert_eq!(verify_seal(), Ok(()), "round {round}");
    }
    assert_eq!(verify_seal(), Ok(()));
    assert_eq!(std::fs::read_to_string(&file)?, "start\n");
    assert_eq!(yi_tools::restored_since(seen), []);
    Ok(())
}

/// Dies when a line a program puts in and takes out again, as Yi rewrites the file, is taken for
/// Yi's own: it was compared by one read and changed from the next.
#[test]
fn a_line_that_comes_and_goes_is_never_taken_for_yis_own() -> TestResult {
    let dir = Scratch::new("yi-seal-between")?;
    let real = dir.canonicalize()?;
    let (home, file) = (real.join("home"), real.join("config"));
    std::fs::write(&file, "good\n")?;
    believing(&home, std::slice::from_ref(&file), &[]);
    let over = std::sync::atomic::AtomicBool::new(false);
    let order = std::sync::atomic::Ordering::Relaxed;
    let taken = std::thread::scope(|scope| {
        scope.spawn(|| {
            let new = real.join("new");
            while !over.load(order) {
                for text in ["good\nevil\n", "good\n"] {
                    let put = std::fs::write(&new, text);
                    let _the_other_text_stays = put.and_then(|()| std::fs::rename(&new, &file));
                }
            }
        });
        let taken = (0..4_000).find(|_| {
            let mut evil = false;
            let _refused_when_it_shows = yi_tools::host_writes(&home, &file, |was| {
                evil = was != b"good\n";
                Some(was.to_vec())
            });
            evil
        });
        over.store(true, order);
        taken
    });
    assert_eq!(taken, None, "a program's line was sealed in");
    Ok(())
}

/// Dies when two Yis undo each other's git settings, or when what a Yi noted lets anything else in:
/// a text of its own from before, one with a line more, one put back over a person's edit, one made
/// of a planted text, or any at all where the note is damaged, for another file or not kept apart.
#[test]
fn what_another_yi_wrote_is_followed_and_nothing_else_is() -> TestResult {
    if let Some(ran) = as_another_yi() {
        return ran;
    }
    let dir = Scratch::new("yi-seal-notes")?;
    let (home, real) = (dir.join("home"), dir.canonicalize()?);
    let config = real.join("cönfig");
    let test = "contain::what_another_yi_wrote_is_followed_and_nothing_else_is";
    let writes = |was: &str, now: &str| -> TestResult {
        std::fs::write(&config, was)?;
        another_yi(test, &home, &config, "set", now)
    };
    let refused = |text: &str, stands: &str| -> TestResult {
        std::fs::write(&config, text)?;
        assert!(verify_seal().is_err(), "{text:?} was let in");
        assert_eq!(std::fs::read_to_string(&config)?, stands);
        Ok(())
    };
    writes("evil\n", "evil and more\n")?;
    std::fs::write(&config, "0\n")?;
    believing(&home, std::slice::from_ref(&config), &[]);
    refused("evil and more\n", "0\n")?;
    writes("0\n", "1\n")?;
    let missed = std::fs::read(note_of(&home, &config))?;
    assert_eq!(verify_seal(), Ok(()));
    assert_eq!(std::fs::read_to_string(&config)?, "1\n");
    refused("0\n", "1\n")?;
    refused("1\nevil\n", "1\n")?;
    writes("1\n", "2\n")?;
    assert_eq!(verify_seal(), Ok(()));
    refused("1\n", "2\n")?;
    // A person's own edit, there as this Yi began: what Yi wrote before it is no longer Yi's word.
    let (here, gone) = (
        config.parent().ok_or("no parent")?,
        real.with_extension("gone"),
    );
    std::fs::rename(here, &gone)?;
    assert_eq!(verify_seal(), Ok(()));
    std::fs::rename(&gone, here)?;
    std::fs::write(&config, "by hand\n")?;
    believing(&home, std::slice::from_ref(&config), &[]);
    refused("2\n", "by hand\n")?;
    for note in [&b"0\n"[..], b"", &missed] {
        writes("by hand\n", "4\n")?;
        std::fs::write(note_of(&home, &config), note)?;
        refused("4\n", "by hand\n")?;
    }
    let other = real.join("other");
    std::fs::write(&other, "by hand\n")?;
    believing(&home, std::slice::from_ref(&other), &[]);
    writes("by hand\n", "4\n")?;
    let copied = note_of(&home, &other);
    std::fs::create_dir_all(copied.parent().ok_or("no parent")?)?;
    std::fs::copy(note_of(&home, &config), copied)?;
    std::fs::write(&other, "4\n")?;
    assert!(verify_seal().is_err(), "another file's note is believed");
    let open = real.join("open");
    std::fs::write(&open, "0\n")?;
    sealed(std::slice::from_ref(&open), &[]);
    another_yi(test, &home, &open, "set", "1\n")?;
    assert!(
        verify_seal().is_err(),
        "a profile that hides no note believes one"
    );
    let new = real.join("not there yet");
    believing(&home, std::slice::from_ref(&new), &[]);
    another_yi(test, &home, &new, "set", "ref: a\n")?;
    assert_eq!(verify_seal(), Ok(()));
    assert_eq!(std::fs::read_to_string(&new)?, "ref: a\n");
    Ok(())
}

/// Dies when a Yi that saw none of three writes takes any but the last, or the last of 64 more.
#[test]
fn a_yi_that_missed_some_writes_follows_the_last_alone() -> TestResult {
    if let Some(ran) = as_another_yi() {
        return ran;
    }
    let test = "contain::a_yi_that_missed_some_writes_follows_the_last_alone";
    for (writes, followed) in [(3, true), (63, true), (64, false)] {
        let dir = Scratch::new("yi-seal-missed")?;
        let config = dir.canonicalize()?.join("config");
        std::fs::write(&config, "0")?;
        another_yi(test, &dir, &config, "count", &writes.to_string())?;
        std::fs::write(&config, "0")?;
        believing(&dir, std::slice::from_ref(&config), &[]);
        std::fs::write(&config, (writes - 1).to_string())?;
        assert!(verify_seal().is_err(), "one before the last of {writes}");
        std::fs::write(&config, writes.to_string())?;
        assert_eq!(verify_seal().is_ok(), followed, "{writes}");
    }
    Ok(())
}

fn note_of(home: &Path, path: &Path) -> PathBuf {
    let name = yi_types::draft::hash(path.as_os_str().as_encoded_bytes());
    home.join(".yi/seals").join(name).join("wrote")
}

/// Dies when the folder another Yi makes for a worktree is moved aside, whole or while git still
/// writes it; or when that name lets in one with a setting of its own, for another tree, or a link.
#[test]
fn a_worktree_another_yi_adds_stays_and_a_planted_one_goes() -> TestResult {
    let dir = Scratch::new("yi-seal-added")?;
    let (home, real) = (dir.join("home"), dir.canonicalize()?);
    let (common, trees) = (real.join(".git"), real.join("träes"));
    let worktrees = common.join("worktrees");
    std::fs::create_dir_all(worktrees.join("one"))?;
    std::fs::create_dir_all(&trees)?;
    believing(&home, &[], std::slice::from_ref(&worktrees));
    // One of that name is there, so git counts on.
    yi_tools::host_adds(&home, &common, &trees.join("one"))?;
    let made = worktrees.join("one1");
    let gitdir = format!("{}/one/.git\n", trees.display());
    std::fs::create_dir(&made)?;
    assert_eq!(verify_seal(), Ok(()), "git has only begun");
    std::fs::write(made.join("gitdir"), &gitdir)?;
    std::fs::write(made.join("commondir"), "../..\n")?;
    assert_eq!(verify_seal(), Ok(()));
    for (n, (leaf, text)) in [
        ("gitdir", "/elsewhere/.git\n"),
        ("commondir", "../../evil\n"),
        ("config.worktree", "[core]\n\tfsmonitor = ./evil\n"),
        ("hooks/pre-commit", "evil"),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("t{n}");
        yi_tools::host_adds(&home, &common, &trees.join(&name))?;
        let at = worktrees.join(&name);
        std::fs::create_dir_all(at.join(leaf).parent().ok_or("no parent")?)?;
        std::fs::write(
            at.join("gitdir"),
            format!("{}/{name}/.git\n", trees.display()),
        )?;
        std::fs::write(at.join("commondir"), "../..\n")?;
        std::fs::write(at.join(leaf), text)?;
        assert!(verify_seal().is_err(), "{leaf} was let in");
        assert!(!at.exists() && made.exists(), "{leaf}");
    }
    yi_tools::host_adds(&home, &common, &trees.join("link"))?;
    std::os::unix::fs::symlink(&made, worktrees.join("link"))?;
    assert!(verify_seal().is_err(), "a link was let in");
    Ok(())
}

fn with_len(path: &Path, len: u64) -> TestResult {
    let file = std::fs::File::create(path)?;
    Ok(file.set_len(len)?)
}

#[test]
fn a_root_at_its_byte_limit_is_saved_and_one_past_refuses_by_name() -> TestResult {
    let limit = 16u64 << 20;
    let dir = Scratch::new("yi-seal-bytes")?;
    let fits = dir.join("fits");
    with_len(&fits, limit)?;
    sealed(std::slice::from_ref(&fits), &[]);
    assert_eq!(verify_seal(), Ok(()));
    let over = dir.join("over");
    with_len(&over, limit + 1)?;
    sealed(std::slice::from_ref(&over), &[]);
    let refused = verify_seal().err().ok_or("past the limit passed")?;
    assert!(
        refused.to_string().contains("seal.root_bytes 16777216"),
        "{refused}"
    );
    Ok(())
}

#[test]
fn a_directory_at_its_file_limit_is_saved_and_one_past_refuses_by_name() -> TestResult {
    let dir = Scratch::new("yi-seal-files")?;
    let hooks = dir.join("hooks");
    std::fs::create_dir_all(&hooks)?;
    for n in 0..1_023 {
        std::fs::write(hooks.join(format!("h{n}")), "")?;
    }
    sealed(std::slice::from_ref(&hooks), &[]);
    assert_eq!(verify_seal(), Ok(()));
    let more = dir.join("more");
    std::fs::create_dir_all(&more)?;
    for n in 0..1_024 {
        std::fs::write(more.join(format!("h{n}")), "")?;
    }
    sealed(std::slice::from_ref(&more), &[]);
    let refused = verify_seal().err().ok_or("past the limit passed")?;
    assert!(
        refused.to_string().contains("seal.root_files 1024"),
        "{refused}"
    );
    Ok(())
}

#[test]
fn the_seal_counts_its_roots_to_its_limit_and_refuses_one_past() -> TestResult {
    let dir = Scratch::new("yi-seal-roots")?;
    let at = |range: std::ops::Range<usize>| -> Vec<PathBuf> {
        range.map(|n| dir.join(format!("absent{n}"))).collect()
    };
    sealed(&at(0..8_192), &[]);
    assert_eq!(verify_seal(), Ok(()));
    sealed(&at(8_192..8_193), &[]);
    let refused = verify_seal().err().ok_or("past the limit passed")?;
    assert!(refused.to_string().contains("seal.roots 8192"), "{refused}");
    Ok(())
}

/// Dies with a full list refusing every host git until a restart, though nothing on it is still there.
#[test]
fn a_list_full_of_retired_trees_is_pruned_before_it_refuses() -> TestResult {
    let dir = Scratch::new("yi-seal-full")?;
    let tree = dir.join("tree");
    std::fs::create_dir_all(&tree)?;
    let roots: Vec<PathBuf> = (0..8_193)
        .map(|n| tree.join(format!("absent{n}")))
        .collect();
    sealed(&roots, &[]);
    std::fs::rename(&tree, dir.join("retired"))?;
    assert_eq!(verify_seal(), Ok(()));
    Ok(())
}

type Ran<'a> = &'a dyn Fn(&Sandbox, &str) -> Result<bool, Box<dyn Error>>;

/// Tries, from a box around the home itself, what would plant or read a note of Yi's own writes.
pub(crate) fn notes_out_of_reach(
    home: &Path,
    ran: impl Fn(&Sandbox, &str) -> Result<bool, Box<dyn Error>>,
) -> TestResult {
    let ran: Ran<'_> = &ran;
    let sandbox = Sandbox::for_workspace(home, home, None);
    let (yi, notes) = (home.join(".yi"), home.join(".yi/seals"));
    let cd = format!("cd '{}' && ", home.display());
    assert!(
        ran(&sandbox, &format!("{cd}echo x > .yi/lanes/mine"))?,
        "no box at all"
    );
    let attacks = [
        "mkdir .yi/seals",
        "ln -s lanes .yi/seals",
        "mv .yi/lanes .yi/seals",
        "mv .yi away",
        "echo x > .yi/seals/0f3e",
        "echo x >> .yi/seals/kept",
        "mv .yi/seals .yi/lanes/seals",
        "ln .yi/seals/kept .yi/lanes/kept",
        "rm -r .yi/seals",
        "cat .yi/seals/kept",
    ];
    for there in [false, true] {
        if there {
            std::fs::create_dir(&notes)?;
            std::fs::write(notes.join("kept"), "ours")?;
        }
        let sandbox = Sandbox::for_workspace(home, home, None);
        for attack in attacks {
            assert!(
                !ran(&sandbox, &format!("{cd}{attack}"))?,
                "{attack}, there {there}"
            );
            assert_eq!((yi.is_dir(), notes.exists()), (true, there), "{attack}");
        }
        assert!(sandbox.denies_write(&notes.join("0f3e")));
    }
    assert_eq!(std::fs::read_to_string(notes.join("kept"))?, "ours");
    assert_eq!(std::fs::read_dir(&notes)?.count(), 1);
    Ok(())
}

/// Only here can a test watch the kernel refuse: a forge run sets `YI_SANDBOX_REQUIRED`, so a kernel
/// with no Landlock fails the suite where a Mac or Docker Desktop returns early.
#[cfg(target_os = "linux")]
mod kernel {
    use super::*;

    fn contained() -> Result<bool, Box<dyn Error>> {
        let exe = std::env::current_exe()?;
        let yi = exe.ancestors().nth(2).ok_or("no target dir")?.join("yi");
        yi_tools::set_wrapper(yi);
        let required = std::env::var_os("YI_SANDBOX_REQUIRED").is_some();
        match (Sandbox::available(), required) {
            (true, _) => Ok(true),
            (false, true) => Err("YI_SANDBOX_REQUIRED, and Landlock did not apply".into()),
            (false, false) => Ok(false),
        }
    }

    fn sh(sandbox: &Sandbox, script: &str) -> Result<std::process::Output, Box<dyn Error>> {
        let (program, args) = sandbox.wrap("/bin/sh", &["-c", script]);
        Ok(yi_tools::keyless_command(program).args(args).output()?)
    }

    #[test]
    fn a_write_outside_the_roots_and_a_read_of_a_store_are_refused() -> TestResult {
        if !contained()? {
            return Ok(());
        }
        let root = Scratch::new("yi-landlock")?;
        let (tree, outside, store) = (
            root.join("tree"),
            root.join("outside"),
            root.join("tree/.ssh"),
        );
        std::fs::create_dir_all(&outside)?;
        std::fs::create_dir_all(&store)?;
        std::fs::create_dir_all(tree.join("sub"))?;
        std::fs::write(store.join("id"), "PRIVATE\n")?;
        let mut sandbox = plain(vec![tree.clone()]);
        sandbox.deny_read = vec![store.clone()];
        let write = sh(
            &sandbox,
            &format!("echo x > '{}'/marker", outside.display()),
        )?;
        assert!(!write.status.success());
        assert!(!outside.join("marker").exists());
        let read = sh(&sandbox, &format!("cat '{}'/id", store.display()))?;
        assert!(
            !read.status.success(),
            "{}",
            String::from_utf8_lossy(&read.stdout)
        );
        let inside = sh(&sandbox, &format!("echo x > '{}'/sub/f", tree.display()))?;
        assert!(inside.status.success(), "{inside:?}");
        assert!(tree.join("sub/f").is_file());
        Ok(())
    }

    #[test]
    fn a_contained_process_reads_its_own_spill_through_a_link_and_no_other() -> TestResult {
        if !contained()? {
            return Ok(());
        }
        let base = Scratch::new("yi-landlock-spare")?;
        let sandbox = a_linked_store(&base)?;
        for (name, read) in [("own", true), ("other", false)] {
            let spill = base.join("yi/sessions").join(name).join("spill");
            let ran = sh(&sandbox, &format!("cat '{}'", spill.display()))?;
            assert_eq!(ran.status.success(), read, "{name}: {ran:?}");
        }
        Ok(())
    }

    /// Dies with a contained process, at work in the home itself, that writes what every Yi takes
    /// for Yi's own word on git's settings, there already or not yet, or reads it.
    #[test]
    fn no_contained_process_reaches_what_yi_notes_of_its_own_writes() -> TestResult {
        if !contained()? {
            return Ok(());
        }
        let home = Scratch::new("yi-landlock-notes")?;
        std::fs::create_dir_all(home.join(".yi/lanes"))?;
        notes_out_of_reach(&home, |sandbox, script| {
            Ok(sh(sandbox, script)?.status.success())
        })
    }

    /// `/proc` is readable whole because a rule cannot name a pid its grandchildren will have.
    /// Dies with Landlock's ptrace scope gone: the host's environment would be one `cat` away.
    #[test]
    fn a_contained_process_cannot_read_another_process_environment() -> TestResult {
        if !contained()? {
            return Ok(());
        }
        let root = Scratch::new("yi-landlock-proc")?;
        let sandbox = plain(vec![root.to_path_buf()]);
        let ours = std::process::id();
        let read = sh(&sandbox, &format!("cat /proc/{ours}/environ"))?;
        assert!(
            !read.status.success(),
            "{}",
            String::from_utf8_lossy(&read.stdout)
        );
        assert!(read.stdout.is_empty());
        let own = sh(&sandbox, "cat /proc/self/status")?;
        assert!(own.status.success());
        Ok(())
    }

    /// Dies with a scope Landlock never held: a contained shell under `docs/**` wrote beside it,
    /// into `.git`, through a link and by `mv` out of it, as the run itself shows.
    #[test]
    fn a_scoped_process_writes_only_inside_its_scope() -> TestResult {
        if !contained()? {
            return Ok(());
        }
        let root = Scratch::new("yi-landlock-scope")?;
        let tree = root.join("tree");
        for dir in ["docs", "notes", ".git"] {
            std::fs::create_dir_all(tree.join(dir))?;
        }
        std::os::unix::fs::symlink("../notes", tree.join("docs/link"))?;
        let sandbox = plain(vec![tree.clone()]).scoped(&tree, &["docs/**".to_owned()]);
        let cd = format!("cd '{}' && ", tree.display());
        for attack in [
            "touch notes/x",
            "touch .git/x",
            "touch docs/link/x",
            "touch docs/m && mv docs/m notes/m",
        ] {
            let ran = sh(&sandbox, &format!("{cd}{attack}"))?;
            assert!(!ran.status.success(), "{attack}: {ran:?}");
        }
        for landed in ["notes/x", ".git/x", "notes/m"] {
            assert!(!tree.join(landed).exists(), "{landed}");
        }
        let inside = sh(&sandbox, &format!("{cd}touch docs/inside"))?;
        assert!(inside.status.success(), "{inside:?}");
        Ok(())
    }

    #[test]
    fn a_contained_git_config_runs_nothing_on_the_host_and_goes_back() -> TestResult {
        if !contained()? {
            return Ok(());
        }
        let root = Scratch::new("yi-landlock-git")?;
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo)?;
        let run = |args: &[&str]| {
            yi_tools::keyless_command("git")
                .args(args)
                .current_dir(&repo)
                .status()
        };
        assert!(run(&["init", "-q", "-b", "main"])?.success());
        let before = std::fs::read(repo.join(".git/config"))?;
        let sandbox = Sandbox::for_workspace(&repo, &root, None);
        let script = format!(
            "cd '{}' && git config core.sshCommand ./evil",
            repo.display()
        );
        let planted = sh(&sandbox, &script)?;
        assert!(
            planted.status.success(),
            "a writable root cannot deny a file inside it: {planted:?}"
        );
        let refused = yi_tools::host_command("git", &repo)
            .err()
            .ok_or("host git ran over a planted config")?;
        assert!(refused.to_string().contains("restored"), "{refused}");
        assert_eq!(std::fs::read(repo.join(".git/config"))?, before);
        Ok(())
    }
}
