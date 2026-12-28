use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use yi_types::event::AgentEvent;
use yi_types::lane::{CommitRow, CommitsResult};
use yi_types::message::{AgentMessage, ENVIRONMENT_TAG};

use crate::session::{AgentSession, EnvironmentFn};
use crate::subagent::SubagentHost;
use crate::wiring::RuntimeWiring;

mod merge;
pub use merge::merge;

const PROBE: Duration = Duration::from_secs(5);

type Summary = Option<(String, usize, usize)>;

/// The branch from the one HEAD reader, and the (modified, untracked) counts from `git status`.
pub fn git_summary(cwd: &Path) -> Summary {
    let head = crate::lane::head(cwd).ok()?;
    let out = crate::lane::capture(cwd, "git", &["status", "--porcelain"], PROBE).ok()?;
    let (mut modified, mut untracked) = (0usize, 0usize);
    for line in out.lines() {
        if line.starts_with("??") {
            untracked += 1;
        } else {
            modified += 1;
        }
    }
    Some((sanitize(&head.label()), modified, untracked))
}

pub fn tracked(root: &Path, paths: &[String]) -> Vec<bool> {
    let Ok(root) = std::fs::canonicalize(root) else {
        return vec![false; paths.len()];
    };
    let rels: Vec<Option<String>> = paths
        .iter()
        .map(|path| {
            let canonical = std::fs::canonicalize(path).ok()?;
            let rel = canonical.strip_prefix(&root).ok()?;
            Some(rel.to_string_lossy().into_owned())
        })
        .collect();
    let mut args = vec!["ls-files", "-z", "--"];
    args.extend(rels.iter().flatten().map(String::as_str));
    if args.len() == 3 {
        return vec![false; paths.len()];
    }
    let listed: std::collections::HashSet<String> =
        crate::lane::capture(&root, "git", &args, PROBE)
            .map(|out| {
                out.split('\0')
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
    rels.iter()
        .map(|rel| rel.as_deref().is_some_and(|rel| listed.contains(rel)))
        .collect()
}

pub fn branch_diff(root: &Path) -> Option<yi_types::lane::BranchDiff> {
    branch_diff_of(root, false)
}

/// `worktree` diffs the base against the working tree: a far client sees the agent's edits
/// before they are committed, while `/land`'s review keeps to the commits it would push.
pub fn branch_diff_of(root: &Path, worktree: bool) -> Option<yi_types::lane::BranchDiff> {
    diffed(root, 4 << 20, worktree)
}

/// The committed branch only: `/land` pushes commits, so an uncommitted edit is not in it.
/// `cap` bounds the patch in bytes, and a cut ends it on a whole file with a `[…]` row.
pub fn branch_diff_capped(root: &Path, cap: usize) -> Option<yi_types::lane::BranchDiff> {
    diffed(root, cap, false)
}

fn diffed(root: &Path, cap: usize, worktree: bool) -> Option<yi_types::lane::BranchDiff> {
    let git = |args: &[&str]| crate::lane::capture(root, "git", args, PROBE).ok();
    let whole = |args: &[&str]| {
        let label = format!("git {}", args.join(" "));
        crate::lane::capture_named(
            root,
            &label,
            "git",
            args,
            PROBE,
            cap.saturating_mul(2),
            None,
        )
        .ok()
    };
    let trunk = crate::lane::hostgit::trunk(root);
    let base = git(&["merge-base", "HEAD", &format!("origin/{trunk}")])
        .or_else(|| git(&["merge-base", "HEAD", trunk.as_str()]))?
        .trim()
        .to_owned();
    let to = if worktree { None } else { Some("HEAD") };
    let numstat = whole(
        &["diff", "--numstat", &base]
            .into_iter()
            .chain(to)
            .collect::<Vec<_>>(),
    )?;
    let listed = if numstat.truncated {
        let head = prefix(&numstat.stdout, cap);
        head.rfind('\n')
            .and_then(|end| head.get(..end))
            .unwrap_or("")
    } else {
        numstat.stdout.as_str()
    };
    let files: Vec<(String, u64, u64)> = listed
        .lines()
        .filter_map(|line| {
            crate::lane::settle::numstat_row(line)
                .map(|(path, added, removed)| (path.to_owned(), added, removed))
        })
        .collect();
    let mut patch = whole(
        &["diff", "--no-color", &base]
            .into_iter()
            .chain(to)
            .collect::<Vec<_>>(),
    )?
    .stdout;
    if patch.len() > cap {
        // Invariant: a patch line is prefixed, so only a file header starts a line with `diff --git `.
        let head = prefix(&patch, cap);
        let head = head
            .rfind("\ndiff --git ")
            .and_then(|end| head.get(..=end))
            .unwrap_or("");
        let shown = head
            .lines()
            .filter(|line| line.starts_with("diff --git "))
            .count();
        let over = if numstat.truncated { "over " } else { "" };
        let ran = to.map_or_else(|| base.clone(), |head| format!("{base} {head}"));
        patch = format!(
            "{head}[… {shown} of {over}{} files shown: the review's patch cap is {cap} bytes; `git diff {ran}` in the lane has the rest]\n",
            files.len()
        );
    }
    // Invariant: the NUL forms are read whole or not sent; a cut one would misname the last file.
    let raw = |args: &[&str]| {
        whole(args)
            .filter(|out| !out.truncated)
            .map(|out| out.stdout)
    };
    let z = |form: &str| {
        worktree
            .then(|| raw(&["diff", form, "-z", &base]))
            .flatten()
    };
    let listing = ["ls-files", "--others", "--exclude-standard"];
    let untracked = crate::lane::hostgit::capture_named(
        root,
        "git ls-files",
        "git",
        &listing,
        PROBE,
        yi_tools::OUTPUT_CAP,
        None,
    );
    let untracked_cut = untracked.as_ref().map_or(true, |out| out.truncated);
    let untracked_patch = untracked
        .as_ref()
        .ok()
        .filter(|_| worktree)
        .map(|out| new_files(root, &out.stdout, cap));
    Some(yi_types::lane::BranchDiff {
        base: base.chars().take(8).collect(),
        files,
        patch,
        untracked: untracked.map_or(0, |out| out.stdout.lines().count()),
        worktree,
        numstat_z: z("--numstat"),
        name_status_z: z("--name-status"),
        untracked_cut,
        untracked_patch,
    })
}

/// The files `listed` names as new-file patches against nothing, as `git diff` writes one; a
/// file holding a NUL is named binary. Past `cap` bytes it ends on a whole file with a `[…]` row.
fn new_files(root: &Path, listed: &str, cap: usize) -> String {
    let names: Vec<&str> = listed.lines().filter(|name| !name.is_empty()).collect();
    let mut out = String::new();
    for (shown, name) in names.iter().enumerate() {
        match new_file(root, name, cap.saturating_sub(out.len())) {
            Some(one) if out.len().saturating_add(one.len()) <= cap => out.push_str(&one),
            _ => {
                out.push_str(&format!(
                    "[… {shown} of {} untracked files shown: the patch cap is {cap} bytes; `git status` in the folder lists the rest]\n",
                    names.len()
                ));
                break;
            }
        }
    }
    out
}

fn new_file(root: &Path, name: &str, remaining: usize) -> Option<String> {
    let head = format!("diff --git a/{name} b/{name}\nnew file mode 100644\n");
    let path = root.join(name);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(error) => return Some(format!("{head}[… b/{name} was not read: {error}]\n")),
    };
    if !meta.is_file() {
        return Some(format!(
            "{head}[… b/{name} is not a regular file, so it was not read]\n"
        ));
    }
    if meta.len() > remaining as u64 {
        return None;
    }
    match std::fs::read(&path) {
        Ok(bytes) if bytes.contains(&0) => Some(format!(
            "{head}Binary files /dev/null and b/{name} differ\n"
        )),
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            let lines: Vec<&str> = text.lines().collect();
            let added: String = lines.iter().map(|line| format!("+{line}\n")).collect();
            let at = format!("@@ -0,0 +1,{} @@\n", lines.len());
            Some(format!("{head}--- /dev/null\n+++ b/{name}\n{at}{added}"))
        }
        Err(error) => Some(format!("{head}[… b/{name} was not read: {error}]\n")),
    }
}

