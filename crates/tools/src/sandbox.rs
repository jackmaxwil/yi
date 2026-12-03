mod browser;
mod caches;
mod contain;
mod git;
mod seal;
pub use contain::set_wrapper;
pub use git::Sealed;
use git::{HOST_RUN_BY_GIT, lane_writes, sealed};
pub use seal::{SealBroken, reseal, verify as verify_seal, writes_sealed};

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

const BASE_POLICY: &str = include_str!("../../../vendor/seatbelt/seatbelt_base_policy.sbpl");

/// Only `/usr/bin/sandbox-exec`, never one found on PATH: an attacker who can
/// put a fake earlier on PATH would otherwise choose the sandbox.
pub const SEATBELT: &str = "/usr/bin/sandbox-exec";

/// What a contained command may touch: reads open bar the credential stores, writes confined
/// to roots a checkpoint can undo, and loopback the only network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sandbox {
    pub writable: Vec<PathBuf>,
    pub deny_read: Vec<PathBuf>,
    /// Paths inside a writable root that host code runs or reads back (D205).
    pub deny_write: Vec<PathBuf>,
    /// Directories closed whole to writes, holding the admin dirs and modules a contained process
    /// would otherwise create under a writable root.
    pub sealed: Vec<Sealed>,
    /// Stores only the host writes, the session corpus above all (its JSONL is the ledger kept
    /// rules replay from): denied to writes, save a writable root nested inside one.
    pub host_owned: Vec<PathBuf>,
    /// Paths reads reach again under a broader denied one, never a denial inside them: a walled
    /// session's family spills and own transcript, its kernel's dir and board, roots taking writes.
    pub spared: Vec<PathBuf>,
    /// The `deny_write` entries a wall set, as against git's own files: Linux leaves these out of
    /// its write grants, where git's are sealed and put back (#2591).
    pub walled: Vec<PathBuf>,
    /// The one loopback port a contained process may connect to, the egress proxy's, where a
    /// launch wall names a loopback address; `None` leaves every loopback port open.
    pub loopback: Option<u16>,
}

/// Loopback for every profile (D329). Seatbelt's `localhost` is every address of this host and
/// the wildcard, so a listener can face the LAN; no rule narrows it (probed).
const NETWORK_POLICY: &str = "; loopback only, and no unix socket\n\
    (allow network-bind network-inbound (local ip \"localhost:*\"))\n\
    (allow network-outbound (remote ip \"localhost:*\"))\n";

/// A directory denies every path under it but the roots it keeps open.
fn denies_inside(path: &Path, store: &Path, open: &[PathBuf]) -> bool {
    path.starts_with(store) && !open.iter().any(|root| path.starts_with(root))
}

/// The `require-not` clauses a denial needs for the `-D` keys it keeps open.
fn require_not(keys: impl Iterator<Item = String>) -> String {
    keys.map(|key| format!(" (require-not (subpath (param \"{key}\")))"))
        .collect()
}

impl Sandbox {
    /// The worktree, what its git writes, and build scratch.
    pub fn for_workspace(cwd: &Path, home: &Path, session_dir: Option<&Path>) -> Self {
        let mut writable = vec![cwd.to_path_buf()];
        let git_dirs = yi_permission::git_dirs(cwd);
        let sealed = sealed(&git_dirs);
        let leaves = |dir: &PathBuf| HOST_RUN_BY_GIT.map(|leaf| dir.join(leaf));
        let mut deny_write: Vec<PathBuf> = (git_dirs.iter().flat_map(leaves))
            .chain(
                sealed
                    .iter()
                    .flat_map(|sealed| sealed.open.iter())
                    .flat_map(leaves),
            )
            .collect();
        // Invariant: a `.git` that is no directory, or none yet, tells the host's next git where
        // its config lives.
        if !cwd.join(".git").is_dir() {
            deny_write.push(cwd.join(".git"));
        }
        deny_write.sort();
        deny_write.dedup();
        writable.extend(lane_writes(cwd, &git_dirs, home));
        if let Some(dir) = session_dir {
            writable.push(dir.to_path_buf());
        }
        writable.extend(temp_roots());
        writable.sort();
        writable.dedup();
        Self {
            writable,
            // The stores the read gate refuses, so a contained `cat` meets the same list (D323).
            deny_read: yi_permission::credential_stores(home),
            deny_write,
            sealed,
            host_owned: vec![home.join(".yi/sessions")],
            spared: Vec::new(),
            walled: Vec::new(),
            loopback: None,
        }
    }

    /// Incident: macOS refuses a sandbox inside a sandbox, and 67 runtime tests died on
    /// `sandbox_apply: Operation not permitted` under the workspace one; a probe tells.
    pub fn available() -> bool {
        if cfg!(target_os = "linux") {
            return contain::available();
        }
        static APPLIES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        cfg!(target_os = "macos")
            && Path::new(SEATBELT).is_file()
            && *APPLIES.get_or_init(|| {
                let nested = crate::process::command(SEATBELT)
                    .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
                    .output()
                    .ok()
                    .filter(|probe| !probe.status.success())
                    .and_then(|probe| nested_sandbox_note(&String::from_utf8_lossy(&probe.stderr)));
                if let Some(note) = &nested {
                    eprintln!("{note}");
                    eprintln!(
                        "[sandbox: Yi's Seatbelt is off; kernels and bash run under the outer sandbox alone, a bash call the gate would have contained becomes an ask (auto's classifier may settle it), and the tests that need Seatbelt return early]"
                    );
                }
                nested.is_none()
            })
    }

