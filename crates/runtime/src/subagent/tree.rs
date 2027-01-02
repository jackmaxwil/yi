//! The kernel's filesystem noun: `tree.*` requests over a name a kernel gives, which only ever keys
//! the table. A kernel is a contained process, so every payload here is peer data.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use super::SubagentHost;
use crate::lane::fork::{Carry, ChildTree};
use crate::lane::warm::{self, Asked, Verdict};
use crate::lane::{Pool, Sha, tree as ops};
use crate::lease::off_executor;
use crate::wall::Wall;
use yi_types::plan::op::Choice;

const ROWS_SHOWN: usize = 8;
const LOG_DEFAULT: u64 = 20;
const LOG_MAX: u64 = 256;
const PATCH_CAP: usize = 16 << 10;
const NAME_MAX: usize = 64;
const CHECK_WAIT_DEFAULT: Duration = Duration::from_secs(30);
const CHECK_WAIT_MAX: Duration = Duration::from_secs(590);
const SELF: &str = "self";
const NO_GATE: &str = "no gate is configured: `t.check()` with no command runs check.gate from the config, and it is unset; set it to this project's check command, or pass t.check(cmd)";

type Reply = Result<Map<String, Value>, String>;
type Strict<'a> = Option<&'a Wall>;

/// A launch wall's `deny_read` and `deny_write` entries mapped into one free tree.
pub(crate) type Walled = (Vec<PathBuf>, Vec<PathBuf>);

/// A free tree, the session that forked it and its wall's copy, by checkout and name.
type Free = HashMap<(PathBuf, String), (ChildTree, Option<String>, Walled)>;

/// Trees no child holds yet, by owning session's checkout and name.
fn free() -> &'static Mutex<Free> {
    static FREE: OnceLock<Mutex<Free>> = OnceLock::new();
    FREE.get_or_init(Mutex::default)
}

/// Each checkout's own gate, the command and budget a check with no command runs.
fn gates() -> &'static Mutex<HashMap<PathBuf, (String, Duration)>> {
    static GATES: OnceLock<Mutex<HashMap<PathBuf, (String, Duration)>>> = OnceLock::new();
    GATES.get_or_init(Mutex::default)
}

/// `f.bash` from a registry no host gave a lookup, which no launch wall holds (see
/// [`crate::kernel::HostRegistry::with_wall`]): any free tree on the checkout by name.
pub(crate) fn any_free_tree(session_cwd: &Path, name: &str) -> Option<(PathBuf, Walled)> {
    let trees = free().lock().unwrap_or_else(PoisonError::into_inner);
    let key = (session_cwd.to_path_buf(), name.to_owned());
    (trees.get(&key)).map(|(tree, _, walled)| (tree.path().to_path_buf(), walled.clone()))
}

fn checked_name(name: &str) -> Result<&str, String> {
    let fine = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-';
    let good = !name.is_empty() && name.len() <= NAME_MAX && name.bytes().all(fine);
    good.then_some(name)
        .ok_or_else(|| format!("a tree's name is 1 to {NAME_MAX} of letters, digits, `_` and `-`"))
}

fn text<'a>(payload: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    payload
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("tree request needs a \"{key}\" string"))
}

/// A list of names or paths from a kernel, bounded as `carry` is.
fn strings(payload: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    const MAX: usize = 256;
    let Some(value) = payload.get(key).filter(|value| !value.is_null()) else {
        return Ok(Vec::new());
    };
    let list = value
        .as_array()
        .ok_or_else(|| format!("{key} must be a list"))?;
    if list.len() > MAX {
        return Err(format!(
            "{key} names {} entries; the cap is {MAX}",
            list.len()
        ));
    }
    (list.iter())
        .map(|entry| {
            entry
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{key} entries must be strings"))
        })
        .collect()
}

/// What a tree is measured from: a fork's cut, or `HEAD` for the session's own.
fn base_of(path: &Path) -> Result<Sha, String> {
    let head = crate::lane::hostgit::git(path, &["rev-parse", "HEAD"])
        .map_err(|error| error.to_string())?;
    Sha::parse(&head).ok_or_else(|| format!("HEAD is no commit: {head}"))
}

