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
/// A wall set at launch, with the read entries its store check judged: only [`Wall::launched`]
/// or a launched parent makes one, since no code outside this crate can build it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launched(
    Option<std::sync::Arc<Vec<PathBuf>>>,
    Option<std::sync::Arc<Given>>,
);

/// What a session journals: the write and read entries as the launch gave them, before
/// [`Wall::across`] mapped any copy, and the scope relative to the repository's top.
type Given = (Vec<PathBuf>, Vec<PathBuf>, Vec<String>);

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
        (self.deny_url.iter().filter_map(|url| network_host(url)))
            .any(|named| named.is_empty() || named.eq_ignore_ascii_case(host))
    }

    /// Whether a network entry may name this machine: `localhost`, a `.localhost` or
    /// `.localdomain` name, or any address, which loopback reaches with no proxy between.
    pub fn names_loopback(&self) -> bool {
        let local = |name: &str| {
            name == "localhost" || name.ends_with(".localhost") || name.ends_with(".localdomain")
        };
        (self.deny_url.iter().filter_map(|url| network_host(url))).any(|host| {
            (yi_types::egress::Domain::parse(host).ok()).is_none_or(|name| local(name.as_str()))
        })
    }

    /// Whether `deny_url` has an entry whose scheme reaches a host on the network.
    pub fn walls_network(&self) -> bool {
        self.deny_url.iter().any(|url| network_host(url).is_some())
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
    pub fn under(mut self, parent: &Self) -> Result<Self, Unlaunchable> {
        if parent.binding() {
            self.unlaunchable()?;
        }
        let mut judged = self.deny_read.clone();
        judged.extend(
            parent
                .binding
                .0
                .iter()
                .flat_map(|judged| judged.iter().cloned()),
        );
        self.deny_write.extend(parent.deny_write.iter().cloned());
        self.deny_read.extend(parent.deny_read.iter().cloned());
        self.deny_url.extend(parent.deny_url.iter().cloned());
        self.isolated |= parent.isolated || parent.container.is_some();
        if parent.binding() {
            self.binding = Launched(Some(std::sync::Arc::new(judged)), None);
        }
        self.table = parent.table;
        Ok(self)
    }

    /// Yi's own stores, which hold no file of a repository, added as read entries a launch check
    /// counts as judged.
    pub(crate) fn reading_none_of(mut self, stores: impl IntoIterator<Item = PathBuf>) -> Self {
        let added: Vec<PathBuf> = stores.into_iter().collect();
        if let Some(judged) = &self.binding.0 {
            let judged = judged.iter().chain(&added).cloned().collect();
            self.binding = Launched(Some(std::sync::Arc::new(judged)), self.binding.1.clone());
        }
        self.deny_read.extend(added);
        self
    }

    /// Whether a person or a program set this wall at launch, through [`Wall::launched`].
    pub fn binding(&self) -> bool {
        self.binding.0.is_some()
    }

    /// A launch wall's read entry its store check never judged, as a literal that edited
    /// `deny_read` after [`Wall::launched`] makes; every call such a wall gates is refused.
    pub(crate) fn unjudged(&self) -> Option<&PathBuf> {
        let judged = self.binding.0.as_ref()?;
        self.deny_read.iter().find(|entry| !judged.contains(entry))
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
        let whole = self.binding() && self.unjudged().is_none();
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
        if whole {
            let given = self.binding.1.clone();
            self.binding = Launched(Some(std::sync::Arc::new(self.deny_read.clone())), given);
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
        match self.binding() {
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
    pub fn launched(self) -> Result<Self, Unlaunchable> {
        self.launched_across(&[])
    }

    /// [`Wall::launched`] for a session working across `roots`: every copy [`Wall::across`]
    /// maps an entry to is judged, while the entries as given are what the session journals.
    pub fn launched_across(self, roots: &[PathBuf]) -> Result<Self, Unlaunchable> {
        let given = (self.deny_write.clone(), self.deny_read.clone(), Vec::new());
        let mut wall = self.across(roots).in_every_copy(None);
        wall.unlaunchable()?;
        let judged = Some(std::sync::Arc::new(wall.deny_read.clone()));
        wall.binding = Launched(judged, Some(std::sync::Arc::new(given)));
        Ok(wall)
    }

    /// This launch wall held in every working copy of each repository its entries lie in, read
    /// off the disk now, so a lane slot or fork tree made since launch is walled (#2589).
    #[must_use]
    pub(crate) fn everywhere(self, pool: Option<&(PathBuf, Vec<PathBuf>)>) -> Self {
        match self.binding() {
            true => self.in_every_copy(pool),
            false => self,
        }
    }

    /// Each entry mapped into its repository's main checkout and linked worktrees, and into a
    /// lane pool's slot folders, made or not, where `pool` names that repository's checkout.
    fn in_every_copy(mut self, pool: Option<&(PathBuf, Vec<PathBuf>)>) -> Self {
        let mut repos: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
        for entry in self.deny_write.iter().chain(&self.deny_read) {
            let Some((main, copies)) = copies_of(entry) else {
                continue;
            };
            if repos.iter().all(|(known, _)| *known != main) {
                let slots = pool.filter(|(repo, _)| real(repo) == main);
                let slots = slots
                    .into_iter()
                    .flat_map(|(_, slots)| slots.iter().cloned());
                repos.push((main, copies.into_iter().chain(slots).collect()));
            }
        }
        for (_, copies) in repos {
            self = self.across(&copies);
        }
        self
    }

    /// [`Wall::fence`] after [`Wall::everywhere`], asking `pool` for the lane slots only when
    /// this is a launch wall, so an unwalled start runs no git for it.
    pub(crate) fn fence_at(
        &self,
        profile: &mut yi_tools::Sandbox,
        pool: impl FnOnce() -> Option<(PathBuf, Vec<PathBuf>)>,
    ) {
        let pool = self.binding().then(pool).flatten();
        self.clone().everywhere(pool.as_ref()).fence(profile);
    }

    /// Adds this wall's entries to a contained command's profile: a write entry is denied and
    /// refused at the write, a read entry denied to reads.
    pub(crate) fn fence(&self, profile: &mut yi_tools::Sandbox) {
        profile.deny_write.extend_from_slice(&self.deny_write);
        profile.walled.extend_from_slice(&self.deny_write);
        profile.deny_read.extend_from_slice(&self.deny_read);
    }

    /// The write scope this session journals, relative to the repository's top.
    #[must_use]
    pub fn journaling(mut self, scope: Vec<String>) -> Self {
        let held = self.binding.1.as_deref().cloned();
        let (write, read, _) = held.unwrap_or_default();
        self.binding.1 = Some(std::sync::Arc::new((write, read, scope)));
        self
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

/// The main checkout of the repository `entry` lies in, the key its copies are grouped by, and
/// every working copy of it.
fn copies_of(entry: &Path) -> Option<(PathBuf, Vec<PathBuf>)> {
    let (common, copies) = yi_permission::worktrees(&real(entry))?;
    Some((real(common.parent()?), copies))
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

/// Invariant: a session's narrowing is every launch record folded, never the last: deny
/// entries are their union and the scope the narrowest set, so an older build's record sheds none.
pub fn launch_record<'a>(
    entries: impl IntoIterator<Item = &'a yi_types::entry::Entry>,
) -> Result<Option<yi_types::permission::LaunchWallRecord>, String> {
    use yi_types::entry::{CustomRecord, Entry};
    use yi_types::permission::LaunchWallRecord;
    let mut held: Option<(LaunchWallRecord, String)> = None;
    for entry in entries {
        let Entry::Custom {
            id,
            custom_type,
            data,
            ..
        } = entry
        else {
            continue;
        };
        if custom_type != LaunchWallRecord::TYPE {
            continue;
        }
        let read = serde_json::from_value::<LaunchWallRecord>(data.clone().unwrap_or_default());
        let next = read.map_err(|why| {
            format!("this session holds a launch narrowing record that does not read (entry {id}: {why}), so it is refused rather than reopened without it")
        })?;
        if let Some(field) = next.extra.keys().next() {
            return Err(format!(
                "this session holds a launch narrowing record with a field this build does not know (`{field}`, entry {id}): a newer Yi set a narrowing this build cannot hold, so it is refused rather than reopened without it"
            ));
        }
        held = Some(match held {
            None => (next, id.clone()),
            Some((held, from)) => {
                let narrows = !next.scope.is_empty();
                let folded = fold(held, next).map_err(|scope| {
                    format!("this session holds launch narrowing records whose scopes do not nest (entry {from}, then entry {id}: {scope}), so it is refused rather than reopened under either")
                })?;
                (folded, if narrows { id.clone() } else { from })
            }
        });
    }
    Ok(held.map(|(held, _)| held))
}

fn fold(
    mut held: yi_types::permission::LaunchWallRecord,
    next: yi_types::permission::LaunchWallRecord,
) -> Result<yi_types::permission::LaunchWallRecord, String> {
    for (list, more) in [
        (&mut held.deny_write, next.deny_write),
        (&mut held.deny_read, next.deny_read),
        (&mut held.deny_url, next.deny_url),
    ] {
        for entry in more {
            if !list.contains(&entry) {
                list.push(entry);
            }
        }
    }
    held.scope = kept_scope(&held.scope, &next.scope).map_err(|_| {
        format!(
            "{} is not inside {}",
            next.scope.join(", "),
            held.scope.join(", ")
        )
    })?;
    held.extra.extend(next.extra);
    Ok(held)
}

/// Invariant: a fork carries the narrowing in force in its source, whatever entry it forks at,
/// so no fork reopens wider than the session it came from.
pub fn fork_narrowed<R: yi_session::SessionRepo + ?Sized>(
    repo: &mut R,
    source: &str,
    scope: &yi_session::ForkScope,
    options: yi_session::CreateOptions,
) -> Result<yi_session::SharedSession, yi_session::SessionError> {
    let opened = repo.open(source)?;
    let held = launch_record(yi_session::lock_session(&opened).entries());
    let held = held.map_err(yi_session::SessionError::Refused)?;
    let fork = repo.fork(source, scope, options)?;
    if let Some(held) = held {
        yi_session::lock_session(&fork).append_custom_record(&held)?;
    }
    Ok(fork)
}

/// Invariant: a launch scope only narrows. A reopen's glob is kept when it is a journaled glob
/// or names paths under one (`D` and `D/**` cover `D/...`); `Err` names the globs that widen.
pub fn kept_scope(journaled: &[String], given: &[String]) -> Result<Vec<String>, String> {
    let bare = |glob: &String| {
        let mut glob = glob.as_str();
        while let Some(rest) = glob.strip_prefix("./") {
            glob = rest;
        }
        glob.to_owned()
    };
    let (journaled, given): (Vec<String>, Vec<String>) = (
        journaled.iter().map(bare).collect(),
        given.iter().map(bare).collect(),
    );
    if journaled.is_empty() || given.is_empty() {
        return Ok([journaled, given].concat());
    }
    // Incident: `notes/{a,..}` passed a `/`-only `..` check and locked the session to it.
    let climbs = |glob: &String| glob.split(['/', ',', '{', '}']).any(|part| part == "..");
    let inside = |glob: &&String| {
        let under = |held: &String| {
            let stem = held.strip_suffix("/**").unwrap_or(held);
            glob.strip_prefix(stem).unwrap_or_default().starts_with('/')
        };
        journaled.contains(glob) || (!climbs(glob) && journaled.iter().any(under))
    };
    let wider: Vec<String> = given.iter().filter(|glob| !inside(glob)).cloned().collect();
    if wider.is_empty() {
        return Ok(given);
    }
    Err(format!(
        "this session's narrowing holds --scope {}, and this reopen's --scope widens it: {}. A session's narrowing holds for its life; start a new session to work wider",
        journaled.join(", "),
        wider.join(", ")
    ))
}

/// Each journaled entry `wall` and `scope` leave unheld, as the flag and value that hold it.
pub fn unheld(
    record: &yi_types::permission::LaunchWallRecord,
    wall: &Wall,
    scope: &[String],
) -> Vec<(&'static str, String)> {
    let paths = |flag: &'static str, given: &[String], held: &[PathBuf]| -> Vec<_> {
        let open = |entry: &&String| !yi_tools::walled(held, Path::new(entry.as_str()));
        (given.iter().filter(open))
            .map(|entry| (flag, entry.clone()))
            .collect()
    };
    let mut missing = paths("deny-write", &record.deny_write, &wall.deny_write);
    missing.extend(paths("deny-read", &record.deny_read, &wall.deny_read));
    let urls = record
        .deny_url
        .iter()
        .filter(|url| wall.url_entry(url).is_none());
    missing.extend(urls.map(|url| ("deny-url", url.clone())));
    if scope.is_empty() {
        missing.extend(record.scope.iter().map(|glob| ("scope", glob.clone())));
    }
    missing
}

/// `--deny-read /p, --scope g`: the flags that would hold `entries`.
pub fn flags(entries: &[(&str, String)]) -> String {
    let shown: Vec<String> = (entries.iter())
        .map(|(flag, value)| format!("--{flag} {value}"))
        .collect();
    shown.join(", ")
}

/// The record a new session journals for `wall` before anything else is written to it.
#[must_use]
pub fn launch_record_now(wall: &Wall) -> Option<yi_types::permission::LaunchWallRecord> {
    journal(wall, std::iter::empty()).ok().flatten()
}

/// Invariant: a session launched narrowed is never reopened wider: each journaled entry walled
/// again and each scope glob kept or narrowed, or refused naming them. `Some` is to append.
pub(crate) fn journal<'a>(
    wall: &Wall,
    entries: impl IntoIterator<Item = &'a yi_types::entry::Entry>,
) -> Result<Option<yi_types::permission::LaunchWallRecord>, yi_session::SessionError> {
    use yi_types::permission::LaunchWallRecord;
    let refused = |why: String| yi_session::SessionError::Refused(why);
    let held = launch_record(entries).map_err(refused)?;
    let shown = |paths: &[PathBuf]| -> Vec<String> {
        paths
            .iter()
            .map(|path| path.display().to_string())
            .collect()
    };
    let given = wall.binding.1.as_deref();
    let launch = |(w, r, s): &Given| (w.clone(), r.clone(), s.clone());
    let unjournaled = || (wall.deny_write.clone(), wall.deny_read.clone(), Vec::new());
    let (write, read, scope) = given.map_or_else(unjournaled, launch);
    let (write, read, scope) = (&write, &read, &scope[..]);
    let now = (wall.binding() || !scope.is_empty()).then(|| LaunchWallRecord {
        deny_write: shown(write),
        deny_read: shown(read),
        deny_url: wall.deny_url.clone(),
        scope: scope.to_vec(),
        extra: held
            .as_ref()
            .map(|held| held.extra.clone())
            .unwrap_or_default(),
    });
    let Some(held) = held else {
        return Ok(now);
    };
    kept_scope(&held.scope, scope).map_err(refused)?;
    let missing = unheld(&held, wall, scope);
    if !missing.is_empty() {
        return Err(refused(format!(
            "this session holds a launch narrowing, and this reopen holds less of it: {}. Reopen it with `yi ask` or `yi acp` (the SDK), which keep it; this mode cannot hold it",
            flags(&missing)
        )));
    }
    Ok(now.filter(|now| *now != held))
}

/// Why a wall cannot be set at launch: an entry the check behind it could not hold.
#[derive(Debug, thiserror::Error)]
pub enum Unlaunchable {
    #[error(transparent)]
    Stored(#[from] StoredRead),
    #[error(
        "deny_url cannot wall {0}: its host is not plain ASCII letters, digits, hyphens and dots, and the proxy compares the name a client sends, which is never spelled that way; write the name's xn-- (punycode) form, with no percent escapes"
    )]
    Host(String),
    #[error(
        "deny_write cannot wall {0} on this machine: it is inside git's own directory, and Linux's sandbox can only grant, so git could create none of its working files there (index.lock, ORIG_HEAD, COMMIT_EDITMSG) and every git add, commit or checkout in the sandbox would fail; git's hooks and config are already kept from contained writes, so wall a path outside .git"
    )]
    GitDir(String),
}

