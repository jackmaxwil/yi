use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use yi_tools::ToolKind;
use yi_types::url::{Scheme, Url};

pub mod table;

/// Design §11 overlay, plan §3.4: a reduction of the child's capability set, never an
/// extension, so an implementer child cannot edit the standard it is measured against.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wall {
    pub deny_write: Vec<PathBuf>,
    pub deny_read: Vec<PathBuf>,
    pub deny_url: Vec<String>,
    /// Invariant: set, every bash call runs in this container, never on the host (D286);
    /// the child's own, so [`Wall::under`] never hands it down.
    pub container: Option<String>,
    /// Invariant: set, this child holds a checkout or a wall of its own, so its kernel writes
    /// no family board: what it puts there, the root's kernel would unpickle.
    pub isolated: bool,
    /// Invariant: true only for a wall a person or a program set at launch, which every refusing
    /// row of the table binds; a wall a model gave its child keeps to honest-agent checks.
    pub binding: Launched,
    /// The rows this wall is met by: the real table, or a test's copy with one row switched.
    pub table: table::Table,
}
/// Whether a wall was set at launch: true only through [`Wall::launched`] or a launched parent,
/// since no code outside this crate can build a true one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Launched(bool);

fn parse_paths(value: Option<&Value>, cwd: &Path, key: &str) -> Result<Vec<PathBuf>, String> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(Vec::new());
    };
    let entries = value
        .as_array()
        .ok_or_else(|| format!("{key} must be a list of paths"))?;
    entries
        .iter()
        .map(|entry| {
            let text = entry
                .as_str()
                .ok_or_else(|| format!("{key} entries must be strings, got {entry}"))?;
            // Incident: a glob or an empty entry was taken as a literal path and walled nothing.
            if text.is_empty() || text.contains(['*', '?']) {
                return Err(format!(
                    "{key} takes paths, not globs or empty entries, got {text:?}: it walls everything under the path given (a glob confining writes is scope=)"
                ));
            }
            Ok(yi_permission::resolve_target(text, cwd))
        })
        .collect()
}

/// A deny entry matches at an address boundary: a bare `kernel://` walls the whole scheme.
fn parse_prefixes(value: Option<&Value>) -> Result<Vec<String>, String> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(Vec::new());
    };
    let entries = value
        .as_array()
        .ok_or_else(|| "deny_url must be a list of URL prefixes".to_owned())?;
    entries
        .iter()
        .map(|entry| {
            let text = entry
                .as_str()
                .ok_or_else(|| format!("deny_url entries must be strings, got {entry}"))?;
            if text.split_once("://").is_none_or(|(scheme, _)| scheme.is_empty()) {
                return Err(format!(
                    "deny_url takes URL prefixes with their scheme, like https://example.com, got {text:?}"
                ));
            }
            Ok(folded(text))
        })
        .collect()
}

/// Invariant: a scheme and a web host match case-blind, so a prefix and an address compare folded.
fn folded(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https") {
        return format!("{scheme}://{rest}");
    }
    let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    format!("{scheme}://{}{path}", host.to_ascii_lowercase())
}

impl Wall {
    /// Whether a tunnel to `host` could reach what `deny_url` walls. A tunnel shows no path, so an
    /// entry naming a path on the host closes the host, and a bare `https://` closes every host.
    pub fn denies_host(&self, host: &str) -> bool {
        self.deny_url.iter().any(|prefix| {
            let named = yi_types::url::url_authority(prefix).unwrap_or(prefix);
            bare_host(named).eq_ignore_ascii_case(host)
                || walls(prefix, &format!("https://{host}"))
                || walls(prefix, &format!("http://{host}"))
        })
    }

    /// Invariant: the resolver's refusal and the spawn brief both ask the wall whether it
    /// denies history, so no copy of the rule can tell a child what its wall then refuses.
    pub fn denies_history(&self) -> bool {
        self.deny_url
            .iter()
            .any(|url| url.starts_with("history://"))
    }

    /// Invariant: a child that holds any wall, a container or a checkout of its own shares no
    /// filesystem view with the parent, so the board is a path only the parent unpickles from.
    pub fn contained(&self) -> bool {
        !self.is_empty() || self.isolated || self.container.is_some()
    }