impl SubagentHost {
    /// `check.gate` and `check.gateBudgetS`: what `t.check()` runs when it names no command.
    pub fn gate_with(&self, command: String, budget_s: Option<u64>) {
        let ms = budget_s.map_or(crate::goal::DEFAULT_CHECK_TIMEOUT_MS, |s| {
            s.saturating_mul(1000)
        });
        let mut gates = gates().lock().unwrap_or_else(PoisonError::into_inner);
        gates.insert(
            self.options.cwd.clone(),
            (command, Duration::from_millis(ms)),
        );
    }

    fn free_key(&self, name: &str) -> (PathBuf, String) {
        (self.options.cwd.clone(), name.to_owned())
    }

    fn session_id(&self) -> Option<String> {
        let store = (self.options.store)()?;
        Some(yi_session::lock_session(&store).metadata().id.clone())
    }

    /// The held wall when it is a launch wall whose row for `verb` claims a check.
    pub(crate) fn strict(&self, verb: &str) -> Option<crate::wall::Wall> {
        let wall = self.held_wall();
        wall.table.binds(verb, &wall).then_some(wall)
    }

    /// Invariant: a client's `_yi/host`, and any holder of a launch wall, reaches only its own
    /// session's free trees; a cell under any other wall reaches every one on the checkout.
    fn free_tree<'a>(&self, trees: &'a Free, name: &str, strict: bool) -> Option<&'a ChildTree> {
        let (tree, owner, _) = trees.get(&self.free_key(name))?;
        let client = crate::kernel::client::from_client();
        let own = *owner == self.session_id() && (owner.is_some() || !strict);
        (!(client || strict) || own).then_some(tree)
    }

    /// `f.bash` and `tree://`: a free tree by name through the same owner test the tree verbs
    /// meet, a launch wall binding it, with the wall entries its profile adds. `None` refuses.
    pub(crate) fn owned_tree(&self, name: &str) -> Option<(PathBuf, Walled)> {
        let trees = free().lock().unwrap_or_else(PoisonError::into_inner);
        self.free_tree(&trees, name, self.held_wall().binding())?;
        let (tree, _, walled) = trees.get(&self.free_key(name))?;
        Some((tree.path().to_path_buf(), walled.clone()))
    }

    /// The launch wall's `deny_read` entries as repository paths, which no snapshot stores.
    pub(crate) fn unstored(&self) -> Result<Vec<String>, String> {
        let wall = self.held_wall();
        if !wall.binding() {
            return Ok(Vec::new());
        }
        let top = crate::wall::real(&ops::top(&self.options.cwd));
        let rel = |entry: &PathBuf| {
            let entry = crate::wall::real(entry);
            Some(
                entry
                    .strip_prefix(&top)
                    .ok()?
                    .to_string_lossy()
                    .into_owned(),
            )
        };
        let mut names: Vec<String> = wall.deny_read.iter().filter_map(rel).collect();
        names.extend(crate::wall::other_names(&top, &wall.deny_read)?);
        Ok(names)
    }

    fn take_free(&self, name: &str, strict: bool) -> Option<ChildTree> {
        let mut trees = free().lock().unwrap_or_else(PoisonError::into_inner);
        self.free_tree(&trees, name, strict)?;
        trees.remove(&self.free_key(name)).map(|(tree, ..)| tree)
    }

    fn tree_path(&self, name: &str, strict: bool) -> Result<PathBuf, String> {
        if name == SELF {
            return Ok(self.options.cwd.clone());
        }
        checked_name(name)?;
        let trees = free().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(tree) = self.free_tree(&trees, name, strict) {
            return Ok(tree.path().to_path_buf());
        }
        drop(trees);
        let child = self.cwd_of(name).filter(|path| *path != self.options.cwd);
        child.ok_or_else(|| format!("no tree named \"{name}\""))
    }

    /// Where `name` was cut: a free tree's base, a child's from its branch, the session's `HEAD`.
    fn tree_base(&self, name: &str, path: &Path) -> Result<Sha, String> {
        self.base_by(name, path, ChildTree::base)
    }

    fn base_by(
        &self,
        name: &str,
        path: &Path,
        base: impl Fn(&ChildTree) -> &Sha,
    ) -> Result<Sha, String> {
        let trees = free().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(tree) = self.free_tree(&trees, name, false) {
            return Ok(base(tree).clone());
        }
        drop(trees);
        let children = self
            .children
            .lock()
            .map_err(|_| "subagent state poisoned")?;
        let child = Self::key_of(&children, name)
            .ok()
            .and_then(|key| children.get(&key));
        let cut = child
            .and_then(|child| child.worktree.as_ref())
            .map(|tree| base(tree).clone());
        drop(children);
        cut.map_or_else(|| base_of(path), Ok)
    }

    /// `t.fork`: dirt and all, since a fork of a tree is that tree; `at` cuts at a tree id instead.
    fn tree_fork(&self, payload: &Map<String, Value>, strict: Strict) -> Reply {
        let from = payload.get("from").and_then(Value::as_str).unwrap_or(SELF);
        let source = self.tree_path(from, strict.is_some())?;
        let name = match payload.get("name").and_then(Value::as_str) {
            Some(name) => checked_name(name)?.to_owned(),
            None => format!("t{}", super::random_suffix()?),
        };
        if name == SELF
            || free()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains_key(&self.free_key(&name))
        {
            return Err(format!("a tree named \"{name}\" already exists"));
        }
        let at = payload.get("at").and_then(Value::as_str);
        let at = at
            .map(|at| Sha::parse(at).ok_or_else(|| format!("at must be a tree id, got {at}")))
            .transpose()?;
        let id = format!("fork-{}", super::random_suffix()?);
        let linked = strict
            .map(|_| self.unstored())
            .transpose()?
            .unwrap_or_default();
        let plan = Carry {
            extra: strings(payload, "carry")?,
            denied: (self.uncarried("tree.fork", &self.held_wall()).into_iter())
                .chain(linked.iter().map(|name| ops::top(&source).join(name)))
                .collect(),
            first_use: true,
            dirt: at.is_none(),
            at,
            scope: self.checker().scope_globs(),
        };
        let pool = Pool::open(&self.options.home, &source, self.options.lane_slots)
            .map_err(|error| error.to_string())?;
        let (tree, rows) =
            ChildTree::fork(&pool, &source, &id, &plan).map_err(|error| error.to_string())?;
        let mut reply = Map::new();
        reply.insert("name".to_owned(), json!(name));
        reply.insert("base".to_owned(), json!(tree.base().as_str()));
        reply.insert("next".to_owned(), json!(rows.join("\n")));
        let walled = strict.map_or_else(Walled::default, |wall| {
            let roots = [ops::top(&self.options.cwd), tree.path().to_path_buf()];
            let mapped = wall.clone().across(&roots);
            (mapped.deny_read, mapped.deny_write)
        });
        free()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(self.free_key(&name), (tree, self.session_id(), walled));
        Ok(reply)
    }

    /// Under a launch wall a start refuses a folder holding a read-walled path, whose bytes its
    /// commit would put in a store any shell reads, or a `.git` a write-walled path covers.
    fn tree_start(&self, _: &Map<String, Value>, strict: Strict) -> Reply {
        let folder = &self.options.cwd;
        if let Some(wall) = strict {
            let inside = |denied: &&PathBuf| yi_tools::walled(std::slice::from_ref(folder), denied);
            if let Some(hit) = wall.deny_read.iter().find(inside) {
                let shown = hit.display().to_string();
                return Err(wall.refusal("tree.start", &shown, "deny_read", hit));
            }
            if let Some(refused) = wall.check_name("tree.start", folder, ".git", true) {
                return Err(refused);
            }
        }
        ops::start(folder).map_err(|error| error.to_string())?;
        Ok(Map::new())
    }

    fn tree_head(&self, payload: &Map<String, Value>, strict: Strict) -> Reply {
        let path = self.tree_path(text(payload, "tree")?, strict.is_some())?;
        let tree = warm::snapshot(&path, None).map_err(|error| error.to_string())?;
        let mut reply = Map::new();
        reply.insert("tree".to_owned(), json!(tree.as_str()));
        Ok(reply)
    }

    fn tree_log(&self, payload: &Map<String, Value>, strict: Strict) -> Reply {
        let name = text(payload, "tree")?;
        let path = self.tree_path(name, strict.is_some())?;
        let limit = payload
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(LOG_DEFAULT)
            .min(LOG_MAX);
        let count = limit.to_string();
        let log = crate::lane::hostgit::git(&path, &["log", "-n", &count, "--format=%h %s"]);
        let mut rows: Vec<String> = log
            .map_err(|error| error.to_string())?
            .lines()
            .map(str::to_owned)
            .collect();
        if u64::try_from(rows.len()).is_ok_and(|shown| shown == limit) {
            rows.push(yi_tools::cut_row(
                rows.len(),
                rows.len().saturating_add(1),
                "commits or more",
                "limit",
                rows.len(),
                &next_call(
                    name,
                    "log",
                    &format!("limit={}", limit.saturating_mul(2).min(LOG_MAX)),
                ),
            ));
        }
        rows.extend(crate::checkpoint::snapshots_off_row(&path));
        let mut reply = Map::new();
        reply.insert("rows".to_owned(), json!(rows));
        Ok(reply)
    }

    /// The file rows a `tree://<name>/` serves whole, one per line.
    pub(crate) fn tree_rows(&self, name: &str) -> Result<Vec<String>, String> {
        let strict = self.strict("tree.diff");
        let path = self.tree_path(name, strict.is_some())?;
        let base = self.tree_base(name, &path)?;
        let rows = warm::leaving_out(self.unstored()?, || ops::diff_rows(&path, &base));
        let (mut rows, cut) = self.unwalled_rows(rows.map_err(|e| e.to_string())?, strict.as_ref());
        rows.extend(cut);
        Ok(rows)
    }

    /// The `+added -removed path` rows a launch wall's `deny_read` leaves, and the row naming the
    /// cut, judged at this session's repository as every tree is a copy of it.
    fn unwalled_rows(&self, rows: Vec<String>, strict: Strict) -> (Vec<String>, Option<String>) {
        let Some(wall) = strict else {
            return (rows, None);
        };
        let (top, total) = (ops::top(&self.options.cwd), rows.len());
        let shown = |row: &String| {
            let name = row.splitn(3, ' ').nth(2).unwrap_or_default();
            wall.check_name("tree.diff", &top, name, false).is_none()
        };
        let kept: Vec<String> = rows.into_iter().filter(shown).collect();
        let cut = (kept.len() < total).then(|| format!(
            "[{} of {total} changed files shown: this session's deny_read, set when it was launched, covers the rest, and no call shows them this run]",
            kept.len()
        ));
        (kept, cut)
    }

    fn tree_diff(&self, payload: &Map<String, Value>, strict: Strict) -> Reply {
        let name = text(payload, "tree")?;
        let path = self.tree_path(name, strict.is_some())?;
        let base = self.tree_base(name, &path)?;
        let against = match payload.get("against").and_then(Value::as_str) {
            Some(at) => {
                Sha::parse(at).ok_or_else(|| format!("against must be a tree id, got {at}"))?
            }
            None => base.clone(),
        };
        // Incident: git's empty tree or an old commit as `against` returned whole files as a patch.
        if strict.is_some() && !ops::since(&path, &base, &against) {
            return Err(format!(
                "against must be this tree's cut {} or a tree id taken since, as t.head() gives, under a wall set at launch",
                base.short()
            ));
        }
        let mut reply = Map::new();
        let offset = payload.get("offset").and_then(Value::as_u64);
        let offset = usize::try_from(offset.unwrap_or(0)).unwrap_or(usize::MAX);
        if let Some(file) = payload.get("path").and_then(Value::as_str) {
            let patch = match strict {
                Some(wall) => self.walled_patch(wall, &path, &against, file)?,
                None => ops::patch(&path, &against, file).map_err(|error| error.to_string())?,
            };
            let (shown, cut) = cut_patch(patch, offset, name, file);
            reply.insert("patch".to_owned(), json!(shown));
            if let Some(cut) = cut {
                reply.insert("cut".to_owned(), json!(cut));
            }
            return Ok(reply);
        }
        let rows = ops::diff_rows(&path, &against).map_err(|error| error.to_string())?;
        let (rows, walled) = self.unwalled_rows(rows, strict);
        let total = rows.len();
        let rows: Vec<String> = rows.into_iter().skip(offset).collect();
        let bytes: usize = rows
            .iter()
            .take(ROWS_SHOWN)
            .map(|row| row.len().saturating_add(1))
            .sum();
        let left = rows.len();
        let mut shown: Vec<String> = rows.into_iter().take(ROWS_SHOWN).collect();
        if left > ROWS_SHOWN {
            let after = offset.saturating_add(ROWS_SHOWN);
            let next = match crate::kernel::client::from_client() {
                true => next_call(name, "diff", &format!("offset={after}")),
                false => format!("read(\"tree://{name}/\", offset={bytes})"),
            };
            shown.push(yi_tools::cut_row(
                ROWS_SHOWN,
                left,
                "files",
                "tree.rows",
                ROWS_SHOWN,
                &next,
            ));
        }
        shown.extend(walled);
        reply.insert("files".to_owned(), json!(shown));
        reply.insert(
            "summary".to_owned(),
            json!(match total {
                1 => "1 file differs".to_owned(),
                _ => format!("{total} files differ"),
            }),
        );
        // Invariant: null when the trial failed, so an unknown cannot read as no conflict.
        reply.insert(
            "would_conflict".to_owned(),
            json!(ops::would_conflict(
                &path,
                &self.options.cwd,
                &self.tree_base(name, &path)?
            )),
        );
        Ok(reply)
    }

    /// Incident: a pathspec (`.`, `secret*`, `:(top)…`) named a walled file the check joined as
    /// a plain path. The patch is built from git's own names under the path, the walled dropped.
    fn walled_patch(
        &self,
        wall: &Wall,
        tree: &Path,
        against: &Sha,
        file: &str,
    ) -> Result<String, String> {
        if !ops::inside(file) {
            return Err(format!("{file} is not a path inside the tree"));
        }
        let now = warm::snapshot(tree, None).map_err(|error| error.to_string())?;
        let names = ops::changed(tree, against.as_str(), now.as_str(), &[file.to_owned()]);
        let names = names.map_err(|error| error.to_string())?;
        let top = ops::top(&self.options.cwd);
        let (kept, walled): (Vec<String>, Vec<String>) = names
            .into_iter()
            .partition(|name| wall.check_name("tree.diff", &top, name, false).is_none());
        if let (true, Some(first)) = (kept.is_empty(), walled.first()) {
            return Err(wall
                .check_name("tree.diff", &top, first, false)
                .unwrap_or_default());
        }
        let patch = ops::patch_of(tree, against.as_str(), now.as_str(), &kept);
        let mut patch = patch.map_err(|error| error.to_string())?;
        if !walled.is_empty() {
            let (shown, total) = (kept.len(), kept.len().saturating_add(walled.len()));
            patch.push_str(&format!("[{shown} of {total} changed files under {file} shown: this session's deny_read, set when it was launched, covers the rest, and no call shows them this run]\n"));
        }
        Ok(patch)
    }

    fn tree_check(&self, payload: &Map<String, Value>, _: Strict) -> Reply {
        let name = text(payload, "tree")?;
        let path = self.tree_path(name, false)?;
        let default = Duration::from_millis(crate::goal::DEFAULT_CHECK_TIMEOUT_MS);
        let gate = (gates().lock().unwrap_or_else(PoisonError::into_inner))
            .get(&self.options.cwd)
            .cloned();
        let (command, budget) = match (payload.get("cmd").and_then(Value::as_str), gate) {
            (Some(cmd), Some((gate, budget))) if cmd == gate => (gate, budget),
            (Some(cmd), _) => (cmd.to_owned(), default),
            (None, Some(gate)) => gate,
            (None, None) => return Err(NO_GATE.to_owned()),
        };
        let wait = payload
            .get("wait_s")
            .and_then(Value::as_f64)
            .map(|wait| wait.min(CHECK_WAIT_MAX.as_secs_f64()));
        let wait = wait
            .and_then(|wait| Duration::try_from_secs_f64(wait).ok())
            .unwrap_or(CHECK_WAIT_DEFAULT);
        if let Some(refused) = self.check_gate.get().and_then(|gates| gates.1(&command)) {
            return Err(format!("the check is refused: {refused}"));
        }
        let key = path.to_string_lossy().into_owned();
        let pool = Pool::open(&self.options.home, &path, self.options.lane_slots)
            .map_err(|error| error.to_string())?;
        let warm_pool = pool.warm().map_err(|error| error.to_string())?;
        let commit = warm::snapshot(&path, None).map_err(|error| error.to_string())?;
        let checker = self.checker();
        let until = self
            .deadline()
            .or_else(|| Instant::now().checked_add(warm::CHECK_QUEUE))
            .unwrap_or_else(Instant::now);
        let cmd = command.clone();
        let shown_as = path.clone();
        let asked = warm::ticket(&key, &command, wait, move || {
            warm::check_commit(
                &warm_pool, &commit, &shown_as, &cmd, until, budget, &checker,
            )
        });
        let mut reply = Map::new();
        match asked {
            Asked::Waiting { row } => {
                reply.insert("state".to_owned(), json!("running"));
                reply.insert("next".to_owned(), json!(row));
            }
            Asked::Finished(run) => {
                let (state, exit, why) = match &run.verdict {
                    Verdict::Green => ("green", Some(0), None),
                    Verdict::Red { exit } => ("red", *exit, None),
                    Verdict::Abstain { why } => ("abstain", None, Some(why.clone())),
                };
                reply.insert("state".to_owned(), json!(state));
                reply.insert("exit_code".to_owned(), json!(exit));
                reply.insert("output".to_owned(), json!(run.output()));
                reply.insert("waited_s".to_owned(), json!(run.waited.as_secs_f64()));
                reply.insert("ran_s".to_owned(), json!(run.ran.as_secs_f64()));
                if let Some(why) = why {
                    reply.insert("why".to_owned(), json!(why));
                }
            }
        }
        Ok(reply)
    }

    fn tree_merge(&self, payload: &Map<String, Value>, strict: Strict) -> Reply {
        let ours = self.tree_path(text(payload, "tree")?, strict.is_some())?;
        let into = ops::top(&ours);
        let others = strings(payload, "others")?;
        let (mut merged, mut conflicts, mut folded) = (Vec::new(), Vec::new(), Vec::new());
        let mut judged = Vec::new();
        for other in &others {
            let path = self.tree_path(other, strict.is_some())?;
            let base = self.base_by(other, &path, |tree| tree.fold_base(&into))?;
            let now = warm::snapshot(&path, None).map_err(|error| error.to_string())?;
            if let Some(wall) = strict {
                let names = ops::changed(&path, base.as_str(), now.as_str(), &[]);
                let names = names.map_err(|error| error.to_string())?;
                self.refuse_writes(wall, "tree.merge", &names)?;
            }
            judged.push((base, now));
        }
        for (other, (base, now)) in others.iter().zip(judged) {
            let fold = ops::fold(&ours, &now, &base).map_err(|error| error.to_string())?;
            if fold.merged {
                merged.push(other.clone());
            }
            if fold.conflicts.is_empty() {
                folded.push(other.clone());
            }
            conflicts.extend(
                fold.conflicts
                    .into_iter()
                    .map(|file| format!("{other}: {file}")),
            );
        }
        let total = others.len();
        let mut reply = Map::new();
        let notes = self.release_folded(&folded);
        if !notes.is_empty() {
            reply.insert("notes".to_owned(), json!(notes));
        }
        reply.insert("merged".to_owned(), json!(merged));
        reply.insert(
            "summary".to_owned(),
            json!(format!("merged {} of {total}", merged.len())),
        );
        let shown: Vec<&String> = conflicts.iter().take(ROWS_SHOWN).collect();
        reply.insert("conflicts".to_owned(), json!(shown));
        if conflicts.len() > ROWS_SHOWN {
            let cut = yi_tools::cut_row(
                ROWS_SHOWN,
                conflicts.len(),
                "conflicted files",
                "tree.rows",
                ROWS_SHOWN,
                "t.diff(path=...) on each side",
            );
            reply.insert("cut".to_owned(), json!(cut));
        }
        if !conflicts.is_empty() {
            reply.insert("next".to_owned(), json!("a tree that conflicted moved nothing here: read both sides with t.diff, change one, and merge again"));
        }
        Ok(reply)
    }

    /// A finished child's tree that folded here without conflict is released through discard, so
    /// a failed child never holds a slot for want of a disposition. A refusal is a note.
    fn release_folded(&self, folded: &[String]) -> Vec<String> {
        let mut notes = Vec::new();
        for name in folded {
            let finished = self.children.lock().is_ok_and(|children| {
                Self::key_of(&children, name)
                    .ok()
                    .and_then(|key| children.records.get(&key))
                    .is_some_and(|record| record.exit.is_some())
            });
            if finished && let Err(why) = self.discard_folded(name) {
                notes.push(format!(
                    "{name}: folded, and its tree was left in place: {why}"
                ));
            }
        }
        notes
    }

    fn tree_rewind(&self, payload: &Map<String, Value>, strict: Strict) -> Reply {
        let path = self.tree_path(text(payload, "tree")?, strict.is_some())?;
        let to = text(payload, "to")?;
        let to = Sha::parse(to).ok_or_else(|| format!("to must be a tree id, got {to}"))?;
        let paths = strings(payload, "paths")?;
        let now = warm::snapshot(&path, None).map_err(|error| error.to_string())?;
        if let Some(wall) = strict {
            let names = ops::changed(&path, to.as_str(), now.as_str(), &paths);
            self.refuse_writes(
                wall,
                "tree.rewind",
                &names.map_err(|error| error.to_string())?,
            )?;
        }
        ops::rewind(&path, &to, &now, &paths).map_err(|error| error.to_string())?;
        Ok(Map::new())
    }

    /// The first of `names`, repository paths a verb would write into a tree, that `wall` walls.
    pub(crate) fn refuse_writes(
        &self,
        wall: &Wall,
        verb: &str,
        names: &[String],
    ) -> Result<(), String> {
        let top = ops::top(&self.options.cwd);
        let mut refused = names
            .iter()
            .filter_map(|name| wall.check_name(verb, &top, name, true));
        refused.next().map_or(Ok(()), Err)
    }

    /// A free tree's only. A child's is handed back through `merge_worktree` or `discard_worktree`.
    fn tree_discard(&self, payload: &Map<String, Value>, strict: Strict) -> Reply {
        let name = text(payload, "tree")?;
        checked_name(name)?;
        let tree = self.take_free(name, strict.is_some()).ok_or_else(|| {
            format!(
                "no free tree named \"{name}\": a child's goes back through rlm.discard_worktree"
            )
        })?;
        let stopped = discard_free(tree, self.deadline())?;
        let mut reply = Map::new();
        if let Some(row) = stopped {
            reply.insert("stopped".to_owned(), json!(row));
        }
        Ok(reply)
    }

    /// `tree="name"` on `rlm.run`: the child takes that tree. A plain fork is `t.fork()`.
    pub(super) fn take_free_tree(&self, name: &str) -> Result<ChildTree, String> {
        checked_name(name)?;
        self.take_free(name, self.strict("tree.fork").is_some())
            .ok_or_else(|| format!("no free tree named \"{name}\""))
    }

    pub(super) fn register_tree(self: &Arc<Self>, registry: &mut crate::kernel::HostRegistry) {
        type Verb = fn(&SubagentHost, &Map<String, Value>, Strict) -> Reply;
        let verbs: [(&'static str, Verb); 9] = [
            ("tree.fork", Self::tree_fork),
            ("tree.start", Self::tree_start),
            ("tree.head", Self::tree_head),
            ("tree.log", Self::tree_log),
            ("tree.diff", Self::tree_diff),
            ("tree.check", Self::tree_check),
            ("tree.merge", Self::tree_merge),
            ("tree.rewind", Self::tree_rewind),
            ("tree.discard", Self::tree_discard),
        ];
        for (method, verb) in verbs {
            let host = Arc::clone(self);
            registry.register(method, move |payload| {
                let host = Arc::clone(&host);
                let (strict, unstored) = (host.strict(method), host.unstored());
                Box::pin(off_executor(method, move || {
                    warm::leaving_out(unstored?, || verb(&host, &payload, strict.as_ref()))
                }))
            });
        }
        let host = Arc::clone(self);
        registry.set_trees(Arc::new(move |name: &str| host.owned_tree(name)));
    }
}