/// Invariant: a sandbox that only grants (Linux) walls an entry by granting its folders one child at
/// a time, which inside a git directory leaves git no file it can create; Seatbelt denies the entry.
pub fn walls_git_dir(entry: &Path, grants_only: bool) -> bool {
    let git = |path: &Path| path.components().any(|part| part.as_os_str() == ".git");
    grants_only && (git(entry) || git(&real(entry)))
}

impl Wall {
    fn unlaunchable(&self) -> Result<(), Unlaunchable> {
        let grants_only = cfg!(target_os = "linux");
        if let Some(entry) =
            (self.deny_write.iter()).find(|entry| walls_git_dir(entry, grants_only))
        {
            return Err(Unlaunchable::GitDir(entry.display().to_string()));
        }
        if let Some(refused) = self.deny_read.iter().find_map(|entry| stored(entry)) {
            return Err(refused.into());
        }
        let plain = |host: &str| {
            let address = host.strip_prefix('[').and_then(|v6| v6.strip_suffix(']'));
            let address = address.is_some_and(|v6| {
                v6.bytes()
                    .all(|b| b.is_ascii_hexdigit() || b".:".contains(&b))
            });
            address
                || host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b))
        };
        match (self.deny_url.iter()).find(|url| network_host(url).is_some_and(|host| !plain(host)))
        {
            Some(entry) => Err(Unlaunchable::Host(entry.clone())),
            None => Ok(()),
        }
    }
}

