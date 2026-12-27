use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::Component::ParentDir;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::jobs::LiveOutput;
use crate::spill::{Spill, Stream};
use crate::tool::CancelFlag;

pub const OUTPUT_CAP: usize = 30_000;

pub fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The repository's top; a worktree never borrows the main checkout's.
///
/// Incident: ancestors are lexical, so a cwd holding `..` (a TMPDIR of
/// `/repo/../scratch`) climbed to `/repo/..` and then `/repo`, attaching a sibling
/// checkout's AGENTS.md as trusted instructions.
pub fn git_root(cwd: &std::path::Path) -> Option<std::path::PathBuf> {
    let cwd = std::path::absolute(cwd).ok()?;
    let cwd = if cwd.components().any(|part| part == ParentDir) {
        std::fs::canonicalize(&cwd).unwrap_or_else(|_| yi_permission::lexical_normalize(&cwd))
    } else {
        cwd
    };
    (cwd.ancestors())
        .find(|dir| dir.join(".git").exists())
        .map(std::path::Path::to_path_buf)
}
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[expect(
        clippy::disallowed_methods,
        reason = "process spawns live in yi-tools; every spawn routes through run_captured via this constructor"
    )]
    let mut process = Command::new(program);
    for variable in yi_types::HOST_ONLY_VARS {
        process.env_remove(variable);
    }
    if let Some(home) = crate::plugin::home() {
        plugin_env(&mut process, &home);
    }
    process
}

fn plugin_env(process: &mut Command, home: &std::path::Path) {
    if let Some(path) = crate::plugin::search_path(home) {
        process.env("PATH", path);
    }
    process.envs(crate::plugin::browser_env(home));
}

/// [`command`] for a command the model wrote, whose output it reads: yi's provider keys never
/// reach it, contained or not (#906). The kernel, which cannot reach this crate, strips the same.
pub fn keyless_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut process = command(program);
    for (_, variable) in yi_types::PROVIDER_KEY_VARS {
        process.env_remove(variable);
    }
    process
}

/// Why a host program does not run.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum HostRefused {
    #[error("no `{program}` on PATH outside the trees a contained process can write")]
    Missing { program: String },
    #[error(transparent)]
    Sealed(#[from] crate::sandbox::SealBroken),
}

/// A program Yi itself runs on the host, by absolute path. Incident: bare names resolved through
/// PATH, so a tree's `bin` on it (direnv, an activated venv) ran a contained write on the host.
pub fn host_command(program: &str, cwd: &Path) -> Result<Command, HostRefused> {
    let resolved = host_program(program, cwd).ok_or_else(|| HostRefused::Missing {
        program: program.to_owned(),
    })?;
    let mut process = keyless_command(resolved);
    if program == "git" {
        crate::sandbox::verify_seal()?;
        host_git_config(&mut process);
    }
    Ok(process)
}

/// The host's git for a commit or push a person pressed for: their hooks run and their key signs,
/// as when they type it. With no terminal to ask at, a prompt fails and says what it wanted.
pub fn person_git(cwd: &Path) -> Result<Command, HostRefused> {
    let mut process = host_command("git", cwd)?;
    // Invariant: the entries past this count (hooks, signing) are the ones left out.
    process.env("GIT_CONFIG_COUNT", PERSON_GIT_CONFIG.to_string());
    process.env("GIT_TERMINAL_PROMPT", "0");
    if std::env::var_os("SSH_ASKPASS").is_none() {
        process.env("SSH_ASKPASS", "false");
    }
    process.env("SSH_ASKPASS_REQUIRE", "force");
    Ok(process)
}

/// The first executable `program` on PATH outside a tree a contained process writes. Temp roots
/// stay searched: nothing puts one on PATH in the field, and every git shim in the suite lives there.
fn host_program(program: &str, cwd: &Path) -> Option<PathBuf> {
    let home = crate::plugin::home();
    let search = (home.as_deref())
        .and_then(crate::plugin::search_path)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_else(|| "/usr/bin:/bin".into());
    host_program_on(program, cwd, home.as_deref(), &search)
}

fn host_program_on(
    program: &str,
    cwd: &Path,
    home: Option<&Path>,
    search: &std::ffi::OsStr,
) -> Option<PathBuf> {
    let cwds = [Some(cwd.to_path_buf()), std::env::current_dir().ok()];
    let trees: Vec<PathBuf> = (cwds.into_iter().flatten())
        .map(|dir| git_root(&dir).unwrap_or(dir))
        .chain(
            home.iter()
                .flat_map(|home| [home.join(".yi/lanes"), home.join(".yi/forks")]),
        )
        .filter_map(|tree| tree.canonicalize().ok())
        .filter(|tree| tree.parent().is_some())
        .collect();
    // A path someone configured (`lanes.land`) is no PATH lookup, and is held to the same rule: a
    // relative one resolves in the lane, and the canonical target is judged, never the spelling.
    let outside = |real: &Path| {
        crate::exec::is_executable_file(real) && !trees.iter().any(|tree| real.starts_with(tree))
    };
    if program.contains('/') {
        let real = cwd.join(program).canonicalize().ok()?;
        return outside(&real).then_some(real);
    }
    std::env::split_paths(search)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(program))
        .filter(|path| path.exists())
        .filter_map(|path| path.canonicalize().ok())
        .find(|real| outside(real))
}

/// Config the host's git takes from nobody: most of these run code, and a contained process can
/// reach a tree's hooks path and its config. Env, so a git's own argv reads the same.
const HOST_GIT_CONFIG: [(&str, &str); 7] = [
    ("core.fsmonitor", "false"),
    // A planted gitlink's `.git` would send `status` into a git with that repository's config.
    ("diff.ignoreSubmodules", "dirty"),
    ("core.hooksPath", "/dev/null"),
    ("commit.gpgsign", "false"),
    ("tag.gpgsign", "false"),
    // By a person's own choice of these, git writes the shared config as it makes a worktree or a
    // branch, and another Yi puts that back.
    ("worktree.useRelativePaths", "false"),
    ("branch.autoSetupMerge", "true"),
];