    /// Invariant: only Seatbelt confines a contained process's network; `__contain`'s Landlock
    /// ruleset holds files alone, so on Linux a process connects past the proxy to any address.
    #[must_use]
    pub fn confines_network() -> bool {
        contain::wrapper().is_none()
    }

    /// Outside every writable root, or under a denied one; the devices the base policy grants
    /// (`/dev/null`, `/dev/ptmx`, the ttys) are not denied, and every other device is.
    pub fn denies_write(&self, path: &Path) -> bool {
        let path = resolve_aliases(path);
        let under = |roots: &[PathBuf]| {
            roots
                .iter()
                .any(|root| path.starts_with(resolve_aliases(root)))
        };
        let tty = path
            .to_str()
            .and_then(|path| path.strip_prefix("/dev/ttys"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|byte| byte.is_ascii_digit()));
        let granted = tty || path == Path::new("/dev/null") || path == Path::new("/dev/ptmx");
        let owned = self.host_owned.iter().any(|store| {
            let store = resolve_aliases(store);
            denies_inside(&path, &store, &self.exempt(&store))
        });
        let sealed = self.sealed.iter().any(|sealed| {
            let denied = &sealed.denied;
            let inside = path.starts_with(denied) || path.starts_with(resolve_aliases(denied));
            inside
                && !(sealed.open.iter())
                    .any(|root| path.starts_with(root) || path.starts_with(resolve_aliases(root)))
        });
        !granted
            && (!under(&self.writable)
                || under(&self.deny_write)
                || sealed
                || under(&self.deny_read)
                || owned)
    }

    /// The writable roots strictly inside a host-owned store: a child's own directory, the
    /// family board, a kernel's state.
    fn exempt(&self, store: &Path) -> Vec<PathBuf> {
        let store = resolve_aliases(store);
        (self.writable.iter())
            .map(|root| resolve_aliases(root))
            .filter(|root| root.starts_with(&store) && *root != store)
            .collect()
    }

    /// `-D` bindings keep paths out of the policy text. A denied path binds twice: as spelled,
    /// which a link itself is judged by, and resolved, since the kernel checks an open's target.
    fn params_for(&self, parents: &[PathBuf], own: Option<&Path>) -> Vec<(String, PathBuf)> {
        let mut params = Vec::new();
        if let Some(own) = own {
            params.push(("OWN_CONNECTION".to_owned(), own.to_path_buf()));
            // Never `own` itself resolved: the kernel writes there and could plant a link.
            let parent = own.parent().map(yi_permission::resolve_links);
            let resolved = parent
                .zip(own.file_name())
                .map(|(dir, name)| dir.join(name));
            params.push((
                "OWN_CONNECTION_RESOLVED".to_owned(),
                resolved.unwrap_or_else(|| own.to_path_buf()),
            ));
        }
        for (index, path) in self.deny_write.iter().enumerate() {
            params.push((format!("DENY_WRITE_{index}"), resolve_aliases(path)));
            params.push((
                format!("DENY_WRITE_{index}_RESOLVED"),
                yi_permission::resolve_links(path),
            ));
        }
        for (index, root) in self.deny_read.iter().enumerate() {
            params.push((format!("DENY_READ_{index}"), root.clone()));
            params.push((
                format!("DENY_READ_{index}_RESOLVED"),
                yi_permission::resolve_links(root),
            ));
        }
        for (index, store) in self.host_owned.iter().enumerate() {
            params.push((format!("HOST_OWNED_{index}"), resolve_aliases(store)));
            params.push((
                format!("HOST_OWNED_{index}_RESOLVED"),
                yi_permission::resolve_links(store),
            ));
        }
        for (index, sealed) in self.sealed.iter().enumerate() {
            params.push((format!("SEALED_{index}"), resolve_aliases(&sealed.denied)));
            params.push((
                format!("SEALED_{index}_RESOLVED"),
                yi_permission::resolve_links(&sealed.denied),
            ));
            for (open, dir) in sealed.open.iter().enumerate() {
                params.push((format!("SEALED_OPEN_{index}_{open}"), resolve_aliases(dir)));
                params.push((
                    format!("SEALED_OPEN_{index}_{open}_RESOLVED"),
                    yi_permission::resolve_links(dir),
                ));
            }
        }
        for (index, dir) in self.spared.iter().enumerate() {
            // Its parent resolved, never the path: a link planted there would widen the grant.
            let parent = dir.parent().map(yi_permission::resolve_links);
            let resolved = parent.zip(dir.file_name()).map(|(up, name)| up.join(name));
            params.push((format!("SPARED_{index}"), dir.clone()));
            params.push((
                format!("SPARED_{index}_RESOLVED"),
                resolved.unwrap_or_else(|| dir.clone()),
            ));
        }
        for (index, dir) in parents.iter().enumerate() {
            params.push((format!("DENIED_PARENT_{index}"), dir.clone()));
        }
        for (index, root) in self.writable.iter().enumerate() {
            params.push((format!("WRITABLE_ROOT_{index}"), resolve_aliases(root)));
        }
        params
    }