/// Puts back the hunk of `path`'s change against the base whose lines are `shown`, in the
/// working tree; a hunk that changed since is refused, and a new file is never deleted.
pub fn revert_hunk(
    home: &Path,
    root: &Path,
    path: &str,
    shown: &str,
) -> Result<Option<crate::commit::Back>, String> {
    let git = |args: &[&str]| crate::lane::capture(root, "git", args, PROBE);
    let trunk = crate::lane::hostgit::trunk(root);
    let base = git(&["merge-base", "HEAD", &format!("origin/{trunk}")])
        .or_else(|_| git(&["merge-base", "HEAD", trunk.as_str()]))?;
    let patch = git(&["diff", "--no-color", base.trim(), "--", path])?;
    if patch.lines().any(|line| line == "--- /dev/null") {
        return Err("a new file has no earlier version to put back".to_owned());
    }
    let one = (0..)
        .map_while(|n| hunk(&patch, n))
        .find(|one| hunk_lines(one) == shown)
        .ok_or("the hunk changed since it was shown; nothing was put back")?;
    let top = PathBuf::from(git(&["rev-parse", "--show-toplevel"])?.trim_end_matches('\n'));
    let file = root
        .canonicalize()
        .map_err(|error| error.to_string())?
        .join(path);
    let was = crate::commit::held(&file).map_err(|why| crate::commit::not_kept(&why))?;
    crate::commit::keeping(home, &top, file, was, || {
        crate::lane::hostgit::git_fed(root, &["apply", "-R", "--whitespace=nowarn"], &one, None)
            .map(drop)
            .map_err(|why| format!("the hunk was not put back: {why}"))
    })
}