/// How many of [`HOST_GIT_CONFIG`] hold for [`person_git`] too.
const PERSON_GIT_CONFIG: usize = 2;

/// A caller's repository context never redirects the host's git; identity and transport stay.
fn host_git_config(process: &mut Command) {
    const CONTEXT: [&str; 10] = [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_COMMON_DIR",
        "GIT_NAMESPACE",
        "GIT_PREFIX",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
    ];
    for (variable, _) in std::env::vars_os() {
        let name = variable.to_string_lossy();
        if CONTEXT.contains(&name.as_ref())
            || name.starts_with("GIT_CONFIG_KEY_")
            || name.starts_with("GIT_CONFIG_VALUE_")
        {
            process.env_remove(&variable);
        }
    }
    process.env("GIT_CONFIG_COUNT", HOST_GIT_CONFIG.len().to_string());
    for (index, (key, value)) in HOST_GIT_CONFIG.iter().enumerate() {
        process.env(format!("GIT_CONFIG_KEY_{index}"), key);
        process.env(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
}

#[derive(Debug, Clone)]
pub struct CommandCapture {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: Option<i32>,
    pub cancelled: bool,
    pub truncated: bool,
    pub kill_error: Option<String>,
    /// When a stream was cut and a recovery dir was given, the pointer to a file with every byte
    /// of both streams, interleaved as they arrived.
    pub spill: Option<String>,
    /// Bytes kept over bytes received, summed over both streams, when a stream was cut.
    pub cut: Option<(usize, usize)>,
    /// Whether stdout itself was cut, which a caller listing it judges apart from stderr's noise.
    pub stdout_cut: bool,
    /// What the host says about this run past its output, printed whole: an egress refusal.
    pub rows: Vec<String>,
}

impl CommandCapture {
    /// What a cut capture ends with: the spill that holds every byte, else the bare cut.
    pub fn cut_note(&self) -> Option<String> {
        let kept = self.spill.clone();
        self.truncated
            .then(|| kept.unwrap_or_else(|| "[output truncated]".to_owned()))
    }

    /// The one row naming a cut capture: kept over total bytes, the cap, and the file with the rest,
    /// shaped as a `[full output, …: path]` pointer when a file holds it, so [`spill_path`] reads it.
    pub fn cut_row(&self) -> Option<String> {
        let (kept, total) = self.cut.filter(|_| self.truncated)?;
        let cut = format!("kept {kept} of {total} bytes (OUTPUT_CAP {OUTPUT_CAP} per stream)");
        Some(match self.spill.as_deref().and_then(spill_path) {
            Some((label, path)) => format!("[full output, {cut}, {label}: {path}]"),
            None => format!("[capture cut: {cut}; no file kept the rest]"),
        })
    }

    /// The pointer the reducer ends a cut capture with: its cut row, when a file holds the rest.
    pub(crate) fn kept(&self) -> Option<String> {
        self.spill.as_ref().and(self.cut_row())
    }

    /// The reduced text, and the cut row when that text points at no file.
    pub(crate) fn shown(&self, reduced: &crate::Reduced) -> Vec<String> {
        let body = (!reduced.text.is_empty()).then(|| reduced.text.clone());
        let row = self.cut_row().filter(|_| reduced.recovery.is_none());
        (body.into_iter().chain(row))
            .chain(self.rows.iter().cloned())
            .collect()
    }
}

/// The label (`every byte`, or the clip) and the path of a `[full output: …]` pointer.
pub fn spill_path(pointer: &str) -> Option<(&str, &str)> {
    let rest = pointer.strip_prefix("[full output")?.strip_suffix(']')?;
    let (clip, path) = rest.split_once(": ")?;
    Some((clip.strip_prefix(", ").unwrap_or("every byte"), path))
}

/// Incident: a `git commit` killed outright at its time limit left `index.lock`, and three
/// sessions stopped for the user to remove it. A stop is asked for first; this long is waited.
const STOP_GRACE: Duration = Duration::from_secs(2);

/// Walk the descendants, ask all to stop, then kill the group, the shell and each walked pid: a
/// live grandchild holds the capture pipes. The group dies before the shell (macOS, EPERM).
fn kill_tree(child: &mut Child) -> Result<(), String> {
    // Walked before any signal, while a re-grouped child (GNU timeout's) still has its parent.
    // ponytail: one orphaned before the cancel escapes; a subreaper or cgroup needs libc (§18.3).
    #[cfg(unix)]
    let mut tree = descendants(child.id());
    #[cfg(unix)]
    let group = if stopped(child, tree.as_deref().unwrap_or_default()) {
        Ok(())
    } else {
        tree = held(child.id(), tree.unwrap_or_default());
        group_signal("KILL", child.id())
    };
    let shell = child
        .kill()
        .map_err(|error| format!("kill {}: {error}", child.id()));
    #[cfg(unix)]
    let tree = tree.and_then(|pids| pid_signal("KILL", &pids));
    #[cfg(unix)]
    group?;
    #[cfg(unix)]
    tree?;
    shell
}

/// The tree under `root` as it is now, held still so that nothing starts another program between
/// this look and the kill. Incident: a runner deaf to the stop began its next test in the grace.
#[cfg(unix)]
fn held(root: u32, mut pids: Vec<u32>) -> Result<Vec<u32>, String> {
    let _none_left = group_signal("STOP", root);
    loop {
        let _gone_already = pid_signal("STOP", &pids);
        match below([&[root], pids.as_slice()].concat()) {
            Ok(now) if now.len() > pids.len() => pids = now,
            Ok(_) => return Ok(pids),
            Err(error) => return pid_signal("KILL", &pids).and(Err(error)),
        }
    }
}

/// Prints when the process `$p` began, as its system has it.
/// Invariant: Linux cuts a program's name at 15 bytes, inside a letter too, so it is read as bytes.
pub const BEGAN: &str = r#"s=$(LC_ALL=C sed 's/.*) //' "/proc/$p/stat" 2>/dev/null | cut -d' ' -f20); [ -n "$s" ] || s=$(LC_ALL=C TZ=UTC0 /bin/ps -o lstart= -p "$p" 2>/dev/null); echo $s"#;

/// A program by its number and when it began: once it is gone its number is given out again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pid: u32,
    began: String,
}

impl Program {
    /// Nothing for 0 and 1 too, whose groups are the caller's own and every process there is.
    pub fn new(pid: u32, began: &str) -> Option<Self> {
        let began = began.trim().to_owned();
        (pid > 1 && !began.is_empty()).then_some(Self { pid, began })
    }

    /// The one a script wrote down: its number on a line, and what [`BEGAN`] printed.
    pub fn said(said: &str) -> Option<Self> {
        let (pid, began) = said.split_once('\n')?;
        Self::new(pid.parse().ok()?, began)
    }

    /// Whether it still runs: a zombie nobody reaps does not.
    #[cfg(unix)]
    pub fn runs(&self) -> bool {
        // No process group has this number, so only its own is asked for.
        Self::of(self.pid).as_ref() == Some(self) && alive(i32::MAX.unsigned_abs(), &[self.pid])
    }

    /// The program that has the number `pid` now.
    pub fn of(pid: u32) -> Option<Self> {
        let mut ask = command("sh");
        ask.args(["-c", BEGAN]).env("p", pid.to_string());
        let said = ask.stderr(Stdio::null()).output().ok()?.stdout;
        Self::new(pid, &String::from_utf8_lossy(&said))
    }

    /// Kills it, its group and all it started. What it left in its group keeps the number from
    /// every other program, so one that is gone has a group of its own or none.
    #[cfg(unix)]
    pub fn end(&self) {
        let now = Self::of(self.pid);
        if now.as_ref().is_some_and(|now| now != self) {
            return;
        }
        // Walked first: a killed program's children have another parent.
        let mut tree = descendants(self.pid).unwrap_or_default();
        tree.extend(now.map(|now| now.pid));
        let _not_a_leader = group_signal("KILL", self.pid);
        let _gone_already = pid_signal("KILL", &tree);
    }
}

/// True when the group is gone: it and each walked pid were asked to stop and given the grace.
/// A group that could not be asked is not waited on, and its kill reports why.
#[cfg(unix)]
fn stopped(child: &mut Child, pids: &[u32]) -> bool {
    let pgid = child.id();
    if group_signal("TERM", pgid).is_err() {
        return false;
    }
    let _asked = pid_signal("TERM", pids);
    let until = std::time::Instant::now().checked_add(STOP_GRACE);
    loop {
        // Reaped here: an exited shell left unreaped keeps its group signalable on Linux.
        let _reaped = child.try_wait();
        if !alive(pgid, pids) {
            return true;
        }
        if until.is_none_or(|until| std::time::Instant::now() >= until) {
            return group_signal("0", pgid).is_err();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether the group or any walked pid still runs. Incident: a container's pid 1 never reaps, so
/// a dead process stays a zombie that still takes `kill -0`; a zombie is gone.
#[cfg(target_os = "linux")]
fn alive(pgid: u32, pids: &[u32]) -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return false;
    };
    entries.flatten().any(|entry| {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            return false;
        };
        let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
        let mut after = stat
            .rsplit(')')
            .next()
            .unwrap_or_default()
            .split_whitespace();
        let (state, group) = (
            after.next(),
            after.nth(1).and_then(|group| group.parse::<u32>().ok()),
        );
        state != Some("Z") && (group == Some(pgid) || pids.contains(&pid))
    })
}

/// Whether the group or any walked pid still takes a signal.
#[cfg(all(unix, not(target_os = "linux")))]
fn alive(pgid: u32, pids: &[u32]) -> bool {
    command("/bin/sh")
        .arg("-c")
        .arg(r#"g="-$1"; shift; for p in "$g" "$@"; do kill -0 "$p" 2>/dev/null && exit 0; done; exit 1"#)
        .arg("kill")
        .arg(pgid.to_string())
        .args(pids.iter().map(u32::to_string))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Every pid whose parent chain reaches `root`; a fork mid-walk is left to the group kill.
#[cfg(unix)]
pub fn descendants(root: u32) -> Result<Vec<u32>, String> {
    below(vec![root])
}

/// The programs of `tree` past its first, and every one below any of them.
/// ponytail: linear scans over a table of hundreds; a HashSet if a tree reaches thousands.
#[cfg(unix)]
fn below(mut tree: Vec<u32>) -> Result<Vec<u32>, String> {
    let table = process_table()?;
    let mut next = 0;
    while let Some(&parent) = tree.get(next) {
        for &(pid, ppid) in &table {
            if ppid == parent && !tree.contains(&pid) {
                tree.push(pid);
            }
        }
        next += 1;
    }
    Ok(tree.split_off(1))
}

/// `(pid, ppid)` for every visible process. `/proc/<pid>/stat` comm may hold
/// spaces and parens, and is cut at 15 bytes, maybe inside a letter.
#[cfg(target_os = "linux")]
fn process_table() -> Result<Vec<(u32, u32)>, String> {
    let entries = std::fs::read_dir("/proc").map_err(|error| format!("/proc: {error}"))?;
    Ok(entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
            let stat = std::fs::read(entry.path().join("stat")).ok()?;
            let stat = String::from_utf8_lossy(&stat);
            let (_, rest) = stat.rsplit_once(") ")?;
            let ppid = rest.split_whitespace().nth(1)?.parse::<u32>().ok()?;
            Some((pid, ppid))
        })
        .collect())
}

/// macOS has no `/proc`; ps(1) is on every macOS. Slim Linux images that lack
/// ps are the benchmark target, and those read `/proc` above.
#[cfg(all(unix, not(target_os = "linux")))]
fn process_table() -> Result<Vec<(u32, u32)>, String> {
    let output = command("/bin/ps")
        .args(["-eo", "pid=,ppid="])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("/bin/ps: {error}"))?;
    if !output.status.success() {
        return Err(format!("/bin/ps -eo pid=,ppid=: {}", output.status));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            Some((fields.next()?.parse().ok()?, fields.next()?.parse().ok()?))
        })
        .collect())
}