    /// Invariant: a child is denied all its parent is (plan section 7.6), and a launch wall's
    /// child meets [`Wall::launched`]'s check for the read entries it adds.
    pub fn under(mut self, parent: &Self) -> Result<Self, StoredRead> {
        let added = self.deny_read.iter().filter(|_| parent.binding.0);
        if let Some(refused) = added.into_iter().find_map(|entry| stored(entry)) {
            return Err(refused);
        }
        self.deny_write.extend(parent.deny_write.iter().cloned());
        self.deny_read.extend(parent.deny_read.iter().cloned());
        self.deny_url.extend(parent.deny_url.iter().cloned());
        self.isolated |= parent.isolated || parent.container.is_some();
        self.binding.0 |= parent.binding.0;
        self.table = parent.table;
        Ok(self)
    }

    /// Whether a person or a program set this wall at launch, through [`Wall::launched`].
    pub fn binding(&self) -> bool {
        self.binding.0
    }

    pub fn from_kwargs(kwargs: &Map<String, Value>, cwd: &Path) -> Result<Self, String> {
        Ok(Self {
            deny_write: parse_paths(kwargs.get("deny_write"), cwd, "deny_write")?,
            deny_read: parse_paths(kwargs.get("deny_read"), cwd, "deny_read")?,
            deny_url: parse_prefixes(kwargs.get("deny_url"))?,
            ..Self::default()
        })
    }

    pub fn is_empty(&self) -> bool {
        self.deny_write.is_empty() && self.deny_read.is_empty() && self.deny_url.is_empty()
    }

    /// Invariant: a lane or a fork is a copy of the checkout, so an entry under any of `roots`
    /// also names its path under every other, however a symlink or a relative path spelled it.
    #[must_use]
    pub fn across(mut self, roots: &[PathBuf]) -> Self {
        let roots: Vec<PathBuf> = roots.iter().map(|root| real(root)).collect();
        for list in [&mut self.deny_write, &mut self.deny_read] {
            let inside = |entry: PathBuf| -> Vec<PathBuf> {
                let rel = |root: &PathBuf| entry.strip_prefix(root).ok().map(Path::to_path_buf);
                roots.iter().filter_map(rel).collect()
            };
            let rels: Vec<PathBuf> = list.iter().flat_map(|entry| inside(real(entry))).collect();
            for path in rels
                .iter()
                .flat_map(|rel| roots.iter().map(move |root| root.join(rel)))
            {
                if !list.contains(&path) {
                    list.push(path);
                }
            }
        }
        self
    }

    /// The refusal for `name`, a repository path under `top`: a read meets `deny_read`, and a
    /// write meets both lists, as the tool seam's write check does.
    pub fn check_name(&self, verb: &str, top: &Path, name: &str, write: bool) -> Option<String> {
        let path = top.join(name);
        let lists = [
            (&self.deny_read, "deny_read"),
            (&self.deny_write, "deny_write"),
        ];
        let mut lists = lists.into_iter().take(1 + usize::from(write));
        let (list, kind) = lists.find(|(list, _)| yi_tools::walled(list, &path))?;
        let entry = list
            .iter()
            .find(|entry| yi_tools::walled(std::slice::from_ref(entry), &path));
        Some(self.refusal(verb, name, kind, entry.map_or(&path, |entry| entry)))
    }

    /// A launch wall's refusal names the entry and who set it; any other keeps the old sentence.
    pub(crate) fn refusal(&self, verb: &str, target: &str, kind: &str, entry: &Path) -> String {
        match self.binding.0 {
            true => format!(
                "Denied by the wall: `{verb}` would reach {target}, under this session's {kind} entry {}. {}",
                entry.display(),
                table::LAUNCHED
            ),
            false => yi_tools::wall_refusal(verb, target, kind),
        }
    }

    /// The one way a wall becomes a launch wall. Refused when a `deny_read` entry is or holds a
    /// path git already stores, since `git show` reads its bytes past any wall on the path.
    pub fn launched(mut self) -> Result<Self, StoredRead> {
        if let Some(refused) = self.deny_read.iter().find_map(|entry| stored(entry)) {
            return Err(refused);
        }
        self.binding = Launched(true);
        Ok(self)
    }