/// Stops what runs in a free tree, settles it and hands its lane slot back; the stopped jobs' row.
fn discard_free(tree: ChildTree, deadline: Option<Instant>) -> Result<Option<String>, String> {
    settle_free(tree, Choice::Discarded, deadline)
}

fn settle_free(
    tree: ChildTree,
    choice: Choice,
    deadline: Option<Instant>,
) -> Result<Option<String>, String> {
    warm::forget_tickets(&tree.path().to_string_lossy());
    let (stopped, quiescence) =
        crate::lane::settle::stop_jobs_under(tree.path(), Duration::from_secs(5));
    let settled = tree
        .settle(choice, &quiescence, deadline)
        .map_err(|(_kept, error)| error.to_string())?;
    if choice == Choice::Discarded {
        settled.discard().map_err(|error| error.to_string())?;
    }
    Ok(stopped)
}

/// A deleted session's free trees are discarded with it, so none holds its name or slot after.
pub fn discard_session_forks(session: &str) -> Vec<String> {
    settle_forks(Some(session), Choice::Discarded)
}

/// The names of the trees no child holds.
pub fn held_forks() -> Vec<String> {
    let trees = free().lock().unwrap_or_else(PoisonError::into_inner);
    trees.keys().map(|(_, name)| name.clone()).collect()
}