/// The host an entry reaches on the network, its userinfo, port and trailing dot dropped; `None`
/// for Yi's own schemes, which name a store, and an empty host only for a bare web scheme.
fn network_host(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once("://")?;
    let own = (format!("{scheme}://x").parse::<Url>()).is_ok_and(|url| match url.scheme() {
        Scheme::External(name) => crate::fetch::OWN_SCHEMES.contains(&name.as_str()),
        _ => true,
    });
    let host = bare_host(yi_types::url::url_authority(url).filter(|_| !own)?);
    let web = ["http", "https", "ws", "wss"];
    let web = web.iter().any(|web| scheme.eq_ignore_ascii_case(web));
    Some(host.strip_suffix('.').unwrap_or(host)).filter(|host| web || !host.is_empty())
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
                "--full-history",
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
    let (files, total) = files_under(&entry);
    if total > STORE_FILES_MAX {
        return refuse(format!(
            "it holds {total} files and a launch checks git's store for at most {STORE_FILES_MAX} under one entry (STORE_FILES_MAX), so 0 of {total} were checked; wall a narrower folder, or protect this one with deny_write"
        ));
    }
    if files.is_empty() {
        return None;
    }
    let listed: Vec<String> = files
        .iter()
        .map(|file| file.to_string_lossy().into_owned())
        .collect();
    if listed.iter().any(|file| file.contains('\n')) {
        return refuse(
            "a file under it has a newline in its name, which the store check cannot pass to git"
                .to_owned(),
        );
    }
    let fed = |args: &[&str], input: String| {
        crate::lane::git_fed(&top, args, &input).map_err(|e| e.to_string())
    };
    let checked = fed(&["hash-object", "--stdin-paths"], listed.join("\n"))
        .and_then(|hashes| fed(&["cat-file", "--batch-check"], hashes));
    let checked = match checked {
        Ok(checked) => checked,
        Err(said) => {
            return refuse(format!(
                "git could not check its bytes against the store ({said})"
            ));
        }
    };
    let held = (checked.lines().zip(&listed)).find(|(row, _)| !row.ends_with(" missing"));
    held.and_then(|(_, file)| {
        refuse(format!(
            "git's store holds its bytes, from an add since undone ({file})"
        ))
    })
}