    /// Invariant: a fetch is read-only, so only [`Wall::deny_read`] maps into
    /// URL space — a read-walled path is also a walled `local://` URL.
    pub fn check_url(&self, url: &Url, workspace: &Path) -> Option<String> {
        let rendered = url.to_string();
        if let Some(hit) = self.url_entry(&rendered) {
            return Some(yi_tools::wall_refusal("fetch", hit, "deny_url"));
        }
        let raw = match url.scheme() {
            Scheme::Local => Path::new(url.path()),
            Scheme::Checkpoint => {
                Path::new(url.path().split_once('/').map_or("", |(_, path)| path))
            }
            Scheme::Mcp => {
                let (effect, lift) = (table::Effect::McpServer, table::LAUNCHED);
                return self.table.effect(effect, &rendered, self, lift).err();
            }
            Scheme::Kernel
            | Scheme::Plan
            | Scheme::Agent
            | Scheme::History
            | Scheme::User
            | Scheme::External(_) => return None,
        };
        let target = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            workspace.join(raw)
        };
        self.check_read_path(&target)
    }

    /// The `deny_url` entry that walls `address`, matched as a fetch's address is.
    pub fn url_entry(&self, address: &str) -> Option<&String> {
        let rendered = folded(address);
        // A `local://` address prints a space as `%20`, so a raw-space prefix walls it too.
        let walled = |prefix: &&String| {
            walls(prefix, &rendered) || walls(&prefix.replace(' ', "%20"), &rendered)
        };
        self.deny_url.iter().find(walled)
    }

    /// Invariant: the wall covers the path a read lands on, so a link out of one tree into a
    /// denied one is refused on the target.
    pub fn check_read_path(&self, path: &Path) -> Option<String> {
        self.deny_read
            .iter()
            .find(|denied| yi_tools::walled(std::slice::from_ref(denied), path))
            .map(|hit| yi_tools::wall_refusal("fetch", &hit.display().to_string(), "deny_read"))
    }

    /// Denies before the call runs, naming the path; not a sandbox, it stops an honest agent.
    pub fn check(
        &self,
        tool_name: &str,
        kind: ToolKind,
        args: &Map<String, Value>,
        cwd: &Path,
    ) -> Option<String> {
        let denied: Vec<&PathBuf> = if matches!(kind, ToolKind::Read) {
            self.deny_read.iter().collect()
        } else {
            self.deny_write
                .iter()
                .chain(self.deny_read.iter())
                .collect()
        };
        if denied.is_empty() {
            return None;
        }
        let list = |hit: &PathBuf| {
            let list = if self.deny_read.contains(hit) {
                "deny_read"
            } else {
                "deny_write"
            };
            self.refusal(tool_name, &hit.display().to_string(), list, hit)
        };
        let mut targets = crate::permission::extract_targets(tool_name, args, cwd);
        let rewrite = tool_name == "grep" && !matches!(kind, ToolKind::Read);
        if targets.is_empty() && rewrite {
            targets.push(cwd.to_path_buf());
        }
        if let Some(hit) = under(&targets, &denied) {
            return Some(list(hit));
        }
        let inside = |hit: &&&PathBuf| {
            let hit = yi_permission::lexical_normalize(hit);
            (targets.iter()).any(|root| hit.starts_with(yi_permission::lexical_normalize(root)))
        };
        if let Some(hit) = denied.iter().find(inside).filter(|_| rewrite) {
            return Some(list(hit));
        }
        let command = args.get("command").and_then(Value::as_str)?;
        if let Some(hit) = self
            .deny_read
            .iter()
            .find(|denied| command.contains(&denied.to_string_lossy().into_owned()))
        {
            return Some(list(hit));
        }
        let written: Vec<PathBuf> = yi_permission::write_targets(command)
            .iter()
            .map(|raw| yi_permission::resolve_target(raw, cwd))
            .collect();
        let walled: Vec<&PathBuf> = self.deny_write.iter().collect();
        (!matches!(kind, ToolKind::Read))
            .then(|| under(&written, &walled))
            .flatten()
            .map(list)
    }
}

/// The path as the disk spells it: its deepest existing ancestor resolved, the rest kept, so an
/// entry not yet created still maps from `/tmp` to the `/private/tmp` git reports.
pub(crate) fn real(path: &Path) -> PathBuf {
    let path = yi_permission::lexical_normalize(path);
    let resolved = |head: &Path| {
        let (real, rest) = (
            std::fs::canonicalize(head).ok()?,
            path.strip_prefix(head).ok()?,
        );
        Some(match rest.as_os_str().is_empty() {
            true => real,
            false => real.join(rest),
        })
    };
    path.ancestors().find_map(resolved).unwrap_or(path)
}