    fn policy_for(&self, parents: usize, own: bool, network: bool) -> String {
        let mut sections = vec![BASE_POLICY.to_owned(), self.read_policy()];
        sections.push(self.write_policy(parents));
        if !self.spared.is_empty() {
            // After the read rule, which leaves out the denied root each sits under.
            let spared: String = (0..self.spared.len())
                .map(|index| {
                    format!(
                        " (subpath (param \"SPARED_{index}\")) (subpath (param \"SPARED_{index}_RESOLVED\"))"
                    )
                })
                .collect();
            sections.push(format!(
                "; a walled session's family spills, transcript, kernel dir and board\n(allow file-read*{spared})"
            ));
            let inside: String = (0..self.deny_read.len())
                .filter(|index| self.inside_spare(*index))
                .map(|index| {
                    format!(
                        " (subpath (param \"DENY_READ_{index}\")) (subpath (param \"DENY_READ_{index}_RESOLVED\"))"
                    )
                })
                .collect();
            if !inside.is_empty() {
                sections.push(format!(
                    "; a denial inside a spare\n(deny file-read*{inside})"
                ));
            }
        }
        if own {
            // Last, so it outranks the deny on the connection root: file rules are last-match.
            sections.push(
                "; this kernel's own connection file\n\
                 (allow file-read* file-write* (subpath (param \"OWN_CONNECTION\")) \
                 (subpath (param \"OWN_CONNECTION_RESOLVED\")))"
                    .to_owned(),
            );
        }
        match (network, self.loopback) {
            (false, _) => {}
            (true, None) => sections.push(NETWORK_POLICY.to_owned()),
            (true, Some(port)) => sections.push(NETWORK_POLICY.replace(
                "(remote ip \"localhost:*\")",
                &format!("(remote ip \"localhost:{port}\")"),
            )),
        }
        sections.join("\n")
    }

    /// The kernel's prefix: its profile plus read and write of `connection_dir`, which every
    /// other profile hides under the connection root (#599).
    pub fn kernel_prefix(&self, connection_dir: &Path, assign: &[String]) -> (String, Vec<String>) {
        if let Some(wrapper) = contain::wrapper() {
            let args = self.contain_args(Some(connection_dir), assign);
            return (wrapper.to_string_lossy().into_owned(), args);
        }
        (
            SEATBELT.to_owned(),
            self.seatbelt_args(Some(connection_dir), true, assign),
        )
    }

    fn seatbelt_args(&self, own: Option<&Path>, network: bool, assign: &[String]) -> Vec<String> {
        let mut wrapped = self.bound_policy(own, network, "");
        wrapped.extend(scrubbed_env());
        wrapped.extend_from_slice(assign);
        wrapped
    }

    /// `-p <policy> -DKEY=value ... --`: the rules and their bindings come from one reading of the
    /// filesystem, so a link swapped between the two cannot unbind a rule.
    fn bound_policy(&self, own: Option<&Path>, network: bool, extra: &str) -> Vec<String> {
        let parents = self.denied_parents();
        let mut policy = self.policy_for(parents.len(), own.is_some(), network);
        policy.push_str(extra);
        let mut wrapped = vec!["-p".to_owned(), policy];
        for (key, value) in self.params_for(&parents, own) {
            wrapped.push(format!("-D{key}={}", value.to_string_lossy()));
        }
        wrapped.push("--".to_owned());
        wrapped
    }

    /// The directories between a writable root and a denied path: renaming one would carry the
    /// denied path out from under its own rule, which names it by where it was.
    fn denied_parents(&self) -> Vec<PathBuf> {
        let roots: Vec<PathBuf> = self
            .writable
            .iter()
            .map(|root| resolve_aliases(root))
            .collect();
        let mut parents: Vec<PathBuf> = (self.deny_write.iter())
            .chain(&self.deny_read)
            .chain(&self.host_owned)
            .chain(self.sealed.iter().map(|sealed| &sealed.denied))
            .flat_map(|path| [resolve_aliases(path), yi_permission::resolve_links(path)])
            .flat_map(|path| {
                path.ancestors()
                    .skip(1)
                    .map(Path::to_path_buf)
                    .collect::<Vec<_>>()
            })
            .filter(|dir| roots.iter().any(|root| dir.starts_with(root)))
            .collect();
        parents.sort();
        parents.dedup();
        parents
    }

    fn read_policy(&self) -> String {
        if self.deny_read.is_empty() {
            return "; reads are open\n(allow file-read*)".to_owned();
        }
        let denials: Vec<String> = (0..self.deny_read.len())
            .flat_map(|index| {
                [
                    format!("DENY_READ_{index}"),
                    format!("DENY_READ_{index}_RESOLVED"),
                ]
            })
            .flat_map(|key| {
                [
                    format!("(require-not (literal (param \"{key}\")))"),
                    format!("(require-not (subpath (param \"{key}\")))"),
                ]
            })
            .collect();
        format!(
            "; reads are open except the credential stores\n(allow file-read*\n  (require-all (subpath \"/\") {})\n)",
            denials.join(" ")
        )
    }