/// Every free tree is handed back as the process ends, its work committed to its branch. A close
/// leaves one, since the session can be resumed and asks for it by name.
pub fn release_forks() -> Vec<String> {
    settle_forks(None, Choice::Retained)
}

fn settle_forks(session: Option<&str>, choice: Choice) -> Vec<String> {
    let owned: Vec<ChildTree> = {
        let mut trees = free().lock().unwrap_or_else(PoisonError::into_inner);
        let keys: Vec<_> = (trees.iter())
            .filter(|(_, (_, owner, _))| session.is_none() || owner.as_deref() == session)
            .map(|(key, _)| key.clone())
            .collect();
        keys.iter()
            .filter_map(|key| trees.remove(key))
            .map(|(tree, ..)| tree)
            .collect()
    };
    (owned.into_iter())
        .filter_map(|tree| settle_free(tree, choice, None).err())
        .collect()
}

/// The call that pages a tree verb on: the kernel's `t.<verb>(...)` to a cell, the `_yi/host`
/// verb and its payload keys to a client, which has no kernel `Tree` and no `read`.
fn next_call(name: &str, verb: &str, args: &str) -> String {
    match crate::kernel::client::from_client() {
        true => format!("tree.{verb}(tree={}, {args})", json!(name)),
        false => format!("t.{verb}({args})"),
    }
}

