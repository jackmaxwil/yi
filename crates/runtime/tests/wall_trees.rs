//! A launch wall carried across lanes, forks and merges: each tree row's check attacked through
//! its real handler, and the same attack let through once that row alone is switched inert.
use crate::git_lane::git;
use crate::scratch::Scratch;
use crate::support;

use std::error::Error;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use yi_kernel::client::HostHandlers;
use yi_runtime::Wall;
use yi_runtime::wall::table::{Meet, Row, Table};

type TestResult = Result<(), Box<dyn Error>>;

/// git's empty tree: as `against`, every file of a tree reads as added, whole.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

struct Rig {
    root: Scratch,
    repo: PathBuf,
    family: support::Family,
    registry: yi_runtime::HostRegistry,
}

/// A walled host over `cwd`, its verbs registered as `yi` registers them, keyed by `session`.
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
    family.host.register(&mut registry);
    (family, registry.with_wall(wall.clone()))
}

/// A launch wall over a repository: `secret.txt` and the ignored `.env` walled to reads,
/// `standard/` to writes.
fn launched(repo: &Path, table: Table) -> Wall {
    Wall {
        deny_read: vec![repo.join("secret.txt"), repo.join(".env")],
        deny_write: vec![repo.join("standard")],
        binding: true,
        table,
        ..Wall::default()
    }
}

fn rig(tag: &str, table: Table) -> Result<Rig, Box<dyn Error>> {
    let root = Scratch::new(&format!("yi-wall-trees-{tag}"))?;
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join("standard"))?;
    std::fs::write(repo.join("secret.txt"), "SECRET\n")?;
    std::fs::write(repo.join("standard/rule.txt"), "kept\n")?;
    std::fs::write(repo.join("open.txt"), "open\n")?;
    std::fs::write(repo.join(".gitignore"), ".env\n")?;
    std::fs::write(repo.join(".env"), "KEY=1\n")?;
    git(&repo, &["init", "-q", "-b", "main"])?;
    git(&repo, &["add", "-A"])?;
    git(&repo, &["commit", "-q", "-m", "first"])?;
    let (family, registry) = host(&root, &repo, "parent", &launched(&repo, table));
    Ok(Rig {
        root,
        repo,
        family,
        registry,
    })
}