    /// `deny_read[index]` at or inside a spared path: the spare never reopens it.
    fn inside_spare(&self, index: usize) -> bool {
        let denied = self.deny_read.get(index).map(|path| resolve_aliases(path));
        denied.is_some_and(|denied| {
            (self.spared.iter()).any(|dir| denied.starts_with(resolve_aliases(dir)))
        })
    }

    /// Invariant: the unlink denial on each root stops a contained process
    /// replacing the boundary its own policy is written against.
    fn write_policy(&self, parents: usize) -> String {
        if self.writable.is_empty() {
            return "; no writable root\n".to_owned();
        }
        let mut allows = Vec::new();
        let mut anchors = Vec::new();
        for index in 0..self.writable.len() {
            let key = format!("WRITABLE_ROOT_{index}");
            allows.push(format!("(subpath (param \"{key}\"))"));
            anchors.push(format!(
                "(deny file-write-unlink (require-all (literal (param \"{key}\")) (vnode-type DIRECTORY)))"
            ));
        }
        // Before every denial below it, so a leaf inside an open root still loses: the seal closes
        // a directory a contained process would otherwise create under a writable root.
        for (index, sealed) in self.sealed.iter().enumerate() {
            let open = require_not((0..sealed.open.len()).flat_map(|open| {
                [
                    format!("SEALED_OPEN_{index}_{open}"),
                    format!("SEALED_OPEN_{index}_{open}_RESOLVED"),
                ]
            }));
            anchors.push(format!(
                "(deny file-write* (require-all (require-any (subpath (param \"SEALED_{index}\")) (subpath (param \"SEALED_{index}_RESOLVED\"))){open}))"
            ));
        }
        // A path hidden from reads is not writable either: renamed, it would leave its rule behind;
        // a spared writable root under it reads, so the other rules decide its writes.
        let spared = require_not(
            (self.spared.iter().enumerate())
                .filter(|(_, dir)| {
                    let dir = resolve_aliases(dir);
                    (self.writable.iter()).any(|root| resolve_aliases(root) == dir)
                })
                .flat_map(|(index, _)| {
                    [
                        format!("SPARED_{index}"),
                        format!("SPARED_{index}_RESOLVED"),
                    ]
                }),
        );
        let denied = ((0..self.deny_write.len()).map(|index| (format!("DENY_WRITE_{index}"), "")))
            .chain((0..self.deny_read.len()).map(|index| {
                let exempt = if self.inside_spare(index) {
                    ""
                } else {
                    &*spared
                };
                (format!("DENY_READ_{index}"), exempt)
            }));
        for (key, spared) in denied {
            anchors.push(format!(
                "(deny file-write* (require-all (require-any (subpath (param \"{key}\")) (subpath (param \"{key}_RESOLVED\"))){spared}))"
            ));
        }
        for (index, store) in self.host_owned.iter().enumerate() {
            let exempt = self.exempt(store);
            let keep = require_not(
                (self.writable.iter().enumerate())
                    .filter(|(_, root)| exempt.contains(&resolve_aliases(root)))
                    .map(|(root, _)| format!("WRITABLE_ROOT_{root}")),
            );
            for key in [
                format!("HOST_OWNED_{index}"),
                format!("HOST_OWNED_{index}_RESOLVED"),
            ] {
                anchors.push(format!(
                    "(deny file-write* (require-all (subpath (param \"{key}\")){keep}))"
                ));
            }
        }
        for index in 0..parents {
            anchors.push(format!(
                "(deny file-write-unlink (literal (param \"DENIED_PARENT_{index}\")))"
            ));
        }
        format!(
            "; writes are confined to what a checkpoint can undo\n(allow file-write*\n  {}\n)\n{}",
            allows.join(" "),
            anchors.join("\n")
        )
    }

    /// `sandbox-exec -p <policy> -DKEY=value ... -- <program> <args>`.
    pub fn wrap(&self, program: &str, args: &[&str]) -> (String, Vec<String>) {
        self.wrap_with(true, &[], program, args)
    }

    /// [`Self::wrap`] with `assign` on `env`'s argv past the scrub, later than its own settings.
    pub fn wrap_assigning(
        &self,
        assign: &[String],
        program: &str,
        args: &[&str],
    ) -> (String, Vec<String>) {
        self.wrap_with(true, assign, program, args)
    }

    /// [`Self::wrap`] with no network at all, loopback included: the document converter parses
    /// untrusted files and needs none.
    pub fn wrap_offline(&self, program: &str, args: &[&str]) -> (String, Vec<String>) {
        self.wrap_with(false, &[], program, args)
    }

    fn wrap_with(
        &self,
        network: bool,
        assign: &[String],
        program: &str,
        args: &[&str],
    ) -> (String, Vec<String>) {
        let _span = yi_types::trace::span("sandbox.wrap");
        let wrapper = contain::wrapper();
        let mut wrapped = match wrapper {
            Some(_) => self.contain_args(None, assign),
            None => self.seatbelt_args(None, network, assign),
        };
        wrapped.push(program.to_owned());
        wrapped.extend(args.iter().map(|arg| (*arg).to_owned()));
        let launcher = wrapper.map_or_else(
            || SEATBELT.to_owned(),
            |path| path.to_string_lossy().into_owned(),
        );
        (launcher, wrapped)
    }
}

