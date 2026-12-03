//! A write scope held against a contained process: the tree and its git dirs take no write but
//! under a folder a scope names whole (#2587).

use std::path::{Path, PathBuf};

use super::{Sandbox, SandboxRefusal, require_not, resolve_aliases};

/// Invariant: a glob opens a folder to a contained process only when it names everything under
/// it (`docs`, `docs/`, `docs/**`); a sandbox rule names folders, so `src/*.rs` opens none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub globs: Vec<String>,
    pub held: Vec<PathBuf>,
    pub open: Vec<PathBuf>,
    /// The shared package caches, read-only under a scope: a build on the host runs what they hold.
    pub caches: Vec<PathBuf>,
}

/// The folder `glob` names whole, relative to the tree; `Some("")` is the tree itself, which only
/// `**` names. Invariant: `.`, `..` or an empty part names a folder the write gate never matches.
fn whole(glob: &str) -> Option<&str> {
    if glob == "**" {
        return Some("");
    }
    let head = glob.strip_suffix("/**").unwrap_or(glob);
    let head = head.strip_suffix('/').unwrap_or(head);
    let plain = (head.split('/')).all(|part| !matches!(part, "" | "." | ".."));
    (plain && !head.contains(['*', '?', '[', ']', '{', '}', '\\'])).then_some(head)
}

/// Incident: a scope folder planted as a link opened where it led, `.` opening the whole tree.
/// Invariant: a folder opens only while it is a real directory and no part below `tree` is a link.
fn real_dir(tree: &Path, head: &str) -> bool {
    let mut at = tree.to_path_buf();
    (head.split('/')).all(|part| {
        at.push(part);
        std::fs::symlink_metadata(&at).is_ok_and(|meta| meta.is_dir())
    })
}

fn under(path: &Path, dirs: &[PathBuf]) -> bool {
    (dirs.iter()).any(|dir| {
        path.starts_with(resolve_aliases(dir))
            || path.starts_with(yi_permission::resolve_links(dir))
    })
}

impl Sandbox {
    /// This profile with `tree` and its git dirs closed to writes but for the folders `globs` name
    /// whole; a later tree joins the scope already held. A glob naming the whole tree changes nothing.
    #[must_use]
    pub fn scoped(mut self, tree: &Path, globs: &[String]) -> Self {
        if globs.is_empty() || globs.iter().any(|glob| whole(glob) == Some("")) {
            return self;
        }
        let open = (globs.iter().filter_map(|glob| whole(glob)))
            .filter(|head| real_dir(tree, head))
            .map(|head| tree.join(head));
        let gits = yi_permission::git_dirs(tree);
        // Invariant: a root the profile already grants inside the tree (a session store or a
        // kernel's dir placed there) stays open; one added later, an approval's, does not.
        let granted: Vec<PathBuf> = (self.writable.iter())
            .filter(|root| root.starts_with(tree) && *root != tree)
            .filter(|root| !gits.iter().any(|git| root.starts_with(git)))
            .cloned()
            .collect();
        if let Some(home) = std::env::var_os("HOME") {
            self = self.caches_held(Path::new(&home), globs);
        }
        let scope = self.scope_entry(globs);
        scope.held.push(tree.to_path_buf());
        scope.held.extend(gits);
        scope.open.extend(open.chain(granted));
        self
    }

    /// This profile with the shared package caches `home` holds read-only under `globs`, its tree
    /// left as it is: a scoped holder's child syncs its own tree but poisons no cache (#2587).
    #[must_use]
    pub fn caches_held(mut self, home: &Path, globs: &[String]) -> Self {
        if globs.is_empty() || globs.iter().any(|glob| whole(glob) == Some("")) {
            return self;
        }
        let caches = Self::cache_roots(home);
        let scope = self.scope_entry(globs);
        scope.held.extend(caches.iter().cloned());
        scope.caches.extend(caches);
        self
    }