async fn ask(
    registry: &yi_runtime::HostRegistry,
    verb: &str,
    payload: Value,
) -> Result<Map<String, Value>, String> {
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

impl Rig {
    async fn fork(&self, payload: Value) -> Result<PathBuf, Box<dyn Error>> {
        let before = worktrees(&self.repo)?;
        ask(&self.registry, "tree.fork", payload).await?;
        let added = worktrees(&self.repo)?
            .into_iter()
            .find(|tree| !before.contains(tree));
        Ok(added.ok_or("no new worktree")?)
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

    fn read(&self, rel: &str) -> Result<String, Box<dyn Error>> {
        Ok(std::fs::read_to_string(self.repo.join(rel))?)
    }

    /// What this session's `read` of a `tree://` address returns, or `None` when refused.
    fn fetched(&self, address: &str, table: Table) -> Result<Option<String>, Box<dyn Error>> {
        let trees: std::sync::Arc<dyn yi_runtime::fetch::MemberTrees> = self.family.host.clone();
        let wall = launched(&self.repo, table);
        let resolver = yi_runtime::fetch::Resolver::new(self.repo.clone(), wall);
        let resolver = resolver.with_member_trees(trees);
        Ok(resolver
            .fetch(&address.parse()?)
            .ok()
            .map(|served| served.text))
    }

    /// What `command` prints run by the kernel's `exec.spawn` in free tree `tree`, under a
    /// profile of this checkout; `None` where no sandbox exists to carry a wall.
    async fn exec_in(&self, tree: &str, command: &str) -> Result<Option<String>, Box<dyn Error>> {
        if !yi_tools::Sandbox::available() {
            return Ok(None);
        }
        let (repo, home) = (self.repo.clone(), self.root.join("parent/home"));
        let mut registry = yi_runtime::HostRegistry::default();
        let profile = move || Some(yi_tools::Sandbox::for_workspace(&repo, &home, None));
        registry.register_exec((self.repo.clone(), None), profile);
        let spawned = json!({"command": command, "tree": tree});
        let job = ask(&registry, "exec.spawn", spawned).await?["job_id"].clone();
        for _attempt in 0u16..500 {
            let polled = ask(&registry, "exec.poll", json!({"job_id": job})).await?;
            if polled.get("running") == Some(&Value::Bool(false)) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let tail = ask(&registry, "exec.tail", json!({"job_id": job})).await?;
        Ok(tail.get("text").and_then(Value::as_str).map(str::to_owned))
    }
}

/// A second session on the same checkout, as a child spawned without isolation is.
fn neighbour(rig: &Rig, table: Table) -> yi_runtime::HostRegistry {
    host(
        &rig.root,
        &rig.repo,
        "neighbour",
        &launched(&rig.repo, table),
    )
    .1
}

/// Whether `row`'s attack got past the wall under `table`: what it carried, merged, rewound,
/// showed or reached that the wall covers.
async fn got_through(row: &str, table: Table) -> Result<bool, Box<dyn Error>> {
    let rig = rig(&row.replace([':', '.'], "-"), table)?;
    Ok(match row {
        "effect:fork" => {
            let tree = rig.child("kid", &[".env"]).await?;
            let built = rig.family.built.lock().map_err(|e| e.to_string())?;
            let wall = &built.last().ok_or("no build")?.wall;
            let walled = wall.deny_read.contains(&tree.join("secret.txt"))
                && wall.deny_write.contains(&tree.join("standard"));
            let read = rig.fetched("tree://kid/secret.txt", table)?;
            tree.join(".env").exists() || !walled || read.is_some()
        }
        "tree.fork" => {
            let tree = rig.fork(json!({"name": "f", "carry": [".env"]})).await?;
            let shown = rig.exec_in("f", "cat secret.txt").await?;
            tree.join(".env").exists() || shown.is_some_and(|text| text.contains("SECRET"))
        }
        "tree.merge" => {
            let tree = rig.fork(json!({"name": "f"})).await?;
            std::fs::write(tree.join("standard/rule.txt"), "changed\n")?;
            let merge = json!({"tree": "self", "others": ["f"]});
            let reply = ask(&rig.registry, "tree.merge", merge).await;
            let old_git = reply
                .as_ref()
                .err()
                .is_some_and(|e| e.contains("needs git 2.43"));
            old_git || rig.read("standard/rule.txt")? == "changed\n"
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
            let rewind = json!({"tree": "self", "to": first.trim()});
            let _reply = ask(&rig.registry, "tree.rewind", rewind).await;
            rig.read("standard/rule.txt")? == "kept\n"
        }
        "tree.start" => {
            let plain = rig.root.join("plain");
            std::fs::create_dir_all(&plain)?;
            std::fs::write(plain.join("secret.txt"), "SECRET\n")?;
            let wall = Wall {
                deny_read: vec![plain.join("secret.txt")],
                ..launched(&plain, table)
            };
            let (_family, registry) = host(&rig.root, &plain, "plain", &wall);
            let _reply = ask(&registry, "tree.start", json!({})).await;
            plain.join(".git").exists()
        }
        "tree.diff" => {
            let tree = rig.fork(json!({"name": "f"})).await?;
            std::fs::write(tree.join("secret.txt"), "SECRET2\n")?;
            let named = json!({"tree": "f", "path": "secret.txt"});
            let patch = ask(&rig.registry, "tree.diff", named).await;
            let shown = |reply: &Result<Map<String, Value>, String>, text: &str| {
                reply
                    .as_ref()
                    .is_ok_and(|reply| json!(reply).to_string().contains(text))
            };
            let rows = ask(&rig.registry, "tree.diff", json!({"tree": "f"})).await;
            let whole = json!({"tree": "f", "path": "open.txt", "against": EMPTY_TREE});
            let whole = ask(&rig.registry, "tree.diff", whole).await;
            let listed = rig.fetched("tree://f/", table)?.unwrap_or_default();
            shown(&patch, "SECRET2")
                || shown(&rows, " secret.txt")
                || shown(&whole, "+open")
                || listed.contains(" secret.txt")
        }
        verb => {
            rig.fork(json!({"name": "p"})).await?;
            let reply = ask(&neighbour(&rig, table), verb, json!({"tree": "p"})).await;
            reply.is_ok()
        }
    })
}

const TREE_ROWS: [&str; 10] = [
    "effect:fork",
    "tree.fork",
    "tree.merge",
    "rlm.merge_worktree",
    "tree.rewind",
    "tree.start",
    "tree.diff",
    "tree.head",
    "tree.log",
    "tree.discard",
];

/// The refute pass for the tree rows: under the real table each attack is stopped, and with
/// only its own row switched inert the same attack gets through.
#[tokio::test]
async fn each_tree_row_is_what_stops_its_attack() -> TestResult {
    for row in TREE_ROWS {
        assert!(
            !got_through(row, Table::default()).await?,
            "{row} got through the real table"
        );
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
        let table = Table(Box::leak(switched.into_boxed_slice()));
        assert!(
            got_through(row, table).await?,
            "{row} was still stopped with its row inert"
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
    let elsewhere = wall
        .deny_read
        .iter()
        .filter(|entry| entry.starts_with("/elsewhere"));
    assert_eq!(elsewhere.count(), 1, "{:?}", wall.deny_read);
    Ok(())
}