/// Resolve the top-level alias only: deeper components can be replaced by a process already
/// inside the sandbox, so following them would turn a path check into a fresh grant.
fn resolve_aliases(path: &Path) -> PathBuf {
    let Some(top) = path.ancestors().find(|ancestor| {
        ancestor
            .parent()
            .is_some_and(|parent| parent.parent().is_none())
    }) else {
        return path.to_path_buf();
    };
    let is_symlink =
        std::fs::symlink_metadata(top).is_ok_and(|metadata| metadata.file_type().is_symlink());
    if !is_symlink {
        return path.to_path_buf();
    }
    match (top.canonicalize(), path.strip_prefix(top)) {
        (Ok(canonical), Ok(suffix)) => canonical.join(suffix),
        _ => path.to_path_buf(),
    }
}

/// `env -u` for every inherited variable named like a secret (#906). A contained process has
/// no network past loopback to spend a key on, only output, files and local services.
fn scrubbed_env() -> Vec<String> {
    let mut names: Vec<String> = std::env::vars_os()
        // ponytail: a non-UTF-8 name is kept, `env -u` taking only what a String carries; one
        // holding `=` too, since `env -u` refuses it and would stop every contained spawn.
        .filter_map(|(name, _)| name.into_string().ok())
        .filter(|name| !name.contains('=') && is_secret_variable(name))
        .collect();
    names.sort();
    let unset = names.into_iter().flat_map(|name| ["-u".to_owned(), name]);
    std::iter::once("/usr/bin/env".to_owned())
        .chain(unset)
        .chain(std::iter::once(java_ipv4()))
        .chain(NO_GIT_MAINTENANCE.map(str::to_owned))
        .collect()
}

/// A lane cannot write `packed-refs`, and `git commit`'s auto maintenance printed that error.
const NO_GIT_MAINTENANCE: [&str; 3] = [
    "GIT_CONFIG_COUNT=1",
    "GIT_CONFIG_KEY_0=maintenance.auto",
    "GIT_CONFIG_VALUE_0=false",
];

/// A JVM's dual-stack socket dials 127.0.0.1 as `::ffff:127.0.0.1`, which Seatbelt refuses; IPv4
/// sockets keep Gradle, Maven and sbt on loopback. Appended to the value the run inherits.
fn java_ipv4() -> String {
    const IPV4: &str = "-Djava.net.preferIPv4Stack=true";
    match std::env::var("JAVA_TOOL_OPTIONS") {
        Ok(options) if !options.trim().is_empty() => format!("JAVA_TOOL_OPTIONS={options} {IPV4}"),
        _ => format!("JAVA_TOOL_OPTIONS={IPV4}"),
    }
}

/// Secrets named as nothing else is: a connection string, a password manager's unlocked session.
const SECRET_NAMES: [&str; 7] = [
    "BW_SESSION",
    "DATABASE_URL",
    "MYSQL_PWD",
    "NPM_CONFIG__AUTH",
    "REDIS_URL",
    "SENTRY_DSN",
    "SLACK_WEBHOOK_URL",
];

/// A heuristic over names, never values (D324): a `_`-separated word ending in a manifest mark or
/// `PASSWD`, `PAT`, `AUTH`, singular or plural, or a listed name. `SSH_AUTH_SOCK` and
/// `PASSWORD_STORE_DIR` go too: a contained run needs neither. It misses a secret under a plain
/// name (`FOO_URL=postgres://u:p@h`).
fn is_secret_variable(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let marked = |word: &str| {
        let word = word.strip_suffix('S').unwrap_or(word);
        (yi_types::SECRET_NAME_MARKS.iter())
            .chain(&["PASSWD", "PAT", "AUTH"])
            .any(|mark| word.ends_with(mark))
    };
    SECRET_NAMES.contains(&upper.as_str())
        || upper.starts_with("OP_SESSION_")
        || upper.split('_').any(marked)
}

fn temp_roots() -> Vec<PathBuf> {
    let mut roots = vec![std::env::temp_dir()];
    // macOS hands out a per-user TMPDIR under /var/folders and resolves /tmp
    // through /private; a build that writes to either must still run.
    if cfg!(target_os = "macos") {
        roots.push(PathBuf::from("/private/tmp"));
        roots.push(PathBuf::from("/private/var/folders"));
    } else {
        roots.push(PathBuf::from("/tmp"));
    }
    roots
}

/// Why a contained command failed, as the hint words it and the broker remembers it. The bash
/// tool finds it once, from the raw output, and hands it to the broker in its result details.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum SandboxRefusal {
    /// A write this profile denies.
    Path(PathBuf),
    /// No denied path found, so likely the network: the programs that ran.
    Scopes(Vec<String>),
}

