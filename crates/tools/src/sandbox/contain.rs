//! Linux containment: `yi __contain` applies a Landlock ruleset and execs. A rule grants a whole
//! hierarchy of inodes that already exist, so a denial becomes the siblings of what it denies.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::Sandbox;

const READ_ROOTS: [&str; 10] = [
    "/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc", "/opt", "/nix", "/dev", "/proc",
];
const WRITE_DEVICES: [&str; 6] = [
    "/dev/null",
    "/dev/zero",
    "/dev/urandom",
    "/dev/tty",
    "/dev/ptmx",
    "/dev/pts",
];
const GRANT_WALK_MAX: usize = 4_096;

static WRAPPER: OnceLock<PathBuf> = OnceLock::new();

/// The binary that holds `__contain`. Unset outside the real `yi`, so a test binary has no wrapper
/// unless a test names one.
pub fn set_wrapper(path: PathBuf) {
    let _first_wins = WRAPPER.set(path);
}

pub(super) fn wrapper() -> Option<&'static Path> {
    WRAPPER
        .get()
        .map(PathBuf::as_path)
        .filter(|_| cfg!(target_os = "linux"))
}

/// The kernel's answer, once: seccomp or an old kernel can refuse the ruleset calls.
pub(super) fn available() -> bool {
    static APPLIES: OnceLock<bool> = OnceLock::new();
    wrapper().is_some_and(|wrapper| {
        *APPLIES.get_or_init(|| {
            let probe = crate::process::command(wrapper)
                .args(["__contain", "--probe"])
                .output();
            probe.is_ok_and(|probe| probe.status.success())
        })
    })
}

/// `root` as rules: whole when nothing denied lies under it, else its children, so a `.ssh` below
/// costs listing the directory that holds it. Past the walk's limit it grants less and returns `true`.
fn grants(root: &Path, denied: &[PathBuf], out: &mut Vec<PathBuf>) -> bool {
    let mut stack = vec![root.to_path_buf()];
    let mut walked = 0usize;
    while let Some(path) = stack.pop() {
        walked = walked.saturating_add(1);
        if walked > GRANT_WALK_MAX {
            return true;
        }
        let real = path.canonicalize().unwrap_or_else(|_| path.clone());
        let inside = |at: &Path| denied.iter().any(|store| at.starts_with(store));
        if inside(&path) || inside(&real) {
            continue;
        }
        if denied
            .iter()
            .any(|store| store.starts_with(&path) || store.starts_with(&real))
        {
            stack.extend(
                std::fs::read_dir(&path)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|entry| entry.path()),
            );
        } else {
            out.push(path);
        }
    }
    false
}

/// Toolchains and caches that live outside the listed roots and home.
fn env_roots() -> Vec<PathBuf> {
    let named = [
        "CARGO_HOME",
        "RUSTUP_HOME",
        "VIRTUAL_ENV",
        "UV_PYTHON_INSTALL_DIR",
    ];
    let single = named.iter().filter_map(std::env::var_os).map(PathBuf::from);
    let path = std::env::var_os("PATH");
    let on_path = path.iter().flat_map(std::env::split_paths);
    let exe = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    single
        .chain(on_path)
        .chain(exe)
        .filter(|dir| dir.is_absolute())
        .collect()
}

/// Each path and where its links lead, so a denial reached through a link is denied too.
fn with_links(paths: &[PathBuf]) -> Vec<PathBuf> {
    let resolved = paths.iter().map(|path| yi_permission::resolve_links(path));
    paths.iter().cloned().chain(resolved).collect()
}

impl Sandbox {
    pub(super) fn denied_reads(&self) -> Vec<PathBuf> {
        with_links(&self.deny_read)
    }

    /// What `__contain` lets a process read. Reads open on macOS bar the stores are named here: a
    /// directory neither listed nor under home or a writable root reads as absent.
    #[must_use]
    pub fn read_grants(&self, own: Option<&Path>) -> Vec<PathBuf> {
        self.read_walk(own).0
    }

    /// The read grants, and the root whose walk [`GRANT_WALK_MAX`] cut, if one was.
    fn read_walk(&self, own: Option<&Path>) -> (Vec<PathBuf>, Option<PathBuf>) {
        let denied = self.denied_reads();
        let home = crate::plugin::home();
        let roots = (READ_ROOTS.iter().map(PathBuf::from))
            .chain(home)
            .chain(env_roots())
            .chain(self.writable.iter().cloned());
        let (mut out, mut cut) = (Vec::new(), None);
        for root in roots {
            if grants(&root, &denied, &mut out) {
                cut.get_or_insert(root);
            }
        }
        // Invariant: a spare opens what it lies in, never what is denied inside it.
        for spare in &self.spared {
            let inside = |store: &&PathBuf| *store == spare || !spare.starts_with(store);
            let inside: Vec<PathBuf> = denied.iter().filter(inside).cloned().collect();
            if grants(spare, &inside, &mut out) {
                cut.get_or_insert_with(|| spare.clone());
            }
        }
        out.extend(own.map(Path::to_path_buf));
        out.sort();
        out.dedup();
        (out, cut)
    }

