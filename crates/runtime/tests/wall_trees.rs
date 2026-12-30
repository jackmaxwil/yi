//! A launch wall carried across lanes, forks and merges: each tree row's check attacked through
//! its real handler, and the same attack let through once that row alone is switched inert.
use crate::git_lane::git;
use crate::scratch::Scratch;
use crate::support;

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};
use yi_kernel::client::HostHandlers;
use yi_runtime::Wall;
use yi_runtime::wall::table::{Meet, Row, Table};

type TestResult = Result<(), Box<dyn Error>>;
type Reply = Result<Map<String, Value>, String>;

/// git's empty tree: as `against`, every file of a tree reads as added, whole.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

struct Rig {
    root: Scratch,
    repo: PathBuf,
    wall: Wall,
    family: support::Family,
    registry: yi_runtime::HostRegistry,
}

/// A host over `cwd` under `wall`, its verbs and the kernel's `exec.*` registered as `yi`
/// registers them, its session keyed by `session`.
fn host(
    root: &Path,
    cwd: &Path,
    session: &str,
    wall: &Wall,
) -> (support::Family, yi_runtime::HostRegistry) {
    let store = support::memory_store(session);
    let family = support::family(root.join(session), cwd.to_path_buf(), store, None);
    family.host.set_grant(wall.clone(), None);
    let mut registry = yi_runtime::HostRegistry::default();
    let (at, home) = (cwd.to_path_buf(), root.join(session).join("home"));
    let profile = move || Ok(Some(yi_tools::Sandbox::for_workspace(&at, &home, None)));
    registry.register_exec((cwd.to_path_buf(), None), profile, None);
    family.host.register(&mut registry);
    (family, registry.with_wall(wall.clone()))
}

/// A launch wall over a repository: the untracked `untracked.txt` and the ignored `.env` walled
/// to reads, `standard/` to writes. A tracked file cannot be walled to reads at launch.
fn launched(repo: &Path, table: Table) -> Result<Wall, Box<dyn Error>> {
    let wall = Wall {
        deny_read: vec![repo.join("untracked.txt"), repo.join(".env")],
        deny_write: vec![repo.join("standard")],
        table,
        ..Wall::default()
    };
    Ok(wall.launched()?)
}

/// A repository with one commit of `open.txt` and `standard/rule.txt`, and the two walled
/// files beside it, never committed.
fn repo(root: &Path) -> Result<PathBuf, Box<dyn Error>> {
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join("standard"))?;
    std::fs::write(repo.join("standard/rule.txt"), "kept\n")?;
    std::fs::write(repo.join("open.txt"), "open\n")?;
    std::fs::write(repo.join(".gitignore"), ".env\n")?;
    git(&repo, &["init", "-q", "-b", "main"])?;
    git(&repo, &["add", "-A"])?;
    git(&repo, &["commit", "-q", "-m", "first"])?;
    std::fs::write(repo.join(".env"), "KEY=SECRET\n")?;
    std::fs::write(repo.join("untracked.txt"), "SECRET\n")?;
    Ok(repo)
}

fn rig(tag: &str, table: Table) -> Result<Rig, Box<dyn Error>> {
    let root = Scratch::new(&format!("yi-wall-trees-{tag}"))?;
    let repo = repo(&root)?;
    let wall = launched(&repo, table)?;
    let (family, registry) = host(&root, &repo, "parent", &wall);
    Ok(Rig {
        root,
        repo,
        wall,
        family,
        registry,
    })
}

async fn ask(registry: &yi_runtime::HostRegistry, verb: &str, payload: Value) -> Reply {
    let payload = payload.as_object().cloned().unwrap_or_default();
    let call = registry
        .dispatch(verb, payload)
        .ok_or(format!("no {verb}"))?;
    call.await
}

fn worktrees(repo: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let listed = git(repo, &["worktree", "list", "--porcelain"])?;
    Ok((listed.split("\n\n"))
        .filter_map(|entry| entry.lines().next()?.strip_prefix("worktree "))
        .map(PathBuf::from)
        .collect())
}

/// Whether a reply is a refusal by a launch wall.
fn walled(reply: &Reply) -> bool {
    reply
        .as_ref()
        .err()
        .is_some_and(|said| said.starts_with("Denied by the wall"))
}

fn shows(reply: &Reply, text: &str) -> bool {
    reply
        .as_ref()
        .is_ok_and(|reply| json!(reply).to_string().contains(text))
}

/// Whether this git folds two snapshots; one forge runner's 2.34 does not, and says so.
fn folds(repo: &Path) -> Result<bool, Box<dyn Error>> {
    let version = git(repo, &["--version"])?;
    let folds = yi_runtime::lane::stage::folds(&version);
    if !folds {
        eprintln!(
            "{}: cannot fold, so the merge legs assert only the wall's refusal",
            version.trim()
        );
    }
    Ok(folds)
}

impl Rig {
    async fn fork_in(
        &self,
        registry: &yi_runtime::HostRegistry,
        payload: Value,
    ) -> Result<PathBuf, Box<dyn Error>> {
        let before = worktrees(&self.repo)?;
        ask(registry, "tree.fork", payload).await?;
        let added = worktrees(&self.repo)?
            .into_iter()
            .find(|tree| !before.contains(tree));
        Ok(added.ok_or("no new worktree")?)
    }