/// Every running process named `name`, each with its working folder where that can be read.
#[cfg(target_os = "linux")]
pub fn cwds_of(name: &str) -> Result<Vec<(u32, Option<PathBuf>)>, String> {
    let entries = std::fs::read_dir("/proc").map_err(|error| format!("/proc: {error}"))?;
    Ok(entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<u32>().ok()?;
            let comm = std::fs::read_to_string(entry.path().join("comm")).ok()?;
            let cwd = std::fs::read_link(entry.path().join("cwd")).ok();
            // Incident: a container's pid 1 never reaps, and a defunct git has no folder to read.
            let stat = std::fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
            let defunct = stat
                .rsplit(')')
                .next()
                .is_some_and(|rest| rest.trim_start().starts_with('Z'));
            (comm.trim_end() == name && !defunct).then_some((pid, cwd))
        })
        .collect())
}

/// macOS has no `/proc`: ps(1) names the processes and lsof(8) their folders. A pid lsof leaves
/// out, gone or another user's, comes back with no folder.
#[cfg(all(unix, not(target_os = "linux")))]
pub fn cwds_of(name: &str) -> Result<Vec<(u32, Option<PathBuf>)>, String> {
    let read = |program: &str, args: &[&str]| {
        let run = command(program).args(args).stdin(Stdio::null()).output();
        run.map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
            .map_err(|error| format!("{program}: {error}"))
    };
    let listed = read("/bin/ps", &["-axo", "pid=,comm="])?;
    let pids: Vec<u32> = (listed.lines())
        .filter_map(|line| line.trim_start().split_once(' '))
        .filter(|(_, comm)| {
            Path::new(comm.trim())
                .file_name()
                .is_some_and(|base| base == name)
        })
        .filter_map(|(pid, _)| pid.parse().ok())
        .collect();
    if pids.is_empty() {
        return Ok(Vec::new());
    }
    let wanted = pids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    // Incident: lsof first closes every descriptor up to its limit, and under an unlimited one
    // that is two billion calls, so releasing a lane hung.
    let capped = "ulimit -n 1024; exec /usr/sbin/lsof -a -d cwd -Fn -p \"$1\"";
    let folders = read("/bin/sh", &["-c", capped, "sh", &wanted])?;
    let mut found = std::collections::HashMap::new();
    let mut pid = None;
    for line in folders.lines() {
        if let Some(id) = line.strip_prefix('p') {
            pid = id.parse::<u32>().ok();
        } else if let (Some(pid), Some(folder)) = (pid, line.strip_prefix('n')) {
            found.insert(pid, PathBuf::from(folder));
        }
    }
    Ok((pids.into_iter())
        .map(|pid| (pid, found.remove(&pid)))
        .collect())
}