    /// The `[…]` row every contained command's result carries when the read grant walk stopped
    /// at its limit: past it, a folder holding a read entry kept the rest of what it held unread.
    #[must_use]
    pub fn read_walk_notice(&self) -> Option<String> {
        let (grants, cut) = self.read_walk(None);
        let root = cut?;
        let granted = grants.iter().filter(|at| at.starts_with(&root)).count();
        Some(format!(
            "[… granted {granted} paths under `{}` before the read grant walk stopped at its limit (grant.walk_max {GRANT_WALK_MAX} entries, walking folders that hold a deny_read entry); the rest is unreadable to a contained command, so a read refused there may be this limit rather than the wall, while every walled path stays unread: wall fewer paths, or remove worktrees the repository no longer uses]",
            root.display()
        ))
    }

    /// Whether the process temp dir itself is write-granted, never only its children.
    #[must_use]
    pub fn grants_temp(&self) -> bool {
        let grants = self.write_grants(None);
        (super::temp_roots().first())
            .is_some_and(|temp| grants.iter().any(|at| temp.starts_with(at)))
    }

    /// What `__contain` lets a process write. A leaf that does not exist has no inode to name, and
    /// git replaces a ref by rename: its parent is granted only where that parent is `yi`, so a lane
    /// keeps its branch and sibling `yi/*` refs, and `refs/stash` and `packed-refs.lock` refuse.
    #[must_use]
    pub fn write_grants(&self, own: Option<&Path>) -> Vec<PathBuf> {
        self.write_walk(own).0
    }

    /// The write grants, and the writable root whose walk [`GRANT_WALK_MAX`] cut, if one was.
    fn write_walk(&self, own: Option<&Path>) -> (Vec<PathBuf>, Option<PathBuf>) {
        let denied = [self.denied_reads(), with_links(&self.walled)].concat();
        let (held, open) = match &self.scope {
            Some(scope) => (with_links(&scope.held), scope.open.as_slice()),
            None => (Vec::new(), &[][..]),
        };
        let around = [denied.as_slice(), &held].concat();
        let mut out: Vec<PathBuf> = WRITE_DEVICES.iter().map(PathBuf::from).collect();
        let mut cut = None;
        // Invariant: a held tree is granted at its open folders alone, a root around it piecewise.
        let roots =
            (self.writable.iter()).filter(|root| !held.iter().any(|dir| root.starts_with(dir)));
        for root in roots {
            let parent = root
                .parent()
                .filter(|up| up.file_name().is_some_and(|name| name == "yi"));
            // A root inside a store of the host's, as a chat's own session folder, is its to write.
            let real = yi_permission::resolve_links(root);
            let owned = (with_links(&self.host_owned).into_iter())
                .filter(|store| !root.starts_with(store) && !real.starts_with(store));
            let around: Vec<PathBuf> = around.iter().cloned().chain(owned).collect();
            if let Some(parent) = parent {
                out.push(parent.to_path_buf());
            } else if root.exists() && grants(root, &around, &mut out) {
                cut.get_or_insert_with(|| root.clone());
            }
        }
        for root in open {
            if root.exists() && grants(root, &denied, &mut out) {
                cut.get_or_insert_with(|| root.clone());
            }
        }
        out.extend(own.map(Path::to_path_buf));
        out.sort();
        out.dedup();
        (out, cut)
    }

    /// The `[…]` row a refused write carries when the grant walk stopped at its limit: past it,
    /// what a folder holding a deny entry still held was left unwritable, with no other word.
    #[must_use]
    pub fn write_walk_notice(&self) -> Option<String> {
        let (grants, cut) = self.write_walk(None);
        let root = cut?;
        let granted = grants.iter().filter(|at| at.starts_with(&root)).count();
        Some(format!(
            "[… granted {granted} paths under `{}` before the write grant walk stopped at its limit (grant.walk_max {GRANT_WALK_MAX} entries, walking folders that hold a deny entry); the rest is unwritable to a contained command: wall a narrower path, or work in a smaller tree]",
            root.display()
        ))
    }

    /// Records what the host must find unchanged before its next git.
    pub fn seal_git_files(&self) {
        // A wall's entries are refused at the write instead, so sealing them would only cost a
        // save that, past its limit, stops every host git.
        let files: Vec<PathBuf> = (self.deny_write.iter())
            .filter(|path| !self.walled.contains(path))
            .map(|path| match path.ends_with("refs/remotes/origin") {
                true => path.join("HEAD"),
                false => path.clone(),
            })
            .collect();
        let listed: Vec<PathBuf> = self
            .sealed
            .iter()
            .map(|sealed| sealed.denied.clone())
            .collect();
        let notes = (self.deny_read.iter()).find(|store| store.ends_with(super::notes::HOST_NOTES));
        super::seal::seal(&files, &listed, notes.map(PathBuf::as_path));
    }

    /// `yi __contain --read … --write … -- env -u …`.
    pub(super) fn contain_args(&self, own: Option<&Path>, assign: &[String]) -> Vec<String> {
        self.seal_git_files();
        let flag = |name: &'static str, paths: Vec<PathBuf>| {
            paths
                .into_iter()
                .filter(|path| path.exists())
                .flat_map(move |path| [name.to_owned(), path.to_string_lossy().into_owned()])
        };
        std::iter::once("__contain".to_owned())
            .chain(flag("--read", self.read_grants(own)))
            .chain(flag("--write", self.write_grants(own)))
            .chain(std::iter::once("--".to_owned()))
            .chain(super::scrubbed_env())
            .chain(assign.iter().cloned())
            .collect()
    }
}