/// The file header of `patch` with its `n`th hunk alone.
fn hunk(patch: &str, n: usize) -> Option<String> {
    let (head, hunks) = patch.split_once("\n@@")?;
    let body = ["@@", hunks].concat();
    let piece = body
        .split("\n@@")
        .map(|p| p.trim_start_matches("@@"))
        .nth(n)?;
    let end = if piece.ends_with('\n') { "" } else { "\n" };
    Some([head, "\n@@", piece, end].concat())
}

/// A hunk's lines past its `@@` header, each with its sign, as a client shows them.
fn hunk_lines(hunk: &str) -> String {
    let lines = hunk
        .lines()
        .skip_while(|line| !line.starts_with("@@"))
        .skip(1);
    let lines: Vec<&str> = lines.filter(|line| !line.starts_with('\\')).collect();
    lines.join("\n")
}

/// Commits one `_yi/commits` page lists; `more` says older ones remain.
pub const COMMITS_PAGE: usize = 50;

/// The commits on `root`'s HEAD made since `since` (unix milliseconds), newest first, past the
/// `skip` newest: a page of [`COMMITS_PAGE`]. None where git cannot read `root`.
pub fn commits(root: &Path, since: Option<u64>, skip: u64) -> Option<CommitsResult> {
    let (count, skip) = (format!("-n{}", COMMITS_PAGE + 1), format!("--skip={skip}"));
    let format = "--format=%x1e%h%x1f%ct%x1f%s";
    let args = ["log", "--no-color", format, "--name-only", &count, &skip];
    let out = crate::lane::capture(root, "git", &args, PROBE).ok()?;
    let row = |record: &str| {
        let (head, files) = record.split_once('\n').unwrap_or((record, ""));
        let mut parts = head.split('\x1f');
        let (sha, at, subject) = (parts.next()?, parts.next()?, parts.next()?);
        let files = files
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_owned);
        Some(CommitRow {
            sha: sha.to_owned(),
            subject: subject.to_owned(),
            at: at.trim().parse().ok()?,
            files: files.collect(),
            ahead: false,
        })
    };
    let listed: Vec<CommitRow> = out.split('\x1e').filter_map(row).collect();
    // Invariant: git's `--since` reads no bare epoch, so the time is cut here, newest first.
    let since = since.map_or(0, |ms| ms / 1000);
    let mut commits: Vec<CommitRow> = listed
        .iter()
        .take_while(|c| c.at >= since)
        .cloned()
        .collect();
    let base = crate::lane::hostgit::trunk(root).to_string();
    let (ahead, _) = crate::lane::sides(root, &base, std::time::Instant::now() + PROBE).ok()?;
    yi_types::lane::mark_ahead(&mut commits, &ahead);
    let more = commits.len() > COMMITS_PAGE;
    commits.truncate(COMMITS_PAGE);
    Some(CommitsResult {
        commits,
        more,
        patch: None,
    })
}