/// Incident: a hard link to a walled file is a second name the path tests miss, so a fork copied
/// it and a snapshot stored it. The names under `top`, tracked or not, that are one of these files.
pub(crate) fn other_names(top: &Path, entries: &[PathBuf]) -> Result<Vec<String>, String> {
    use std::os::unix::fs::MetadataExt;
    let id = |meta: &std::fs::Metadata| (meta.dev(), meta.ino());
    let linked: Vec<(u64, u64)> = (entries.iter().flat_map(|entry| files_under(entry).0))
        .filter_map(|file| file.symlink_metadata().ok().filter(|meta| meta.nlink() > 1))
        .map(|meta| id(&meta))
        .collect();
    if linked.is_empty() {
        return Ok(Vec::new());
    }
    let args = [
        "ls-files",
        "-z",
        "--full-name",
        "--cached",
        "--others",
        "--exclude-standard",
    ];
    let listed = crate::lane::git(top, &args).map_err(|e| {
        format!("a walled file has another name, and git could not list the candidates: {e}")
    })?;
    let same = |name: &&str| {
        (top.join(name).symlink_metadata()).is_ok_and(|meta| linked.contains(&id(&meta)))
    };
    let names = listed
        .split('\0')
        .filter(|name| !name.is_empty())
        .filter(same);
    Ok(names.map(str::to_owned).collect())
}