impl SandboxRefusal {
    /// The bash result's `sandboxRefusal` detail: `{"path": …}` or `{"scopes": […]}`.
    pub fn to_json(&self) -> Value {
        match self {
            Self::Path(path) => json!({ "path": path }),
            Self::Scopes(scopes) => json!({ "scopes": scopes }),
        }
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        if let Some(path) = value.get("path").and_then(Value::as_str) {
            // An empty or relative path would sit above every path it is compared with.
            return Path::new(path)
                .is_absolute()
                .then(|| Self::Path(PathBuf::from(path)));
        }
        let scopes = value.get("scopes")?.as_array()?;
        let scopes = scopes.iter().filter_map(Value::as_str).map(str::to_owned);
        Some(Self::Scopes(scopes.collect()))
    }

    /// Whether `command` retries this refusal: it writes a denied path under the refused one's
    /// directory, or names one there in any spelling when that directory is in home.
    pub fn retried_by(&self, sandbox: &Sandbox, cwd: &Path, command: &str) -> bool {
        let dir = match self {
            Self::Path(refused) => refused.parent().unwrap_or(refused),
            Self::Scopes(refused) => {
                return yi_permission::refused_scopes(command)
                    .iter()
                    .any(|scope| refused.contains(scope));
            }
        };
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let text = with_home_expanded(command, home.as_deref());
        let denied = |path: &Path| path.starts_with(dir) && sandbox.denies_write(path);
        let written = yi_permission::write_targets(&text)
            .iter()
            .any(|raw| denied(&absolute_path(raw, cwd)));
        // The directory as spelled from `/` or from `~`, found anywhere in the text.
        let dir_text = dir.to_string_lossy();
        let from_tilde = (home.as_deref())
            .and_then(|home| Some(format!("~{}", dir_text.strip_prefix(home.to_str()?)?)));
        let named = [Some(dir_text.to_string()), from_tilde]
            .into_iter()
            .flatten()
            .any(|needle| {
                text.match_indices(needle.as_str()).any(|(at, _)| {
                    // A shell expands `~` only at a word's start, or after `=` or `:`, and up to
                    // a `/` or the word's end: `rm *~` and `s~a~b~` name no home path.
                    let before = text.get(..at).and_then(|head| head.chars().next_back());
                    let after = text
                        .get(at + needle.len()..)
                        .and_then(|tail| tail.chars().next());
                    let inside = |c: Option<char>, ends: &str| {
                        c.is_some_and(|c| !c.is_whitespace() && !ends.contains(c))
                    };
                    if needle.starts_with('~')
                        && (inside(before, "=:;|&()<>") || inside(after, "/;|&)<>"))
                    {
                        return false;
                    }
                    let rest = text.get(at..).unwrap_or_default();
                    let end = rest.find(|c: char| c.is_whitespace() || PATH_END.contains(&c));
                    denied(&absolute_path(
                        rest.get(..end.unwrap_or(rest.len())).unwrap_or(rest),
                        cwd,
                    ))
                })
            });
        // A read outside home never asks: `cat /etc/hosts` after a refused `/etc` write.
        written || (in_home(dir) && named)
    }
}

/// Whether a refusal in `dir` also asks for a call that only names a path there.
fn in_home(dir: &Path) -> bool {
    std::env::var_os("HOME").is_some_and(|home| dir.starts_with(home))
}

/// What ends a path spelled inside a command: a quote, a shell operator, a comma.
const PATH_END: [char; 12] = ['\'', '"', '`', ';', '|', '&', '<', '>', '(', ')', ',', '$'];

/// `command` with `${HOME}` and `$HOME` written as `home`; `resolve_target` reads `~` itself.
fn with_home_expanded(command: &str, home: Option<&Path>) -> String {
    let home = home.map_or_else(|| "$HOME".into(), Path::to_string_lossy);
    command.replace("${HOME}", &home).replace("$HOME", &home)
}

fn absolute_path(raw: &str, cwd: &Path) -> PathBuf {
    yi_permission::lexical_normalize(&yi_permission::resolve_target(raw, cwd))
}

/// The path of a line in the errno shape a refused write prints, `<prog>: <path>: Operation not
/// permitted` (Rust adds ` (os error 1)`), Python's `[Errno 1] …: '<path>'` or node's `EPERM`.
fn errno_path(line: &str) -> Option<&str> {
    // `sandbox-exec` speaking is no program naming a path.
    if line.starts_with("sandbox-exec: ") {
        return None;
    }
    let line = line.trim_end();
    let line = (line
        .strip_suffix(" (os error 1)")
        .or_else(|| line.strip_suffix(" (os error 13)")))
    .unwrap_or(line);
    // Landlock refuses with EACCES where Seatbelt gives EPERM.
    let tail = line.strip_suffix(": Operation not permitted");
    let raw = match tail.or_else(|| line.strip_suffix(": Permission denied")) {
        // `touch: /x`, or a quoted path: git's `'/x/.git'`, uv's `` `/x` ``.
        Some(head) => head
            .rsplit_once(": ")
            .map(|(_, path)| path)
            .filter(|path| !path.contains(char::is_whitespace))
            .or_else(|| {
                let word = head.rsplit(char::is_whitespace).next()?;
                let quote = word.chars().next().filter(|c| matches!(c, '\'' | '`'))?;
                (word.len() > 2 && word.ends_with(quote)).then_some(word)
            })?,
        None => match (line.split_once("[Errno 1] Operation not permitted: "))
            .or_else(|| line.split_once("[Errno 13] Permission denied: "))
        {
            Some((_, path)) => path,
            // `Error: EPERM: operation not permitted, open '/x'`
            None => ((line.split_once("EPERM: operation not permitted, "))
                .or_else(|| line.split_once("EACCES: permission denied, "))?
                .1)
                .rsplit(char::is_whitespace)
                .next()?,
        },
    };
    let raw = raw.trim_matches(['\'', '"', '`']);
    (!raw.is_empty() && !raw.contains(char::is_whitespace)).then_some(raw)
}