/// The patch commit `sha` made in `root`, cut at 4 MiB with a `[…]` row naming the rest; None
/// for a name that is not a hash, or one git does not know.
pub fn commit_patch(root: &Path, sha: &str) -> Option<String> {
    if sha.is_empty() || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let cap = 4 << 20;
    let args = ["show", "--no-color", "--format=", sha];
    let label = format!("git show {sha}");
    let out = crate::lane::capture_named(root, &label, "git", &args, PROBE, cap, None).ok()?;
    Some(match out.truncated {
        false => out.stdout,
        true => format!(
            "{}\n[… the patch is cut at its cap of {cap} bytes; `git show {sha}` on the host has the rest]\n",
            prefix(&out.stdout, cap)
        ),
    })
}

fn prefix(text: &str, cap: usize) -> &str {
    let end = (0..=cap.min(text.len()))
        .rev()
        .find(|at| text.is_char_boundary(*at))
        .unwrap_or(0);
    text.get(..end).unwrap_or("")
}

/// [`git_summary`] read again only once a run starts or a writing tool ends: the model's own
/// change shows at the next request; a same-tree child's or one made outside Yi, later.
pub struct GitSummary {
    cwd: PathBuf,
    generation: Arc<AtomicU64>,
    held: Mutex<(u64, Option<Summary>)>,
}

impl GitSummary {
    pub fn new(cwd: PathBuf, generation: Arc<AtomicU64>) -> Self {
        Self {
            cwd,
            generation,
            held: Mutex::new((0, None)),
        }
    }

    pub fn note_event(generation: &AtomicU64, event: &AgentEvent) {
        if matches!(event, AgentEvent::AgentStart) || Self::wrote(event) {
            generation.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Whether this event's tool call changed the workspace, which a spec run no longer covers.
    pub fn wrote(event: &AgentEvent) -> bool {
        matches!(event, AgentEvent::ToolExecutionEnd { tool_name, result, .. }
            if yi_types::event::writes(tool_name, &result.details))
    }

    /// Invariant: the lock is held across the read, so callers at once run `git status` once.
    pub fn read(&self) -> Summary {
        let generation = self.generation.load(Ordering::SeqCst);
        let Ok(mut held) = self.held.lock() else {
            return git_summary(&self.cwd);
        };
        let (cached_at, cached) = &mut *held;
        if *cached_at == generation
            && let Some(summary) = cached.clone()
        {
            return summary;
        }
        let read = git_summary(&self.cwd);
        *cached = read.is_some().then(|| read.clone());
        *cached_at = generation;
        read
    }
}

/// The cwd line's trailing git clause: zero counts are omitted, but a clean tree keeps the
/// pre-existing "0 modified" rather than printing neither.
pub fn git_line(branch: &str, modified: usize, untracked: usize) -> String {
    let mut parts = Vec::new();
    if modified > 0 {
        parts.push(format!("{modified} modified"));
    }
    if untracked > 0 {
        parts.push(format!("{untracked} untracked"));
    }
    if parts.is_empty() {
        parts.push("0 modified".to_owned());
    }
    format!(" (git: {branch}, {})", parts.join(", "))
}

pub fn sanitize(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "._/-".contains(c);
    if text.is_empty() || text.chars().any(|c| !plain(c)) {
        return "?".to_owned();
    }
    text.chars().take(64).collect()
}

fn local_time(cwd: &Path) -> Option<String> {
    let out = crate::lane::capture(cwd, "date", &["+%Y-%m-%d %H:%M %Z"], PROBE).ok()?;
    let time = out.trim();
    (!time.is_empty()).then(|| time.to_owned())
}

/// The line shows minutes, so `date` runs once per minute of wall clock, not once per request.
pub fn time_per_minute(
    last: &Mutex<Option<(u64, Option<String>)>>,
    now_ms: u64,
    read: impl FnOnce() -> Option<String>,
) -> Option<String> {
    let minute = now_ms / 60_000;
    let Ok(mut last) = last.lock() else {
        return read();
    };
    if let Some((at, time)) = last.as_ref()
        && *at == minute
    {
        return time.clone();
    }
    let time = read();
    *last = Some((minute, time.clone()));
    time
}

fn tokens(count: u64) -> String {
    match count {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1_000_000.0),
        n if n >= 10_000 => format!("{}K", n / 1000),
        n if n >= 1000 => format!("{:.1}K", n as f64 / 1000.0),
        n => n.to_string(),
    }
}

pub const FILES_SHOWN: usize = 20;

/// The cwd's top level, sorted, hidden names skipped, capped: the oracle beside the spec.
pub fn files_line(cwd: &Path) -> Option<String> {
    let entries = std::fs::read_dir(cwd).ok()?;
    let mut hidden = 0usize;
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                hidden = hidden.saturating_add(1);
                return None;
            }
            let dir = entry.file_type().ok()?.is_dir();
            Some(if dir {
                format!("{}/", sanitize(&name))
            } else {
                sanitize(&name)
            })
        })
        .collect();
    if names.is_empty() {
        return None;
    }
    names.sort();
    let total = names.len();
    names.truncate(FILES_SHOWN);
    let mut line = format!("files: {}", names.join(" "));
    if total > FILES_SHOWN {
        let what = format!("top-level names, {hidden} hidden skipped");
        let (cap, next) = ("FILES_SHOWN", "ls -A");
        let row = crate::listed::cut_row(FILES_SHOWN, total, &what, cap, FILES_SHOWN, next);
        line.push_str(&format!(" {row}"));
    }
    Some(line)
}