/// Every non-empty regular file at or under `entry`, links never followed, and how many files
/// there are in all: an empty file has no bytes to leak, and every empty file shares one blob.
fn files_under(entry: &Path) -> (Vec<PathBuf>, usize) {
    let (mut files, mut total, mut walk) = (Vec::new(), 0_usize, vec![entry.to_path_buf()]);
    while let Some(at) = walk.pop() {
        let Ok(meta) = at.symlink_metadata() else {
            continue;
        };
        if meta.is_dir() {
            let listed = std::fs::read_dir(&at).into_iter().flatten().flatten();
            walk.extend(listed.map(|item| item.path()));
        } else if meta.is_file() {
            total = total.saturating_add(1);
            if meta.len() > 0 && total <= STORE_FILES_MAX {
                files.push(at);
            }
        }
    }
    (files, total)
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

#[cfg(test)]
mod tests {
    use super::Wall;
    use std::path::{Path, PathBuf};

    fn git(at: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
        let who = ["-c", "user.name=t", "-c", "user.email=t@t"];
        Ok(crate::lane::git(at, &[&who[..], args].concat())?)
    }

    fn covers(grants: &[PathBuf], path: &Path) -> bool {
        grants.iter().any(|grant| path.starts_with(grant))
    }

    /// Dies with a launch wall's copies read once at launch, on the forge's layout (the home and
    /// the repository inside the temp folder): a fork tree added since, and a lane slot not yet
    /// made, went unwalled for the tools and for the profile a contained command runs under.
    #[test]
    fn a_launch_wall_names_every_copy_as_the_disk_stands() -> Result<(), Box<dyn std::error::Error>>
    {
        let made = std::env::temp_dir().join(format!("yi-wall-every-{}", std::process::id()));
        let repo = made.join("run/project");
        std::fs::create_dir_all(&repo)?;
        let (repo, home) = (repo.canonicalize()?, made.canonicalize()?.join("run/home"));
        git(&repo, &["init", "-q", "-b", "main"])?;
        std::fs::write(repo.join("deploy.yml"), "kept\n")?;
        git(&repo, &["add", "deploy.yml"])?;
        git(&repo, &["commit", "-qm", "deploy"])?;
        let (lanes, kid) = (home.join(".yi/lanes/pool"), home.join(".yi/forks/kid"));
        let add = |tree: &Path, branch: &str| {
            let at = tree.display().to_string();
            git(&repo, &["worktree", "add", "-q", "-b", branch, &at])
        };
        add(&lanes.join("0"), "t/0")?;
        let given = serde_json::json!({"deny_read": ["secrets.env"], "deny_write": ["deploy.yml"]});
        let given = given.as_object().cloned().unwrap_or_default();
        let wall = Wall::from_kwargs(&given, &repo)?.launched()?;
        let launched = wall.deny_write.contains(&lanes.join("0/deploy.yml"));
        add(&kid, "t/kid")?;
        let pool = (repo.clone(), vec![lanes.join("0"), lanes.join("1")]);
        let now = wall.clone().everywhere(Some(&pool));
        let unbound = Wall::from_kwargs(&given, &repo)?;
        let still = unbound.clone().everywhere(Some(&pool)) == unbound;
        let mut profile = yi_tools::Sandbox::for_workspace(&repo, &home, None);
        profile.writable.push(made.canonicalize()?);
        now.fence(&mut profile);
        let (writes, reads) = (profile.write_grants(None), profile.read_grants(None));
        std::fs::remove_dir_all(&made)?;
        assert!(
            launched,
            "the launch missed a slot it could see: {:?}",
            wall.deny_write
        );
        for tree in [&kid, &lanes.join("1")] {
            assert!(
                now.deny_read.contains(&tree.join("secrets.env")),
                "{:?}",
                now.deny_read
            );
            assert!(
                now.deny_write.contains(&tree.join("deploy.yml")),
                "{:?}",
                now.deny_write
            );
        }
        assert!(!wall.deny_write.contains(&kid.join("deploy.yml")));
        assert!(still, "a wall no launch set was mapped");
        assert!(!covers(&writes, &kid.join("deploy.yml")), "{writes:?}");
        assert!(!covers(&reads, &kid.join("secrets.env")), "{reads:?}");
        // Invariant: on Linux a folder holding a walled copy is granted child by child, so
        // the existing file stays writable and a new direct child of the fork tree does not.
        assert!(covers(&writes, &kid.join(".git")), "{writes:?}");
        assert!(!covers(&writes, &kid.join("new.txt")), "{writes:?}");
        Ok(())
    }
}