/// The first write target this profile denies, once an output line has the errno shape; else,
/// when the command failed, the first denied path such a line names.
fn refused_path(
    sandbox: &Sandbox,
    cwd: &Path,
    exit_code: Option<i32>,
    output: &str,
    command: &str,
) -> Option<PathBuf> {
    let named: Vec<&str> = output.lines().filter_map(errno_path).collect();
    if named.is_empty() {
        return None;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let targets = yi_permission::write_targets(&with_home_expanded(command, home.as_deref()));
    let failed = exit_code != Some(0);
    targets
        .iter()
        .map(String::as_str)
        .chain(named.into_iter().filter(|_| failed))
        .map(|raw| absolute_path(raw, cwd))
        .find(|path| sandbox.denies_write(path))
}

const NETWORK_DENIALS: [&str; 3] = [
    // curl, git and cargo: `Could not resolve host`, `Couldn't resolve host name`.
    "resolve host",
    // getaddrinfo's EAI_NONAME, as Python and ssh print it.
    "nodename nor servname",
    // `ping` to a host past loopback, which exits 2.
    "sendto: operation not permitted",
];

/// Incident: bare `transport '` or `' not allowed` needles read a tool's own message as git's
/// refusal; only one whole fatal line counts.
fn git_transport_denial(lower: &str) -> Option<usize> {
    lower.lines().find_map(|line| {
        let line = line.trim();
        if line.starts_with("fatal: transport '") && line.ends_with("' not allowed") {
            line.find("fatal: transport '")
        } else {
            None
        }
    })
}

/// A denied write target counts at any exit; else a non-zero exit naming a denial, a network
/// denial also past a shell-failure exit. Exit 0 never records a scope: see [`exit_zero_note`].
pub fn sandbox_refusal(
    sandbox: &Sandbox,
    cwd: &Path,
    exit_code: Option<i32>,
    output: &str,
    command: &str,
) -> Option<SandboxRefusal> {
    const QUICK_REJECT: [i32; 3] = [2, 126, 127];
    const DENIALS: [&str; 5] = [
        "operation not permitted",
        "permission denied",
        "read-only file system",
        "sandbox",
        "deny file-write",
    ];
    if let Some(path) = refused_path(sandbox, cwd, exit_code, output, command) {
        // Git's own bookkeeping, which the command never named: no approval widens a git dir, so
        // the next call asks and an approval runs it outside.
        let bookkeeping = (yi_permission::git_dirs(cwd).iter()).any(|dir| path.starts_with(dir))
            && !command.contains(".git");
        return Some(match bookkeeping {
            true => SandboxRefusal::Scopes(yi_permission::refused_scopes(command)),
            false => SandboxRefusal::Path(path),
        });
    }
    let code = exit_code?;
    let lower = output.to_lowercase();
    let contains = |needles: &[&str]| needles.iter().any(|needle| lower.contains(needle));
    let refused = code != 0
        && (contains(&NETWORK_DENIALS)
            || git_transport_denial(&lower).is_some()
            || (!QUICK_REJECT.contains(&code) && contains(&DENIALS)));
    refused.then(|| SandboxRefusal::Scopes(yi_permission::refused_scopes(command)))
}

/// A refusal hidden behind exit 0 is a note, never recorded: fetched text can quote the phrase.
/// The line must read `<program>: ...` for a network program the command names (`fatal:` for git).
pub fn exit_zero_note(output: &str, command: &str) -> Option<String> {
    const PROGRAMS: [&str; 9] = [
        "curl",
        "wget",
        "git",
        "ssh",
        "scp",
        "rsync",
        "ping",
        "ping6",
        "traceroute",
    ];
    let diagnostic = output.lines().any(|line| {
        let lower = line.to_lowercase();
        let at = NETWORK_DENIALS
            .iter()
            .filter_map(|needle| lower.find(needle))
            .chain(git_transport_denial(&lower))
            .min();
        let before = at.and_then(|at| line.get(..at)).unwrap_or_default();
        PROGRAMS.iter().any(|program| {
            let head = match *program {
                "git" => "fatal: ".to_owned(),
                other => format!("{other}: "),
            };
            before.contains(&head) && command.contains(program)
        })
    });
    diagnostic.then(|| {
        format!("[this output shows the sandbox refusing the network ({CONTAINED}) though the command exited 0; nothing is recorded and no call will ask]")
    })
}

/// The note under a bash result that has no refusal to record: a nested apply failure, or a
/// network refusal behind exit 0.
pub(crate) fn outcome_note(output: &str, command: &str, exit_code: i32) -> Option<String> {
    nested_sandbox_note(output).or_else(|| {
        (exit_code == 0)
            .then(|| exit_zero_note(output, command))
            .flatten()
    })
}

/// Incident: `sandbox-exec: sandbox_apply: Operation not permitted` read as a refused write to
/// `<cwd>/sandbox_apply` once the profile denied the cwd, an ask no approval answers.
pub fn nested_sandbox_note(output: &str) -> Option<String> {
    let line = output
        .lines()
        .find(|line| line.starts_with("sandbox-exec: sandbox_apply:"))?;
    Some(format!(
        "[`{line}`: a sandbox-exec run inside the sandbox could not apply its profile; this is no refused write, and the sandbox applies its own profile to nothing it runs]"
    ))
}

const CONTAINED: &str = "a contained run writes only the working tree, its git dirs and tmp, and reaches the network only through its proxy on 127.0.0.1 (a dual-stack socket's `::ffff:127.0.0.1` is refused)";

/// The note under a kernel cell the sandbox refused, read off its streams and traceback (a
/// `bash()` job's output too); the kernel has no retry outside, so it promises no question.
pub fn kernel_cell_note(
    sandbox: Option<&Sandbox>,
    cwd: &Path,
    code: &str,
    result: &yi_types::kernel::ExecuteResult,
) -> Option<String> {
    const OS_ERRORS: [&str; 4] = ["PermissionError", "OSError", "gaierror", "URLError"];
    let sandbox = sandbox.filter(|_| Sandbox::available())?;
    // A traceback echoes the cell's source, so only an OS error's own name and text count.
    let error = (result.error.as_ref())
        .filter(|error| OS_ERRORS.contains(&error.ename.as_str()))
        .map(|error| format!("{}: {}", error.ename, error.evalue));
    let raw = format!(
        "{}{}{}",
        result.stdout,
        result.stderr,
        error.unwrap_or_default()
    );
    if result.status == yi_types::kernel::ExecuteStatus::Ok {
        return exit_zero_note(&raw, code);
    }
    let refusal = sandbox_refusal(sandbox, cwd, Some(1), &raw, code)?;
    let what = match &refusal {
        SandboxRefusal::Path(path) => format!("writing `{}`", path.display()),
        SandboxRefusal::Scopes(_) => "this".to_owned(),
    };
    let note = format!(
        "next: the sandbox refused {what} ({CONTAINED}); the kernel and its bash() jobs run inside it and cannot leave it, so do not retry; say what needs the network or that path and ask the user"
    );
    let walk = walk_row(sandbox, cfg!(target_os = "linux"));
    Some(
        std::iter::once(note)
            .chain(walk)
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

/// Programs whose whole job is a raw ICMP socket.
const RAW_SOCKET: [&str; 4] = ["ping", "ping6", "traceroute", "traceroute6"];

/// A refused bash call's or check's hint, and the grant walk's row where the sandbox only grants.
pub fn refusal_rows(refusal: Option<&SandboxRefusal>, sandbox: Option<&Sandbox>) -> Vec<String> {
    let walk = sandbox.filter(|_| refusal.is_some());
    (refusal.map(denial_hint).into_iter())
        .chain(walk.and_then(|sandbox| walk_row(sandbox, cfg!(target_os = "linux"))))
        .collect()
}

/// The grant walk's `[…]` row, only where the profile is applied as grants (Linux's sandbox).
#[must_use]
pub fn walk_row(sandbox: &Sandbox, grants_only: bool) -> Option<String> {
    grants_only.then(|| sandbox.write_walk_notice()).flatten()
}

pub fn denial_hint(refusal: &SandboxRefusal) -> String {
    match refusal {
        SandboxRefusal::Path(path) => {
            let dir = path.parent().unwrap_or(path);
            let rule = if in_home(dir) {
                "naming a path"
            } else {
                "writing"
            };
            format!(
                "next: the sandbox refused writing `{}` ({CONTAINED}); the next call {rule} under `{}` outside those asks: approving widens that run by that directory, or runs it outside the sandbox where the directory is protected; nobody to answer refuses it",
                path.display(),
                dir.display()
            )
        }
        SandboxRefusal::Scopes(scopes)
            if scopes
                .iter()
                .all(|scope| RAW_SOCKET.contains(&scope.as_str())) =>
        {
            let programs: Vec<String> = scopes.iter().map(|scope| format!("`{scope}`")).collect();
            format!(
                "next: the sandbox refused this: {} sends ICMP, and a contained run may send it only to 127.0.0.1 and ::1 ({CONTAINED}); the next call using it asks, and approving runs that one call outside the sandbox; nobody to answer refuses it",
                programs.join(", ")
            )
        }
        SandboxRefusal::Scopes(scopes) => {
            let needs = if scopes.len() == 1 { "needs" } else { "need" };
            let scopes: Vec<String> = scopes.iter().map(|scope| format!("`{scope}`")).collect();
            format!(
                "next: the sandbox refused this ({CONTAINED}); {} now {needs} permission: the next call using it asks, and approving runs that one call outside the sandbox; nobody to answer refuses it",
                scopes.join(", ")
            )
        }
    }
}