pub fn deadline_line(total: Duration, elapsed: Duration) -> String {
    format!(
        "deadline: {}s left of {}s",
        total.saturating_sub(elapsed).as_secs(),
        total.as_secs()
    )
}

pub fn render(lines: &[String]) -> String {
    format!("{ENVIRONMENT_TAG}\n{}\n</environment>", lines.join("\n"))
}

/// The block's time, model id, cwd and branch: never its counts, context or cost, which the
/// model still has to source.
pub fn printed_facts(block: &str) -> String {
    let mut facts = String::new();
    for line in block.lines() {
        let fact = if let Some(time) = line.strip_prefix("time: ") {
            Some(time)
        } else if let Some(model) = line.strip_prefix("model: ") {
            model.split(" · ").next()
        } else if let Some(cwd) = line.strip_prefix("cwd: ") {
            let (path, git) = cwd.split_once(" (git: ").unwrap_or((cwd, ""));
            facts.push_str(path);
            facts.push('\n');
            git.split(',').next()
        } else {
            None
        };
        if let Some(fact) = fact {
            facts.push_str(fact);
            facts.push('\n');
        }
    }
    facts
}

pub fn message(block: String) -> AgentMessage {
    yi_context::wrap_internal("environment", &block, 0)
}

/// What the turn says about the machine: os, arch, shell, and where yi runs (D209).
pub fn platform_line(shell: &str) -> String {
    format!(
        "platform: {} {}{shell} · host {}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        crate::host::facts().line()
    )
}