/// A `deny_read` entry a launch wall cannot hold: git's store has the bytes it walls.
#[derive(Debug, thiserror::Error)]
#[error(
    "deny_read cannot wall {path}: {why}, so `git show` or `git cat-file` reads its bytes past any wall on the path. Untrack it, then clear git's store of it with `git reflog expire --expire=now --all` and `git gc --prune=now` (its current bytes, the history and the reflog are searched; an older version left dangling is not); or wall it with deny_write"
)]
pub struct StoredRead {
    path: String,
    why: String,
}

/// The most files under one walled folder whose bytes a launch is checked against the store for.
const STORE_FILES_MAX: usize = 4096;

/// Whether git stores `entry` or a path under it: in the index, any commit, the reflog, or as the
/// bytes it holds now. Outside any repository means no `.git` above it, never a git error.
fn stored(entry: &Path) -> Option<StoredRead> {
    let entry = real(entry);
    let refuse = |why: String| {
        Some(StoredRead {
            path: entry.display().to_string(),
            why,
        })
    };
    let dir = entry.ancestors().find(|dir| dir.is_dir())?;
    if !(dir.ancestors()).any(|at| at.join(".git").symlink_metadata().is_ok()) {
        return None;
    }
    let git = |at: &Path, args: &[&str]| crate::lane::git(at, args).map_err(|e| e.to_string());
    let top = match git(dir, &["rev-parse", "--show-toplevel"]) {
        Ok(top) => real(Path::new(top.trim())),
        Err(said) => return refuse(format!("git could not name its repository ({said})")),
    };
    let Ok(rel) = entry.strip_prefix(&top) else {
        return refuse(format!(
            "it lies outside the repository git names, {}",
            top.display()
        ));
    };
    let rel = rel.to_string_lossy();
    let spec = format!(":(literal,top){}", if rel.is_empty() { "." } else { &rel });
    let asks = [
        (
            vec!["ls-files", "-z", "--", spec.as_str()],
            "it is tracked in the index",
        ),
        (
            vec![
                "log",
                "--all",
                "--reflog",
                "-1",
                "--format=%H",
                "--",
                spec.as_str(),
            ],
            "a commit or the reflog holds it",
        ),
    ];
    for (args, why) in asks {
        match git(&top, &args) {
            Ok(found) if found.trim().is_empty() => {}
            Ok(_) => return refuse(why.to_owned()),
            Err(said) => return refuse(format!("git could not say whether it stores it ({said})")),
        }
    }
    let mut files = Vec::new();
    let mut walk = vec![entry.clone()];
    while let Some(at) = walk.pop() {
        let Ok(meta) = at.symlink_metadata() else {
            continue;
        };
        if meta.is_dir() {
            let listed = std::fs::read_dir(&at).into_iter().flatten().flatten();
            walk.extend(listed.map(|item| item.path()));
        } else if meta.is_file() {
            files.push(at);
        }
        if files.len().saturating_add(walk.len()) > STORE_FILES_MAX {
            return refuse(format!(
                "it holds more than {STORE_FILES_MAX} files, past what a launch checks git's store for"
            ));
        }
    }
    files.iter().find_map(|file| {
        let file = file.to_string_lossy();
        let hash = git(&top, &["hash-object", "--", &file]).ok()?;
        git(&top, &["cat-file", "-e", hash.trim()]).ok()?;
        refuse(format!(
            "git's store holds its bytes, from an add since undone ({file})"
        ))
    })
}

fn under<'a>(targets: &[PathBuf], denied: &[&'a PathBuf]) -> Option<&'a PathBuf> {
    denied.iter().copied().find(|denied| {
        (targets.iter()).any(|target| yi_tools::walled(std::slice::from_ref(*denied), target))
    })
}

/// Incident: a raw prefix walled every address beginning with it, so `plan://secret` refused
/// `plan://secretary`. The match ends at the entry, a path separator, a query or a fragment.
fn walls(prefix: &str, rendered: &str) -> bool {
    let Some(rest) = rendered.strip_prefix(prefix) else {
        return false;
    };
    rest.is_empty() || prefix.ends_with('/') || rest.starts_with(['/', '#', '?'])
}

/// A tunnel is opened for a bare host name, so a wall entry that spells a port closes that host.
fn bare_host(authority: &str) -> &str {
    match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => host,
        _ => authority,
    }
}