/// A patch past its cap from `offset`, cut on a character and named at the cut.
fn cut_patch(patch: String, offset: usize, name: &str, file: &str) -> (String, Option<String>) {
    let mut from = offset.min(patch.len());
    while !patch.is_char_boundary(from) {
        from = from.saturating_sub(1);
    }
    let patch = patch.get(from..).unwrap_or_default().to_owned();
    if patch.len() <= PATCH_CAP {
        return (patch, None);
    }
    let total = patch.len();
    let mut at = PATCH_CAP;
    while !patch.is_char_boundary(at) {
        at = at.saturating_sub(1);
    }
    let shown: String = patch.get(..at).unwrap_or_default().to_owned();
    let next = match crate::kernel::client::from_client() {
        true => next_call(
            name,
            "diff",
            &format!("path={}, offset={}", json!(file), from.saturating_add(at)),
        ),
        false => format!("read(\"tree://{name}/{file}\")"),
    };
    (
        shown,
        Some(yi_tools::cut_row(
            at,
            total,
            "bytes of the patch",
            "tree.patch",
            PATCH_CAP,
            &next,
        )),
    )
}

/// What the resolver its own host holds reads trees through.
impl crate::fetch::MemberTrees for std::sync::Weak<SubagentHost> {
    fn cwd_of(&self, agent: &str) -> Option<PathBuf> {
        crate::fetch::MemberTrees::cwd_of(&*self.upgrade()?, agent)
    }

    fn diff_rows(&self, agent: &str) -> Result<Vec<String>, String> {
        let host = self.upgrade().ok_or("the session has ended")?;
        host.tree_rows(agent)
    }
}

impl crate::fetch::MemberTrees for SubagentHost {
    fn cwd_of(&self, agent: &str) -> Option<PathBuf> {
        let free = || self.owned_tree(agent).map(|(path, _)| path);
        SubagentHost::cwd_of(self, agent).or_else(free)
    }

    fn diff_rows(&self, agent: &str) -> Result<Vec<String>, String> {
        self.tree_rows(agent)
    }
}