/// A walked pid already killed and reaped fails its own operand, so the exit status says nothing.
/// ponytail: a pid reused inside the walk-to-kill window, now the grace, takes the signal.
#[cfg(unix)]
fn pid_signal(signal: &str, pids: &[u32]) -> Result<(), String> {
    if pids.is_empty() {
        return Ok(());
    }
    command("/bin/sh")
        .arg("-c")
        .arg(r#"s="-$1"; shift; kill "$s" "$@""#)
        .arg("kill")
        .arg(signal)
        .args(pids.iter().map(u32::to_string))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(drop)
        .map_err(|error| format!("/bin/sh: {error}"))
}

/// Incident: slim images ship no `kill(1)`, and its dropped ENOENT left timed-out `python3`
/// jobs running. No `libc` (§18.3): the shell's builtin, in the one form dash and bash parse.
#[cfg(unix)]
pub fn group_signal(signal: &str, pgid: u32) -> Result<(), String> {
    let status = command("/bin/sh")
        .args([
            "-c",
            r#"kill "-$1" "-$2""#,
            "kill",
            signal,
            &pgid.to_string(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|error| format!("/bin/sh: {error}"))?;
    if status.success() {
        return Ok(());
    }
    Err(format!("kill -{signal} -{pgid}: {status}"))
}

/// Incident: keeping only the first `cap` bytes lost a long build's last lines, where its verdict
/// is. The first half and a rolling last half are kept, and the middle is counted.
fn drain_capped(
    mut reader: impl Read,
    cap: usize,
    live: Option<&LiveOutput>,
    (spill, stream): (&Mutex<Spill>, Stream),
) -> (String, Option<(usize, usize)>) {
    let head_cap = cap / 2;
    let tail_cap = cap.saturating_sub(head_cap);
    let mut head = Vec::new();
    let mut tail = VecDeque::new();
    let mut omitted: usize = 0;
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let bytes = chunk.get(..n).unwrap_or(&[]);
                if let Some(live) = live {
                    live.push(bytes);
                }
                if let Ok(mut spill) = spill.lock() {
                    spill.write_to(stream, bytes);
                }
                let room = head_cap.saturating_sub(head.len());
                head.extend(bytes.iter().take(room));
                tail.extend(bytes.iter().skip(room));
                let excess = tail.len().saturating_sub(tail_cap);
                tail.drain(..excess);
                omitted = omitted.saturating_add(excess);
            }
        }
    }
    let tail = tail.make_contiguous();
    if omitted == 0 {
        head.extend_from_slice(tail);
        return (String::from_utf8_lossy(&head).into_owned(), None);
    }
    let kept = head.len().saturating_add(tail.len());
    let cut = (kept, kept.saturating_add(omitted));
    let head = String::from_utf8_lossy(&head);
    let tail = String::from_utf8_lossy(tail);
    (
        format!("{head}\n[{omitted} bytes omitted from the middle]\n{tail}"),
        Some(cut),
    )
}