pub fn hook(
    session: &AgentSession,
    wiring: &RuntimeWiring,
    host: Arc<SubagentHost>,
) -> Arc<EnvironmentFn> {
    let cwd = wiring.cwd.clone();
    let broker = wiring.broker.clone();
    let settings = session.settings_handle();
    let usage = session.usage_handle();
    let cost = session.cost_handle();
    let context = session.compact_status_handle();
    let lane = session.lane_handle();
    let todos = session.todos_handle();
    let deadline = session.deadline();
    let kernel = session.kernel_state_handle();
    let spec = session.spec_handle();
    let secrets = session.secret_broker().ok();
    let clock = Mutex::new(None);
    let summary = GitSummary::new(cwd.clone(), session.tree_generation());
    let contained = (wiring.wall.image.as_ref()).map(|image| {
        format!("container: shell commands, checks and exec.spawn jobs run inside a container of {image}; Python a kernel cell runs itself, lent tools and MCP run on this machine")
    });
    Arc::new(move || {
        let mut lines = Vec::new();
        let git = {
            let _span = yi_types::trace::span("env.git_summary");
            summary.read()
        }
        .map(|(branch, modified, untracked)| git_line(&branch, modified, untracked))
        .unwrap_or_default();
        lines.push(format!("cwd: {}{git}", cwd.display()));
        if let Some(files) = files_line(&cwd) {
            lines.push(files);
        }
        // The model commits; the person lands. It sees the landing, never a verb.
        if let Some(landing) = lane().map(|lane| lane.landing())
            && matches!(
                landing,
                yi_types::lane::Landing::Open { .. } | yi_types::lane::Landing::Merged { .. }
            )
        {
            lines.push(format!("landing: {}", crate::slash::landing_line(&landing)));
        }
        if let Some(list) = todos().map(|store| store.list())
            && list.progress().total > 0
        {
            lines.push(format!("todos: {}", crate::todo::text::env_line(&list)));
        }
        if let Some(line) = secrets
            .as_ref()
            .and_then(|broker| broker.names().ok())
            .and_then(|names| {
                if names.is_empty() {
                    None
                } else {
                    let shown = names
                        .iter()
                        .take(8)
                        .map(|name| name.0.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    Some(if names.len() > 8 {
                        format!("secrets: {shown}, +{} more", names.len() - 8)
                    } else {
                        format!("secrets: {shown}")
                    })
                }
            })
        {
            lines.push(line);
        }
        if let Some(time) = time_per_minute(&clock, yi_session::now_ms(), || local_time(&cwd)) {
            lines.push(format!("time: {time}"));
        }
        if let Some(deadline) = deadline {
            lines.push(deadline_line(deadline.total, deadline.started.elapsed()));
        }
        let shell = std::env::var("SHELL")
            .ok()
            .and_then(|shell| {
                Path::new(&shell)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            })
            .map(|name| format!(" · shell {name}"))
            .unwrap_or_default();
        lines.push(platform_line(&shell));
        lines.extend(contained.clone());
        let (model, effort) = settings();
        let mode = broker
            .as_ref()
            .map(|broker| format!(" · permission {}", crate::gate::mode_label(broker.mode())))
            .unwrap_or_default();
        let effort = format!("{effort:?}").to_lowercase();
        lines.push(format!("model: {} · effort {effort}{mode}", model.id));
        let mut budget = context
            .as_ref()
            .map(|status| {
                let _span = yi_types::trace::span("env.compact_status");
                status()
            })
            .map(|s| {
                let (used, window) = (tokens(s.tokens), tokens(s.context_window));
                format!("{used} of {window} used (auto-compacts, not a hard cap)")
            });
        if let Some(last) = usage() {
            let read = last
                .input
                .saturating_add(last.cache_read)
                .saturating_add(last.cache_write);
            let turn = format!(
                "last turn {} in / {} out",
                tokens(u64::try_from(read).unwrap_or(0)),
                tokens(u64::try_from(last.output).unwrap_or(0))
            );
            budget = Some(budget.map_or(turn.clone(), |b| format!("{b} · {turn}")));
        }
        if let Some(mut line) = budget {
            if let Some((cost, lower_bound)) = cost().filter(|(cost, _)| *cost > 0.0) {
                let cost = yi_types::message::fmt_cost(cost, lower_bound);
                line.push_str(&format!(" · session {cost}"));
            }
            lines.push(format!("context: {line}"));
        }
        if let Some(state) = kernel() {
            lines.push(format!("kernel: {state}"));
        }
        if let Some(line) = spec().and_then(|store| store.line()) {
            lines.push(line);
        }
        if let Some(line) = crate::family::children_line(&host.states()) {
            lines.push(line);
        }
        Some(render(&lines))
    })
}