    fn scope_entry(&mut self, globs: &[String]) -> &mut Scope {
        self.scope.get_or_insert_with(|| Scope {
            globs: globs.to_vec(),
            held: Vec::new(),
            open: Vec::new(),
            caches: Vec::new(),
        })
    }

    /// The `-D` bindings [`Sandbox::scope_policy`] names, each folder as spelled and resolved.
    pub(super) fn scope_params(&self) -> Vec<(String, PathBuf)> {
        let held = (self.scope.iter()).flat_map(|scope| scope.held.iter().enumerate());
        let open = (self.scope.iter()).flat_map(|scope| scope.open.iter().enumerate());
        (held
            .map(|at| ("HELD", at))
            .chain(open.map(|at| ("OPEN", at))))
        .flat_map(|(kind, (index, dir))| {
            [
                (format!("SCOPE_{kind}_{index}"), resolve_aliases(dir)),
                (
                    format!("SCOPE_{kind}_{index}_RESOLVED"),
                    yi_permission::resolve_links(dir),
                ),
            ]
        })
        .collect()
    }

    /// Seatbelt's rules for the scope: every held root denied but its open folders, and an open
    /// folder kept from being moved or removed, which would carry the scope out of the tree.
    pub(super) fn scope_policy(&self) -> Vec<String> {
        let Some(scope) = &self.scope else {
            return Vec::new();
        };
        let keys = |kind: &str, index: usize| {
            [
                format!("SCOPE_{kind}_{index}"),
                format!("SCOPE_{kind}_{index}_RESOLVED"),
            ]
        };
        let open = require_not((0..scope.open.len()).flat_map(|index| keys("OPEN", index)));
        let held = (0..scope.held.len()).map(|index| {
            let [key, resolved] = keys("HELD", index);
            format!(
                "(deny file-write* (require-all (require-any (subpath (param \"{key}\")) (subpath (param \"{resolved}\"))){open}))"
            )
        });
        // Nothing but the real directory itself may stand at an open folder's own path.
        let anchored = (0..scope.open.len()).flat_map(|index| keys("OPEN", index)).map(|key| {
            format!(
                "(deny file-write-unlink (require-all (literal (param \"{key}\")) (vnode-type DIRECTORY)))\n(deny file-write* (require-all (literal (param \"{key}\")) (require-not (vnode-type DIRECTORY))))"
            )
        });
        held.chain(anchored).collect()
    }

    /// Whether the write scope alone refuses a write at `path`.
    #[must_use]
    pub fn scope_refuses(&self, path: &Path) -> bool {
        let path = resolve_aliases(path);
        (self.scope.as_ref())
            .is_some_and(|scope| under(&path, &scope.held) && !under(&path, &scope.open))
    }

    /// The hint a write the scope refused carries in place of the sandbox's own, naming the scope.
    #[must_use]
    pub fn scope_hint(&self, refusal: &SandboxRefusal) -> Option<String> {
        let (SandboxRefusal::Path(path), Some(scope)) = (refusal, &self.scope) else {
            return None;
        };
        let globs = scope.globs.join(", ");
        if under(&resolve_aliases(path), &scope.caches) {
            return Some(format!(
                "next: the sandbox refused writing `{}`: this run's write scope ({globs}) keeps the shared package caches read-only, since a build on the host runs what they hold, so a scoped build cannot download a new dependency. Do not retry; say in your answer which dependency it needs",
                path.display()
            ));
        }
        if !self.scope_refuses(path) {
            return None;
        }
        let open: Vec<String> = (scope.open.iter())
            .map(|dir| format!("`{}`", dir.display()))
            .collect();
        let open = match open.is_empty() {
            true => {
                "nothing, since no scope glob names a whole folder that exists as a real directory"
                    .to_owned()
            }
            false => open.join(", "),
        };
        Some(format!(
            "next: the sandbox refused writing `{}`: it lies outside this run's write scope ({globs}), which a contained command meets too, in every mode. In the tree a contained command writes only under {open}; git's own files lie outside it too. Leave it unchanged, do not retry, and say in your answer what the fix needs there",
            path.display()
        ))
    }
}