/// A command's pipe, read to its end or, once the command was `ended`, for [`DRAIN`] more.
/// Incident: on macOS a program started at the same instant can hold it too, and is not ours.
struct Piped {
    chunks: std::sync::mpsc::Receiver<Vec<u8>>,
    ended: Arc<OnceLock<std::time::Instant>>,
    left: VecDeque<u8>,
}

impl Piped {
    fn new(
        mut pipe: impl Read + Send + 'static,
        ended: &Arc<OnceLock<std::time::Instant>>,
    ) -> Self {
        let (chunk, chunks) = std::sync::mpsc::sync_channel(8);
        std::thread::spawn(move || {
            let mut bytes = [0_u8; 8192];
            while let Ok(n @ 1..) = pipe.read(&mut bytes)
                && chunk
                    .send(bytes.get(..n).unwrap_or_default().to_vec())
                    .is_ok()
            {}
        });
        Self {
            chunks,
            ended: Arc::clone(ended),
            left: VecDeque::new(),
        }
    }
}

impl Read for Piped {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        use std::sync::mpsc::RecvTimeoutError::Timeout;
        while self.left.is_empty() && self.ended.get().is_none_or(|at| at.elapsed() < DRAIN) {
            match self.chunks.recv_timeout(DRAIN) {
                Ok(chunk) => self.left = chunk.into(),
                Err(Timeout) => {}
                Err(_) => break,
            }
        }
        self.left.read(bytes)
    }
}

/// Incident: waiting under the guard parked the cancel watchdog on the same lock, so an early
/// pipe-closer could not be killed. Released between polls; a reap sets `done` under it.
fn wait_polled(child: &Mutex<Child>, done: &AtomicBool) -> Result<Option<i32>, String> {
    let mut pace = yi_types::backoff::backoff(Duration::from_millis(20));
    loop {
        let mut guard = child.lock().map_err(|_| "child lock poisoned".to_owned())?;
        let polled = guard
            .try_wait()
            .map_err(|error| format!("wait failed: {error}"))?;
        if let Some(status) = polled {
            done.store(true, Ordering::SeqCst);
            return Ok(status.code());
        }
        drop(guard);
        std::thread::sleep(pace());
    }
}

pub fn run_captured(
    command: Command,
    stdin: Option<Vec<u8>>,
    cancelled: &CancelFlag,
    cap: usize,
) -> Result<CommandCapture, String> {
    run_captured_live(command, stdin, cancelled, cap, None, None)
}

/// How long what a program printed is still read once the program is over.
const DRAIN: Duration = Duration::from_millis(500);