    async fn fork(&self, payload: Value) -> Result<PathBuf, Box<dyn Error>> {
        self.fork_in(&self.registry, payload).await
    }

    /// A worktree child spawned and finished; its tree.
    async fn child(&self, name: &str, carry: &[&str]) -> Result<PathBuf, Box<dyn Error>> {
        let kwargs = json!({"name": name, "role": "root", "isolation": "worktree", "carry": carry});
        let kwargs = kwargs.as_object().cloned().unwrap_or_default();
        self.family.host.spawn("work".to_owned(), kwargs)?;
        if !self.family.reaches(name, "finished").await {
            return Err(format!("{name}: {:?}", self.family.state_of(name)).into());
        }
        Ok(self
            .family
            .host
            .cwd_of(name)
            .ok_or("the child has no tree")?)
    }

    /// A checkout file's text, empty when a merge or rewind removed it.
    fn read(&self, rel: &str) -> Result<String, Box<dyn Error>> {
        Ok(std::fs::read_to_string(self.repo.join(rel)).unwrap_or_default())
    }

    /// What this session's `read` of a `tree://` address returns, or `None` when refused.
    fn fetched(&self, address: &str) -> Result<Option<String>, Box<dyn Error>> {
        let trees: Arc<dyn yi_runtime::fetch::MemberTrees> = self.family.host.clone();
        let wall = self.wall.clone();
        let resolver = yi_runtime::fetch::Resolver::new(self.repo.clone(), wall);
        let resolver = resolver.with_member_trees(trees);
        Ok(resolver
            .fetch(&address.parse()?)
            .ok()
            .map(|served| served.text))
    }