/// Runs `command`, its words going to `live`: its exit code, and whether `cancelled` stopped it.
/// Incident: a hook's `server &` kept the pipes open, and a commit already made waited on it.
pub fn run_told(
    command: Command,
    cancelled: &CancelFlag,
    live: &Arc<LiveOutput>,
) -> Result<(Option<i32>, bool), String> {
    let (mut child, _) = spawn_captured(command, Stdio::null())?;
    let (reading, drained) = std::sync::mpsc::channel::<()>();
    let out = child.stdout.take().map(|pipe| Box::new(pipe) as Box<_>);
    let err = child.stderr.take().map(|pipe| Box::new(pipe) as Box<_>);
    let pipes: [Option<Box<dyn Read + Send>>; 2] = [out, err];
    for mut pipe in pipes.into_iter().flatten() {
        let (live, reading) = (Arc::clone(live), reading.clone());
        // It reads on for as long as anyone writes, so what was left behind never meets a dead pipe.
        std::thread::spawn(move || {
            let _reading = reading;
            let mut chunk = [0_u8; 8192];
            while let Ok(n @ 1..) = pipe.read(&mut chunk) {
                live.push(chunk.get(..n).unwrap_or_default());
            }
        });
    }
    drop(reading);
    let mut stopped = false;
    let code = loop {
        let over = child.try_wait();
        if let Some(status) = over.map_err(|error| format!("wait failed: {error}"))? {
            break status.code();
        }
        if !stopped && cancelled() {
            stopped = true;
            let _the_next_wait_tells = kill_tree(&mut child);
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let _both_ended_or_someone_else_writes = drained.recv_timeout(DRAIN);
    Ok((code, stopped))
}

pub fn run_captured_until(
    command: Command,
    stdin: Option<Vec<u8>>,
    cancelled: Option<&CancelFlag>,
    timeout: Duration,
    cap: usize,
) -> Result<CommandCapture, String> {
    let until = std::time::Instant::now().checked_add(timeout);
    let caller = cancelled.map(Arc::clone);
    let stop: CancelFlag = Arc::new(move || {
        caller.as_ref().is_some_and(|caller| caller())
            || until.is_some_and(|until| std::time::Instant::now() >= until)
    });
    run_captured(command, stdin, &stop, cap)
}

pub(crate) fn run_captured_live(
    command: Command,
    stdin: Option<Vec<u8>>,
    cancelled: &CancelFlag,
    cap: usize,
    live: Option<Arc<LiveOutput>>,
    spill_dir: Option<&std::path::Path>,
) -> Result<CommandCapture, String> {
    let input = if stdin.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    let (child, program) = spawn_captured(command, input)?;
    run_child_captured_live(child, &program, stdin, cancelled, cap, live, spill_dir)
}

/// Runs `command` to its end with `lock` as its stdin, so the lock outlives a host that dies, and
/// with its pid and `note` in that file meanwhile, for [`group_signal`] from any host.
pub fn run_locked(
    command: Command,
    mut lock: &std::fs::File,
    note: &str,
    cap: usize,
) -> Result<CommandCapture, String> {
    use std::io::Seek as _;
    let held = lock.try_clone().map_err(|error| error.to_string())?;
    let (child, program) = spawn_captured(command, Stdio::from(held))?;
    let _only_a_stop_reads_it = lock
        .rewind()
        .and_then(|()| lock.write_all(format!("{}\0{note}", child.id()).as_bytes()));
    let never: CancelFlag = Arc::new(|| false);
    run_child_captured_live(child, &program, None, &never, cap, None, None)
}

pub(crate) fn spawn_captured(
    mut command: Command,
    stdin: Stdio,
) -> Result<(Child, String), String> {
    command
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // The group `kill_tree` signals: descendants inherit it, and killing the
    // pid alone would leave them holding the pipes drained below.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let program = command.get_program().to_string_lossy().into_owned();
    let spawned = yi_types::trace::span("proc.spawn").arg("program", program.clone());
    let child = command
        .spawn()
        .map_err(|error| format!("failed to spawn: {error}"))?;
    drop(spawned);
    Ok((child, program))
}

pub(crate) fn run_child_captured_live(
    mut child: Child,
    program: &str,
    stdin: Option<Vec<u8>>,
    cancelled: &CancelFlag,
    cap: usize,
    live: Option<Arc<LiveOutput>>,
    spill_dir: Option<&std::path::Path>,
) -> Result<CommandCapture, String> {
    let _running = yi_types::trace::span("proc.run").arg("program", program);

    if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
        std::thread::spawn(move || {
            let _ignored_broken_pipe = pipe.write_all(&bytes);
        });
    }
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let child: Arc<Mutex<Child>> = Arc::new(Mutex::new(child));
    let ended = Arc::new(OnceLock::new());
    let done = Arc::new(AtomicBool::new(false));
    let was_cancelled = Arc::new(AtomicBool::new(false));

    // Incident: a 50 ms watchdog sleep, joined after the reap, floored every command at 50 ms.
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let watchdog = {
        let child = Arc::clone(&child);
        let done = Arc::clone(&done);
        let was_cancelled = Arc::clone(&was_cancelled);
        let cancelled = Arc::clone(cancelled);
        let ended = Arc::clone(&ended);
        std::thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                if cancelled() {
                    was_cancelled.store(true, Ordering::SeqCst);
                    // A poisoned lock surfaces from `wait_polled` below; a reaped pid is not ours.
                    let error = child
                        .lock()
                        .ok()
                        .filter(|_| !done.load(Ordering::SeqCst))
                        .and_then(|mut child| kill_tree(&mut child).err());
                    ended.get_or_init(std::time::Instant::now);
                    return error;
                }
                match stopped.recv_timeout(Duration::from_millis(50)) {
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    _ => return None,
                }
            }
            None
        })
    };

    let stderr_live = live.clone();
    let stderr_pipe = stderr_pipe.map(|pipe| Piped::new(pipe, &ended));
    let stdout_pipe = stdout_pipe.map(|pipe| Piped::new(pipe, &ended));
    let spill = Arc::new(Mutex::new(Spill::new(spill_dir)));
    let stderr_spill = Arc::clone(&spill);
    let stderr_reader = std::thread::spawn(move || match stderr_pipe {
        Some(pipe) => drain_capped(
            pipe,
            cap,
            stderr_live.as_deref(),
            (&stderr_spill, Stream::Err),
        ),
        None => (String::new(), None),
    });
    let (stdout, stdout_cut) = match stdout_pipe {
        Some(pipe) => drain_capped(pipe, cap, live.as_deref(), (&spill, Stream::Out)),
        None => (String::new(), None),
    };
    let (stderr, stderr_cut) = stderr_reader
        .join()
        .unwrap_or_else(|_| (String::new(), None));

    let waited = wait_polled(&child, &done);
    done.store(true, Ordering::SeqCst);
    drop(stop);
    let kill_error = watchdog
        .join()
        .unwrap_or_else(|_| Some("the cancel watchdog panicked".to_owned()));

    let cut = match (stdout_cut, stderr_cut) {
        (None, None) => None,
        (out, err) => {
            let (kept, total) = out.unwrap_or_default();
            let (err_kept, err_total) = err.unwrap_or_default();
            Some((
                kept.saturating_add(err_kept),
                total.saturating_add(err_total),
            ))
        }
    };
    let truncated = cut.is_some();
    let spill = spill.lock().ok().filter(|_| truncated);
    Ok(CommandCapture {
        stdout,
        stderr,
        exit_code: waited?,
        cancelled: was_cancelled.load(Ordering::SeqCst),
        truncated,
        kill_error,
        spill: spill.and_then(|mut spill| spill.keep()),
        cut,
        stdout_cut: stdout_cut.is_some(),
        rows: Vec::new(),
    })
}