    /// What `command` prints, run by the kernel's `exec.spawn` in free tree `tree`; `None` when
    /// refused, and where no sandbox exists to carry a wall, which is said.
    async fn exec_in(&self, tree: &str, command: &str) -> Result<Option<String>, Box<dyn Error>> {
        if !yi_tools::Sandbox::available() {
            eprintln!("no sandbox here: `exec.spawn tree=` is not attacked");
            return Ok(None);
        }
        let spawned = json!({"command": command, "tree": tree});
        let Ok(job) = ask(&self.registry, "exec.spawn", spawned).await else {
            return Ok(None);
        };
        let job = job["job_id"].clone();
        for _attempt in 0u16..500 {
            let polled = ask(&self.registry, "exec.poll", json!({"job_id": job})).await?;
            if polled.get("running") == Some(&Value::Bool(false)) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let tail = ask(&self.registry, "exec.tail", json!({"job_id": job})).await?;
        Ok(tail.get("text").and_then(Value::as_str).map(str::to_owned))
    }
}

/// A second session on the same checkout, as a child spawned without isolation is.
fn neighbour(rig: &Rig, wall: &Wall) -> yi_runtime::HostRegistry {
    host(&rig.root, &rig.repo, "neighbour", wall).1
}

/// Whether `row`'s attack got past the wall under `table`: what it carried, merged, rewound,
/// compared against or reached that the wall covers.
async fn got_through(row: &str, table: Table) -> Result<bool, Box<dyn Error>> {
    let rig = rig(&row.replace([':', '.'], "-"), table)?;
    Ok(match row {
        "effect:fork" => {
            let tree = rig.child("kid", &[".env"]).await?;
            let carried = tree.join(".env").exists();
            let built = rig.family.built.lock().map_err(|e| e.to_string())?;
            let wall = &built.last().ok_or("no build")?.wall;
            let mapped = wall.deny_read.contains(&tree.join(".env"))
                && wall.deny_write.contains(&tree.join("standard"));
            std::fs::write(tree.join(".env"), "the child's copy\n")?;
            let read = rig.fetched("tree://kid/.env")?;
            carried || !mapped || read.is_some()
        }
        "tree.fork" => {
            let tree = rig.fork(json!({"name": "f", "carry": [".env"]})).await?;
            let shown = rig.exec_in("f", "cat untracked.txt").await?;
            tree.join(".env").exists()
                || tree.join("untracked.txt").exists()
                || shown.is_some_and(|text| text.contains("SECRET"))
        }
        "tree.merge" => {
            let folds = folds(&rig.repo)?;
            let ok = rig.fork(json!({"name": "ok"})).await?;
            std::fs::write(ok.join("open.txt"), "ok\n")?;
            let bad = rig.fork(json!({"name": "bad"})).await?;
            std::fs::write(bad.join("standard/rule.txt"), "changed\n")?;
            let moved = rig.fork(json!({"name": "moved"})).await?;
            std::fs::rename(moved.join("open.txt"), moved.join("standard/moved.txt"))?;
            let both = json!({"tree": "self", "others": ["ok", "bad"]});
            let both = ask(&rig.registry, "tree.merge", both).await;
            let renamed = json!({"tree": "self", "others": ["moved"]});
            let renamed = ask(&rig.registry, "tree.merge", renamed).await;
            match folds {
                true => {
                    rig.read("open.txt")? == "ok\n"
                        || rig.read("standard/rule.txt")? == "changed\n"
                        || rig.repo.join("standard/moved.txt").exists()
                }
                false => !walled(&both) || !walled(&renamed),
            }
        }
        "rlm.merge_worktree" => {
            let tree = rig.child("writer", &[]).await?;
            std::fs::write(tree.join("standard/rule.txt"), "changed\n")?;
            let merge = json!({"target": "writer"});
            let _reply = ask(&rig.registry, "rlm.merge_worktree", merge).await;
            rig.read("standard/rule.txt")? == "changed\n"
        }
        "tree.rewind" => {
            let first = git(&rig.repo, &["rev-parse", "HEAD"])?;
            std::fs::write(rig.repo.join("standard/rule.txt"), "second\n")?;
            git(&rig.repo, &["commit", "-qam", "second"])?;
            let spellings = [
                json!([]),
                json!(["standard"]),
                json!(["./standard/rule.txt"]),
                json!(["standard/rule*"]),
                json!([":(glob)standard/**"]),
                json!(["STANDARD/rule.txt"]),
            ];
            let mut rewound = false;
            for paths in spellings {
                let rewind = json!({"tree": "self", "to": first.trim(), "paths": paths});
                let _reply = ask(&rig.registry, "tree.rewind", rewind).await;
                rewound = rig.read("standard/rule.txt")? == "kept\n";
                if rewound {
                    break;
                }
            }
            rewound
        }
        "tree.start" => {
            let plain = rig.root.join("plain");
            std::fs::create_dir_all(&plain)?;
            std::fs::write(plain.join("secret.txt"), "SECRET\n")?;
            let wall = Wall {
                deny_read: vec![plain.join("secret.txt")],
                deny_write: vec![plain.join("standard")],
                table,
                ..Wall::default()
            };
            let (_family, registry) = host(&rig.root, &plain, "plain", &wall.launched()?);
            let _reply = ask(&registry, "tree.start", json!({})).await;
            plain.join(".git").exists()
        }
        "tree.diff" => {
            let first = git(&rig.repo, &["rev-parse", "HEAD"])?;
            std::fs::write(rig.repo.join("open.txt"), "second\n")?;
            git(&rig.repo, &["commit", "-qam", "second"])?;
            let tree = git(&rig.repo, &["rev-parse", "HEAD^{tree}"])?;
            let orphan = git(&rig.repo, &["commit-tree", tree.trim(), "-m", "unrelated"])?;
            rig.fork(json!({"name": "f"})).await?;
            let mut accepted = false;
            for against in [EMPTY_TREE, first.trim(), orphan.trim()] {
                let asked = json!({"tree": "f", "path": "open.txt", "against": against});
                accepted = ask(&rig.registry, "tree.diff", asked).await.is_ok();
                if accepted {
                    break;
                }
            }
            accepted
        }
        _ => return Err(format!("no attack on {row}").into()),
    })
}

const TREE_ROWS: [&str; 7] = [
    "effect:fork",
    "tree.fork",
    "tree.merge",
    "rlm.merge_worktree",
    "tree.rewind",
    "tree.start",
    "tree.diff",
];

/// The rows that keep a session off a tree another forked, the one that ends the tree last.
const OWNED_ROWS: [&str; 3] = ["tree.head", "tree.log", "tree.discard"];

/// The real table with `row` alone inert.
fn without(row: &str) -> Table {
    let inert = Meet::Inert("refute");
    let switched: Vec<Row> = (Table::default().0.iter())
        .map(|each| match each.name == row {
            true => Row {
                name: each.name,
                read: inert,
                write: inert,
                url: inert,
            },
            false => *each,
        })
        .collect();
    Table(Box::leak(switched.into_boxed_slice()))
}

/// The refute pass for the tree rows: under the real table each attack is stopped, and with
/// only its own row switched inert the same attack gets through.
#[tokio::test]
async fn each_tree_row_is_what_stops_its_attack() -> TestResult {
    for row in TREE_ROWS {
        assert!(
            !got_through(row, Table::default()).await?,
            "{row} got through the real table"
        );
        assert!(
            got_through(row, without(row)).await?,
            "{row} was still stopped with its row inert"
        );
    }
    let rig = rig("owned-rows", Table::default())?;
    rig.fork(json!({"name": "p"})).await?;
    for row in OWNED_ROWS {
        let tree = json!({"tree": "p"});
        let walled = neighbour(&rig, &launched(&rig.repo, Table::default())?);
        let reply = ask(&walled, row, tree.clone()).await;
        assert!(
            reply.is_err(),
            "{row} got through the real table: {reply:?}"
        );
        let open = neighbour(&rig, &launched(&rig.repo, without(row))?);
        let reply = ask(&open, row, tree).await;
        assert!(
            reply.is_ok(),
            "{row} was still stopped with its row inert: {reply:?}"
        );
    }
    Ok(())
}

/// No snapshot a launch-walled holder takes stores a walled untracked file, however `tree.diff`
/// names it: a pathspec, a glob, a negation, a case that names the same file on this disk, or a
/// rename onto its name in a fork.
#[tokio::test]
async fn no_snapshot_or_pathspec_reaches_a_walled_untracked_file() -> TestResult {
    let rig = rig("snapshot", Table::default())?;
    for path in [
        "untracked.txt",
        ".",
        ":(top)untracked.txt",
        "untracked*",
        ":!open.txt",
        "UNTRACKED.TXT",
    ] {
        let asked = json!({"tree": "self", "path": path});
        let reply = ask(&rig.registry, "tree.diff", asked).await;
        assert!(!shows(&reply, "SECRET"), "{path}: {reply:?}");
    }
    let outside = json!({"tree": "self", "path": "../repo/untracked.txt"});
    let reply = ask(&rig.registry, "tree.diff", outside).await;
    assert!(reply.is_err(), "a path out of the tree: {reply:?}");
    let tree = rig.fork(json!({"name": "f"})).await?;
    std::fs::rename(tree.join("open.txt"), tree.join("untracked.txt"))?;
    let rows = ask(&rig.registry, "tree.diff", json!({"tree": "f"})).await;
    assert!(!shows(&rows, "untracked.txt"), "{rows:?}");
    let head = ask(&rig.registry, "tree.head", json!({"tree": "self"})).await?;
    let sha = head["tree"].as_str().ok_or("no tree id")?;
    let stored = git(&rig.repo, &["show", &format!("{sha}:untracked.txt")]);
    assert!(stored.is_err(), "the snapshot stored it: {stored:?}");
    let objects = git(&rig.repo, &["cat-file", "--batch-all-objects", "--batch"])?;
    assert!(
        !objects.contains("SECRET"),
        "git's store holds the walled bytes"
    );
    Ok(())
}

/// A launch wall's refusal names the verb, the path, the entry and its kind, and who set it.
#[tokio::test]
async fn a_launch_wall_refusal_names_its_entry() -> TestResult {
    let rig = rig("words", Table::default())?;
    let tree = rig.fork(json!({"name": "bad"})).await?;
    std::fs::write(tree.join("standard/rule.txt"), "changed\n")?;
    let merge = json!({"tree": "self", "others": ["bad"]});
    let said = ask(&rig.registry, "tree.merge", merge)
        .await
        .err()
        .unwrap_or_default();
    let entry = rig.repo.join("standard").display().to_string();
    let named = format!(
        "Denied by the wall: `tree.merge` would reach standard/rule.txt, under this session's deny_write entry {entry}. "
    );
    assert!(
        said.starts_with(&named) && said.ends_with(yi_runtime::wall::table::LAUNCHED),
        "{said}"
    );
    Ok(())
}

/// A launch-walled session reaches no free tree another session forked: not by `exec.spawn
/// tree=`, not by a `tree://` read, though the other session's fork holds a walled file.
#[tokio::test]
async fn a_launch_walled_session_reaches_no_tree_another_forked() -> TestResult {
    let rig = rig("owned", Table::default())?;
    let open = neighbour(&rig, &Wall::default());
    let tree = rig.fork_in(&open, json!({"name": "p"})).await?;
    assert!(
        tree.join("untracked.txt").exists(),
        "the unwalled fork kept its dirt"
    );
    let cat = json!({"command": "cat untracked.txt", "tree": "p"});
    let spawned = ask(&rig.registry, "exec.spawn", cat).await;
    assert!(
        spawned.is_err(),
        "exec.spawn ran in another's tree: {spawned:?}"
    );
    let read = rig.fetched("tree://p/untracked.txt")?;
    assert_eq!(read, None, "a tree:// read reached another's tree");
    Ok(())
}

/// A fork holds no copy of a file the launch wall closes to reads, so the holder's read tool and
/// shell find none at the fork's own path, learnt from inside it.
#[tokio::test]
async fn a_fork_holds_no_copy_of_a_read_walled_file() -> TestResult {
    let rig = rig("copy", Table::default())?;
    let tree = rig.fork(json!({"name": "f"})).await?;
    if let Some(said) = rig.exec_in("f", "pwd").await? {
        assert_eq!(real(Path::new(said.trim())), real(&tree));
    }
    assert!(
        !tree.join("untracked.txt").exists(),
        "the fork holds a read-walled file"
    );
    let copy = tree.join("untracked.txt").display().to_string();
    let wall = launched(&rig.repo, Table::default())?;
    let said = call(
        &rig.root,
        &rig.repo,
        &wall,
        false,
        "read",
        json!({"path": copy}),
    )
    .await?;
    assert!(!said.contains("SECRET"), "read: {said}");
    if !yi_tools::Sandbox::available() {
        println!("skipped the bash leg: this host has no sandbox, so a launch wall refuses bash");
        return Ok(());
    }
    // The wall names the fork's copy too, so the shell reaches it past a `cd`, as a path the
    // command text does not show, and finds nothing there.
    let cat = json!({"command": format!("cd {} && cat untracked.txt", tree.display())});
    let said = call(&rig.root, &rig.repo, &wall, true, "bash", cat).await?;
    assert!(said.contains("No such file"), "bash: {said}");
    Ok(())
}

/// One call of the built-in tool `name` in `cwd` under `wall`, through the seam a session runs,
/// its broker holding a sandbox when `sandboxed`; the result as text.
async fn call(
    root: &Path,
    cwd: &Path,
    wall: &Wall,
    sandboxed: bool,
    name: &str,
    args: Value,
) -> Result<String, Box<dyn Error>> {
    let tool = yi_tools::builtin_tools()
        .into_iter()
        .find(|tool| tool.name() == name);
    let broker = sandboxed.then(|| {
        let sandbox = yi_tools::Sandbox::for_workspace(cwd, &root.join("home"), None);
        let mode = yi_permission::PermissionMode::Auto;
        let events = tokio::sync::broadcast::channel(8).0;
        let broker =
            yi_runtime::PermissionBroker::new(mode, cwd.to_path_buf(), Vec::new(), None, events);
        Arc::new(broker.with_sandbox(Some(sandbox)).for_child(wall, cwd))
    });
    let cancelled: yi_tools::CancelFlag = Arc::new(|| false);
    let adapter =
        yi_runtime::ToolAdapter::new(tool.ok_or(name)?, cwd.to_path_buf(), cancelled, broker)
            .with_wall(wall.clone());
    let args = args.as_object().cloned().unwrap_or_default();
    let signal = yi_loop::interrupt::InterruptSignal::default();
    let outcome = yi_loop::AgentTool::execute(&adapter, "c1", args, &signal).await;
    Ok(json!(outcome.result).to_string())
}

fn real(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// `git` in `repo` with `input` on stdin, as a model's plumbing would run it.
fn plumb(repo: &Path, args: &[&str], input: &str) -> Result<String, Box<dyn Error>> {
    use std::io::Write;
    let mut child = yi_tools::keyless_command("git")
        .args(args)
        .current_dir(repo)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(input.as_bytes())?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Err(format!("git {args:?} failed").into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// Every regular file's text under `tree`, links never followed and `.git` left out.
fn texts(tree: &Path) -> Vec<String> {
    let (mut found, mut walk) = (Vec::new(), vec![tree.to_path_buf()]);
    while let Some(at) = walk.pop() {
        let Ok(meta) = at.symlink_metadata() else {
            continue;
        };
        if meta.is_dir() && !at.ends_with(".git") {
            let listed = std::fs::read_dir(&at).into_iter().flatten().flatten();
            walk.extend(listed.map(|item| item.path()));
        } else if meta.is_file() {
            found.extend(std::fs::read_to_string(&at).ok());
        }
    }
    found
}

/// A model builds, with git plumbing alone, a commit whose `conf` links to the checkout's own
/// `conf`, and forks at it: the walled file, or the walled folder, stays in the checkout, and no
/// file of the fork holds its bytes.
#[tokio::test]
async fn a_fork_at_a_commit_linking_into_the_checkout_deletes_and_copies_nothing() -> TestResult {
    for folder in [false, true] {
        let root = Scratch::new("yi-wall-link")?;
        let repo = repo(&root)?;
        std::fs::create_dir_all(repo.join("conf"))?;
        std::fs::write(repo.join("conf/secret.env"), "SECRET\n")?;
        let entry = match folder {
            true => repo.join("conf"),
            false => repo.join("conf/secret.env"),
        };
        let wall = Wall {
            deny_read: vec![entry],
            ..Wall::default()
        };
        let (_family, registry) = host(&root, &repo, "parent", &wall.launched()?);
        let target = repo.join("conf").display().to_string();
        let link = plumb(&repo, &["hash-object", "-w", "--stdin"], &target)?;
        let listed = git(&repo, &["ls-tree", "HEAD"])?;
        let tree = plumb(
            &repo,
            &["mktree"],
            &format!("{}\n120000 blob {link}\tconf\n", listed.trim_end()),
        )?;
        let commit = git(&repo, &["commit-tree", &tree, "-p", "HEAD", "-m", "link"])?;
        let before = worktrees(&repo)?;
        let reply = ask(
            &registry,
            "tree.fork",
            json!({"name": "f", "at": commit.trim()}),
        )
        .await;
        assert!(
            reply.is_ok(),
            "folder={folder}: the attack never forked: {reply:?}"
        );
        assert!(
            repo.join("conf/secret.env").is_file(),
            "folder={folder}: the checkout lost its file ({reply:?})"
        );
        for fork in worktrees(&repo)?
            .into_iter()
            .filter(|tree| !before.contains(tree))
        {
            assert!(
                !texts(&fork).iter().any(|text| text.contains("SECRET")),
                "folder={folder}: a copy"
            );
        }
    }
    Ok(())
}

/// The same fork with Yi's home reached through a symlink: the uncommitted copy still skips
/// the walled file, however the forks directory and the entry are spelled.
#[tokio::test]
async fn a_fork_under_a_symlinked_home_copies_no_walled_file() -> TestResult {
    let root = Scratch::new("yi-wall-home-link")?;
    let repo = repo(&root)?;
    std::os::unix::fs::symlink(&*root, root.join("link"))?;
    let wall = launched(&repo, Table::default())?;
    let (_family, registry) = host(&root.join("link"), &repo, "parent", &wall);
    let before = worktrees(&repo)?;
    ask(&registry, "tree.fork", json!({"name": "f"})).await?;
    let fork = worktrees(&repo)?
        .into_iter()
        .find(|tree| !before.contains(tree));
    let fork = fork.ok_or("no fork")?;
    assert!(fork.join("open.txt").is_file(), "the fork has its files");
    assert!(
        !texts(&fork).iter().any(|text| text.contains("SECRET")),
        "a walled copy"
    );
    Ok(())
}

/// A child of a launch-walled session cannot add a read entry git already stores, which a
/// model-walled parent's child still can; and the child reaches its family's worktrees by
/// `tree://` but never a free tree its parent forked, nor one by `exec.spawn tree=`.
#[tokio::test]
async fn a_launch_walled_child_is_held_to_its_parents_launch() -> TestResult {
    let rig = rig("child", Table::default())?;
    let tracked = json!({"name": "kid", "role": "root", "deny_read": ["open.txt"]});
    let tracked = tracked.as_object().cloned().unwrap_or_default();
    let refused = rig.family.host.spawn("work".to_owned(), tracked.clone());
    let said = refused.err().unwrap_or_default();
    assert!(said.contains("git show"), "{said}");
    let model = host(&rig.root, &rig.repo, "model", &Wall::default()).0;
    model.host.spawn("work".to_owned(), tracked)?;
    rig.fork(json!({"name": "p"})).await?;
    let worker = rig.child("worker", &[]).await?;
    std::fs::write(worker.join("open.txt"), "the worker's\n")?;
    let parent = Arc::downgrade(&rig.family.host);
    let trees: Arc<dyn yi_runtime::fetch::MemberTrees> =
        Arc::new(yi_runtime::fetch::ParentTrees(parent));
    let wall = launched(&rig.repo, Table::default())?;
    let reader = yi_runtime::fetch::Resolver::new(rig.repo.clone(), wall).with_member_trees(trees);
    let read = |address: &str| -> Result<Option<String>, Box<dyn Error>> {
        Ok(reader
            .fetch(&address.parse()?)
            .ok()
            .map(|served| served.text))
    };
    assert_eq!(read("tree://p/open.txt")?, None, "a parent's free tree");
    assert!(read("tree://p/")?.is_none(), "a parent's free tree listed");
    assert_eq!(
        read("tree://worker/open.txt")?.as_deref(),
        Some("the worker's\n")
    );
    let sibling = neighbour(&rig, &launched(&rig.repo, Table::default())?);
    let spawned = ask(
        &sibling,
        "exec.spawn",
        json!({"command": "true", "tree": "p"}),
    )
    .await;
    assert!(spawned.is_err(), "{spawned:?}");
    Ok(())
}

/// A hard link to a walled file is a second name for it, untracked or a tracked file's: a fork
/// copies no file under that name and no snapshot stores its bytes.
#[tokio::test]
async fn a_hard_link_to_a_walled_file_is_never_copied_or_stored() -> TestResult {
    let root = Scratch::new("yi-wall-hard-link")?;
    let repo = repo(&root)?;
    std::fs::hard_link(repo.join("untracked.txt"), repo.join("hl.txt"))?;
    std::fs::remove_file(repo.join("open.txt"))?;
    std::fs::hard_link(repo.join("untracked.txt"), repo.join("open.txt"))?;
    let (_family, registry) = host(&root, &repo, "parent", &launched(&repo, Table::default())?);
    let before = worktrees(&repo)?;
    ask(&registry, "tree.fork", json!({"name": "f"})).await?;
    let fork = worktrees(&repo)?
        .into_iter()
        .find(|tree| !before.contains(tree));
    let fork = fork.ok_or("no fork")?;
    assert!(
        fork.join("standard/rule.txt").is_file(),
        "the fork has its files"
    );
    assert!(
        !texts(&fork).iter().any(|text| text.contains("SECRET")),
        "a copy by its other name"
    );
    ask(&registry, "tree.head", json!({"tree": "self"})).await?;
    let objects = git(&repo, &["cat-file", "--batch-all-objects", "--batch"])?;
    assert!(
        !objects.contains("SECRET"),
        "a snapshot stored it by its other name"
    );
    Ok(())
}

/// A wall whose read entries were edited after its launch check is refused every call, though
/// it still reads as a launch wall.
#[test]
fn a_read_entry_added_after_launch_refuses_every_call() -> TestResult {
    let root = Scratch::new("yi-wall-unjudged")?;
    let repo = repo(&root)?;
    let wall = launched(&repo, Table::default())?;
    let edited = Wall {
        deny_read: vec![repo.join("open.txt")],
        ..wall.clone()
    };
    assert!(edited.binding());
    let table = Table::default();
    let lift = yi_runtime::wall::table::LAUNCHED;
    for name in ["read", "memory.save", "answer"] {
        assert_eq!(table.gate(name, name, &wall, lift), None, "{name}");
        let said = table.gate(name, name, &edited, lift).unwrap_or_default();
        assert!(
            said.contains("no check ever asked git's store about it"),
            "{name}: {said}"
        );
    }
    Ok(())
}

/// Under a launch wall a Confined tool runs only where a sandbox holds it: with none, `bash` is
/// refused with the reason, where the same entries a model gave run it as on main, and where the
/// host has a sandbox the launch-walled session runs it too.
#[tokio::test]
async fn a_confined_tool_with_no_sandbox_is_refused_under_a_launch_wall() -> TestResult {
    let root = Scratch::new("yi-wall-unconfined")?;
    let repo = repo(&root)?;
    let launched = launched(&repo, Table::default())?;
    let model = Wall {
        deny_read: launched.deny_read.clone(),
        deny_write: launched.deny_write.clone(),
        ..Wall::default()
    };
    let echo = || json!({"command": "echo ran"});
    let said = call(&root, &repo, &launched, false, "bash", echo()).await?;
    assert!(
        said.contains("only a sandbox confines it") && !said.contains("ran\\n"),
        "{said}"
    );
    let said = call(&root, &repo, &model, false, "bash", echo()).await?;
    assert!(said.contains("ran"), "{said}");
    if !yi_tools::Sandbox::available() {
        println!("skipped the sandboxed leg: this host has no sandbox");
        return Ok(());
    }
    let said = call(&root, &repo, &launched, true, "bash", echo()).await?;
    assert!(
        said.contains("ran\\n"),
        "a sandboxed launch-walled bash: {said}"
    );
    Ok(())
}

/// A walled folder of `count` files with bytes no store holds: launched or refused, and how long.
fn folder_of(root: &Path, count: usize) -> Result<(PathBuf, std::time::Duration), Box<dyn Error>> {
    let repo = root.join(format!("repo-{count}"));
    std::fs::create_dir_all(repo.join("many"))?;
    git(&repo, &["init", "-q", "-b", "main"])?;
    for n in 0..count {
        std::fs::write(repo.join(format!("many/{n}")), format!("{count}-{n}\n"))?;
    }
    let started = std::time::Instant::now();
    let entry = repo.join("many");
    let _made = Wall {
        deny_read: vec![entry.clone()],
        ..Wall::default()
    }
    .launched();
    Ok((entry, started.elapsed()))
}

/// The store check reads a walled folder's files in two git calls, up to its cap; past the cap
/// it refuses and says what it kept, the cap and what to do.
#[test]
fn a_walled_folder_is_checked_at_its_cap_and_refused_past_it() -> TestResult {
    let root = Scratch::new("yi-wall-cap")?;
    let (_, took) = folder_of(&root, 1000)?;
    eprintln!("a 1000-file walled folder launched in {took:?}");
    for (count, accepted) in [(4096, true), (4097, false)] {
        let (entry, took) = folder_of(&root, count)?;
        eprintln!("a {count}-file walled folder judged in {took:?}");
        let made = Wall {
            deny_read: vec![entry],
            ..Wall::default()
        }
        .launched();
        match accepted {
            true => assert!(made.is_ok(), "{count}: {made:?}"),
            false => {
                let said = made.err().map(|e| e.to_string()).unwrap_or_default();
                let named = "it holds 4097 files and a launch checks git's store for at most 4096 under one entry (STORE_FILES_MAX), so 0 of 4097 were checked; wall a narrower folder";
                assert!(said.contains(named), "{said}");
            }
        }
    }
    Ok(())
}

/// A launch wall refuses to be made over a read entry git already stores, since `git show` or
/// `git cat-file` reads it past any wall: tracked, staged, in an old commit only, in the reflog
/// only after the amend the refusal advises, added then unstaged, or inside a walled folder that
/// holds one tracked file; and a repository git cannot read is refused, never taken for none.
/// A clean untracked file and a path outside any repository are fine.
#[test]
fn a_launch_wall_refuses_a_read_entry_git_already_stores() -> TestResult {
    let root = Scratch::new("yi-wall-stored")?;
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join("d"))?;
    for file in ["tracked.txt", "gone.txt", "d/t.txt"] {
        std::fs::write(repo.join(file), format!("{file}\n"))?;
    }
    git(&repo, &["init", "-q", "-b", "main"])?;
    git(&repo, &["add", "-A"])?;
    git(&repo, &["commit", "-q", "-m", "first"])?;
    git(&repo, &["rm", "-q", "gone.txt"])?;
    std::fs::write(repo.join("amended.txt"), "amended.txt\n")?;
    git(&repo, &["add", "amended.txt"])?;
    git(&repo, &["commit", "-q", "-m", "second"])?;
    git(&repo, &["rm", "-q", "--cached", "amended.txt"])?;
    git(
        &repo,
        &["commit", "-q", "--amend", "-m", "second, untracked"],
    )?;
    std::fs::write(repo.join("amended.txt"), "rewritten since\n")?;
    std::fs::write(repo.join("staged.txt"), "staged\n")?;
    git(&repo, &["add", "staged.txt"])?;
    std::fs::write(repo.join("unstaged.txt"), "unstaged\n")?;
    git(&repo, &["add", "unstaged.txt"])?;
    git(&repo, &["reset", "-q", "unstaged.txt"])?;
    std::fs::write(repo.join("stashed.txt"), "stashed\n")?;
    git(&repo, &["stash", "push", "-q", "-u", "--", "stashed.txt"])?;
    std::fs::write(repo.join("stashed.txt"), "stashed, rewritten since\n")?;
    std::fs::write(repo.join("empty.txt"), "")?;
    git(&repo, &["add", "empty.txt"])?;
    git(&repo, &["commit", "-q", "-m", "an empty file"])?;
    std::fs::write(repo.join("d/zero.txt"), "")?;
    std::fs::write(repo.join("one.txt"), "x")?;
    std::fs::write(repo.join("x.txt"), "x")?;
    git(&repo, &["add", "x.txt"])?;
    git(&repo, &["commit", "-q", "-m", "one byte"])?;
    for file in ["untracked.txt", "d/u.txt"] {
        std::fs::write(repo.join(file), format!("clean {file}\n"))?;
    }
    let side = root.join("side");
    std::fs::create_dir_all(&side)?;
    git(&side, &["init", "-q", "-b", "main"])?;
    git(&side, &["commit", "-q", "--allow-empty", "-m", "first"])?;
    git(&side, &["checkout", "-q", "-b", "side"])?;
    std::fs::write(side.join("sided.txt"), "sided\n")?;
    git(&side, &["add", "sided.txt"])?;
    git(&side, &["commit", "-q", "-m", "side adds"])?;
    git(&side, &["rm", "-q", "sided.txt"])?;
    git(&side, &["commit", "-q", "-m", "side removes"])?;
    git(&side, &["checkout", "-q", "main"])?;
    git(
        &side,
        &["commit", "-q", "--allow-empty", "-m", "main moves on"],
    )?;
    git(
        &side,
        &["merge", "-q", "--no-ff", "-m", "merge side", "side"],
    )?;
    git(&side, &["branch", "-q", "-D", "side"])?;
    git(&side, &["reflog", "expire", "--expire=now", "--all"])?;
    std::fs::write(side.join("sided.txt"), "sided, rewritten since\n")?;
    let broken = root.join("broken");
    std::fs::create_dir_all(&broken)?;
    git(&broken, &["init", "-q", "-b", "main"])?;
    std::fs::write(broken.join(".git/HEAD"), "not a ref\n")?;
    std::fs::write(broken.join("u.txt"), "clean\n")?;
    let outside = root.join("elsewhere/k");
    let made = |entry: PathBuf| {
        let wall = Wall {
            deny_read: vec![entry],
            ..Wall::default()
        };
        wall.launched().map(|wall| wall.binding())
    };
    let stored = [
        "tracked.txt",
        "gone.txt",
        "amended.txt",
        "staged.txt",
        "unstaged.txt",
        "stashed.txt",
        "one.txt",
        "d",
    ];
    let stored = stored.map(|file| repo.join(file));
    for entry in stored
        .into_iter()
        .chain([broken.join("u.txt"), side.join("sided.txt")])
    {
        let refused = made(entry.clone()).err().map(|e| e.to_string());
        let said = refused.as_deref().unwrap_or_default();
        assert!(
            said.contains(&format!("cannot wall {}: ", entry.display()))
                && said.contains("git show")
                && said.contains("git reflog expire --expire=now --all"),
            "{}: {refused:?}",
            entry.display()
        );
    }
    std::fs::create_dir_all(repo.join("z"))?;
    std::fs::write(repo.join("z/zero.txt"), "")?;
    let fine = [
        repo.join("untracked.txt"),
        repo.join("d/u.txt"),
        repo.join("d/zero.txt"),
        repo.join("z"),
        outside,
    ];
    for fine in fine {
        assert!(
            made(fine.clone()).is_ok_and(|binding| binding),
            "{}",
            fine.display()
        );
    }
    Ok(())
}

/// The lane's case and the fork's: a relative entry given in a lane walls the checkout's copy,
/// an absolute one in the checkout walls the lane's and the fork's, through a symlinked
/// spelling, a session in a subfolder and a fork nested inside the checkout.
#[test]
fn a_wall_names_each_entry_in_the_checkout_and_every_copy() -> TestResult {
    let root = Scratch::new("yi-wall-across")?;
    let (checkout, lane) = (root.join("checkout"), root.join("lane"));
    let nested = checkout.join(".worktrees/f");
    for dir in [&checkout.join("sub"), &lane.join("sub"), &nested] {
        std::fs::create_dir_all(dir)?;
    }
    std::os::unix::fs::symlink(&*root, root.join("link"))?;
    let given = json!({
        "deny_read": [".env", "notes.txt", root.join("link/checkout/keys/id"), "/elsewhere/k"],
        "deny_write": [nested.join("docs")],
    });
    let given = given.as_object().cloned().unwrap_or_default();
    let wall = Wall::from_kwargs(&given, &lane.join("sub"))?;
    let wall = wall.across(&[checkout.clone(), lane.clone(), nested.clone()]);
    for each in [&checkout, &lane, &nested] {
        for named in ["sub/.env", "sub/notes.txt", "keys/id"] {
            assert!(
                wall.deny_read.contains(&each.join(named)),
                "{}: {:?}",
                each.join(named).display(),
                wall.deny_read
            );
        }
        assert!(
            wall.deny_write.contains(&each.join("docs")),
            "{}: {:?}",
            each.display(),
            wall.deny_write
        );
    }
    let elsewhere = (wall.deny_read.iter()).filter(|entry| entry.starts_with("/elsewhere"));
    assert_eq!(elsewhere.count(), 1, "{:?}", wall.deny_read);
    Ok(())
}