/// `$VISUAL`/`$EDITOR`, default `vi`, with the tty inherited.
pub fn edit_file(path: &std::path::Path) -> (String, std::io::Result<std::process::ExitStatus>) {
    let editor = std::env::var("VISUAL")
        .or_else(|_| std::env::var("EDITOR"))
        .unwrap_or_else(|_| "vi".to_owned());
    let status = command(&editor)
        .arg(path)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status();
    (editor, status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    type Fallible = Result<(), Box<dyn std::error::Error>>;

    /// Dies with a capture that cannot say which stream was cut: a caller listing stdout read a
    /// cut stderr as a cut list, and called a whole list partial.
    #[test]
    fn a_capture_names_the_stream_it_cut() -> Fallible {
        let run = |script: &str| -> Result<CommandCapture, String> {
            let mut shell = command("sh");
            shell.args(["-c", script]);
            run_captured_until(shell, None, None, std::time::Duration::from_secs(20), 10)
        };
        let noisy = run("echo ok; head -c 100 /dev/zero >&2")?;
        assert_eq!((noisy.stdout_cut, noisy.cut.is_some()), (false, true));
        let long = run("head -c 100 /dev/zero | tr '\\0' x")?;
        assert!(long.stdout_cut);
        Ok(())
    }

    /// A PATH entry that is missing, dangling, relative, inside the tree, or a link into it must
    /// never win; only the real program outside the tree does.
    #[test]
    fn host_program_skips_every_path_entry_that_is_not_an_outside_program() -> Fallible {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let base = crate::scratch::Scratch::new("yi-host-program")?;
        let join = |name: &str| base.join(name);
        let (tree, bin, outside, links) = (join("tree"), join("tree/bin"), join("out"), join("ln"));
        let relative = join("rel");
        for dir in [&bin, &outside, &links, &join("dangling"), &relative] {
            std::fs::create_dir_all(dir)?;
        }
        for dir in [&bin, &outside, &relative] {
            std::fs::write(dir.join("prog"), "#!/bin/sh\n")?;
            std::fs::set_permissions(dir.join("prog"), std::fs::Permissions::from_mode(0o755))?;
        }
        symlink(bin.join("prog"), links.join("prog"))?;
        symlink(join("gone"), join("dangling/prog"))?;
        // Spelled from the process cwd, so it resolves to a real outside program if the walk follows it.
        let up = std::env::current_dir()?.components().count() - 1;
        let spelled = (0..up)
            .fold(PathBuf::new(), |path, _| path.join(".."))
            .join(relative.strip_prefix("/")?);
        let near = [join("missing"), join("dangling"), bin, links, spelled];
        let on = |dirs: &[PathBuf]| {
            let search = std::env::join_paths(dirs)?;
            Ok::<_, Box<dyn std::error::Error>>(host_program_on("prog", &tree, None, &search))
        };
        assert_eq!(on(&near)?, None);
        let all = [near.as_slice(), std::slice::from_ref(&outside)].concat();
        assert_eq!(on(&all)?, Some(outside.join("prog").canonicalize()?));
        Ok(())
    }

    /// A spawn missing these runs the daemon with no box: its Chrome could read every file.
    #[test]
    fn a_spawn_gives_the_browser_daemon_its_boxed_config() -> Fallible {
        let home = std::env::temp_dir().join(format!("yi-plugin-env-{}", std::process::id()));
        let plugin = crate::plugin::Plugin::named(crate::plugin::BROWSER).ok_or("no row")?;
        std::fs::create_dir_all(plugin.dir(&home))?;
        for file in [crate::plugin::BROWSER, "config.json", "chrome-box"] {
            std::fs::write(plugin.dir(&home).join(file), "#!/bin/sh\n")?;
        }
        let mut process = command("/usr/bin/true");
        plugin_env(&mut process, &home);
        let config = (process.get_envs())
            .find(|(name, _)| *name == "AGENT_BROWSER_CONFIG")
            .and_then(|(_, value)| value);
        let wanted = plugin.dir(&home).join("config.json");
        assert_eq!(config, Some(wanted.as_os_str()));
        std::fs::remove_dir_all(&home)?;
        Ok(())
    }

    /// Dies with a program whose name Linux cut inside a letter left out of its parent's tree, so
    /// that a stop never ends it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_program_with_a_cut_name_is_in_the_table() -> Fallible {
        let name = std::fs::read("/proc/self/comm")?;
        std::fs::write("/proc/self/comm", "a) S 1 (日本語の道具")?;
        let table = process_table();
        let cut = std::fs::read("/proc/self/comm")?;
        std::fs::write("/proc/self/comm", name)?;
        assert!(std::str::from_utf8(&cut).is_err(), "{cut:?}");
        let own = std::process::id();
        assert!(table?.iter().any(|(pid, _)| *pid == own));
        Ok(())
    }

    #[test]
    fn an_uncut_stream_is_decoded_whole() {
        let text = "é".repeat(12);
        let spill = Mutex::new(Spill::new(None));
        assert_eq!(
            drain_capped(text.as_bytes(), 35, None, (&spill, Stream::Out)),
            (text, None)
        );
    }

    #[test]
    fn a_dotdot_cwd_never_climbs_to_a_sibling_repo() -> Fallible {
        let base = std::env::temp_dir().join(format!("yi-git-root-{}", std::process::id()));
        let (repo, scratch) = (base.join("repo"), base.join("scratch"));
        std::fs::create_dir_all(repo.join(".git"))?;
        std::fs::create_dir_all(repo.join("src"))?;
        std::fs::create_dir_all(&scratch)?;
        assert_eq!(
            git_root(&repo.join("..").join("scratch")),
            None,
            "a dotted path is not an ancestor of the repo it passes through"
        );
        assert_eq!(
            git_root(&repo.join("..").join("scratch").join("missing")),
            None,
            "an unresolvable dotted path does not fall back to the lexical walk"
        );
        assert_eq!(git_root(&scratch), None);
        assert_eq!(
            git_root(&repo.join("src")),
            Some(yi_permission::lexical_normalize(&repo))
        );
        std::fs::remove_dir_all(&base)?;
        Ok(())
    }

    #[test]
    fn a_dotdot_past_a_symlink_resolves_on_disk() -> Fallible {
        let base = std::env::temp_dir().join(format!("yi-git-root-link-{}", std::process::id()));
        let (deep, wrong) = (base.join("x/y"), base.join("repo"));
        std::fs::create_dir_all(deep.join("..").join("repo/.git"))?;
        std::fs::create_dir_all(wrong.join(".git"))?;
        std::os::unix::fs::symlink(&deep, base.join("link"))?;
        assert_eq!(
            git_root(&base.join("link").join("..").join("repo")),
            Some(std::fs::canonicalize(base.join("x/repo"))?),
            "`..` after a symlink lands where the kernel lands, not where the text says"
        );
        std::fs::remove_dir_all(&base)?;
        Ok(())
    }

    #[test]
    fn a_quick_command_is_not_held_by_the_watchdog() -> Fallible {
        let never: CancelFlag = Arc::new(|| false);
        let started = Instant::now();
        for _ in 0..5 {
            let capture = run_captured(command("true"), None, &never, OUTPUT_CAP)?;
            assert_eq!(capture.exit_code, Some(0));
        }
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(200),
            "five runs took {elapsed:?}"
        );
        Ok(())
    }

    #[test]
    fn cancel_kills_a_child_that_closed_its_own_pipes() -> Fallible {
        let mut shell = command("sh");
        shell.arg("-c").arg("exec >/dev/null 2>&1; sleep 5");
        let deadline = Instant::now() + Duration::from_millis(300);
        let cancelled: CancelFlag = Arc::new(move || Instant::now() >= deadline);
        let started = Instant::now();
        let capture = run_captured(shell, None, &cancelled, OUTPUT_CAP)?;
        let elapsed = started.elapsed();
        assert!(capture.cancelled);
        assert_eq!(
            capture.exit_code, None,
            "the sleep exited on its own, so nothing was signalled"
        );
        assert!(elapsed < Duration::from_millis(2500), "waited {elapsed:?}");
        Ok(())
    }

    #[test]
    fn a_process_group_dies_with_no_kill_binary_on_path() -> Fallible {
        if std::env::var_os("PATH").is_none_or(|path| path != "/nonexistent") {
            let rerun = command(std::env::current_exe()?)
                .args([
                    "--exact",
                    "process::tests::a_process_group_dies_with_no_kill_binary_on_path",
                ])
                .env("PATH", "/nonexistent")
                .output()?;
            let stdout = String::from_utf8_lossy(&rerun.stdout);
            assert!(
                rerun.status.success() && stdout.contains("1 passed"),
                "{stdout}"
            );
            return Ok(());
        }
        let mut pipeline = command("/bin/sh");
        pipeline.arg("-c").arg("/bin/sleep 30 | /bin/cat");
        let deadline = Instant::now() + Duration::from_millis(300);
        let cancelled: CancelFlag = Arc::new(move || Instant::now() >= deadline);
        let started = Instant::now();
        let capture = run_captured(pipeline, None, &cancelled, OUTPUT_CAP)?;
        let elapsed = started.elapsed();
        assert!(capture.cancelled);
        assert!(
            elapsed < Duration::from_secs(2),
            "the group outlived the kill and held stdout for {elapsed:?}"
        );
        Ok(())
    }

    #[test]
    fn a_grandchild_that_left_the_group_dies_with_the_tree() -> Fallible {
        // GNU timeout's setpgid, as python 3.2+ spells it. The grandchild inherits stdout, so
        // while it lives the drain cannot finish; no python3 means no "ready", a failure.
        let mut shell = command("sh");
        shell.arg("-c").arg(
            "python3 -c 'import os, subprocess, time; subprocess.Popen([\"sleep\", \"30\"], preexec_fn=os.setpgrp); print(\"ready\", flush=True); time.sleep(30)'",
        );
        let deadline = Instant::now() + Duration::from_secs(2);
        let cancelled: CancelFlag = Arc::new(move || Instant::now() >= deadline);
        let started = Instant::now();
        let capture = run_captured(shell, None, &cancelled, OUTPUT_CAP)?;
        let elapsed = started.elapsed();
        assert!(capture.stdout.contains("ready"), "{}", capture.stderr);
        assert!(capture.cancelled);
        assert!(
            elapsed < Duration::from_secs(6),
            "the re-grouped grandchild outlived the kill and held stdout for {elapsed:?}"
        );
        Ok(())
    }

    /// Invariant: the root comes back in the spelling the caller typed, so a walker comparing it
    /// against that path's own ancestors still finds it.
    #[cfg(unix)]
    #[test]
    fn a_symlinked_cwd_keeps_the_root_in_the_spelling_the_caller_typed() -> Fallible {
        let dir = crate::scratch::Scratch::new("yi-git-root")?;
        std::fs::create_dir_all(dir.join("real").join("src"))?;
        std::fs::create_dir_all(dir.join("real").join(".git"))?;
        std::os::unix::fs::symlink(dir.join("real"), dir.join("link"))?;
        let link = dir.join("link");
        let root = super::git_root(&link.join("src"));
        assert_eq!(root.as_deref(), Some(link.as_path()));
        let above: Vec<&std::path::Path> = link.ancestors().collect();
        assert_eq!(
            above.iter().position(|dir| root.as_deref() == Some(*dir)),
            Some(0)
        );
        Ok(())
    }

    #[test]
    fn a_parent_step_never_borrows_a_neighbours_repository() -> Fallible {
        let base = std::env::temp_dir()
            .canonicalize()?
            .join(format!("yi-git-root-parent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (repo, other) = (base.join("repo"), base.join("other"));
        std::fs::create_dir_all(repo.join("nested"))?;
        std::fs::create_dir_all(&other)?;
        std::fs::write(repo.join(".git"), "gitdir: elsewhere")?;
        assert_eq!(
            git_root(&other.join("..").join("repo").join("nested")).as_deref(),
            Some(repo.as_path())
        );
        assert_eq!(
            git_root(&repo.join("nested").join("..").join("..").join("other")),
            None
        );
        let _ = std::fs::remove_dir_all(&base);
        Ok(())
    }
}
