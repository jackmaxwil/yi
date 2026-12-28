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

mod tree;

use tree::kill_tree;
pub use tree::{BEGAN, Program, cwds_of, descendants, end_group, group_signal};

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
    let (_, resolved) = host_program(program, cwd).ok_or_else(|| HostRefused::Missing {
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

/// A program Yi found, for a command of a person's own to start the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPath {
    /// As PATH has it: rustup's `cargo` is a link to a program that goes by the name it is called.
    pub path: PathBuf,
    /// No other stands before it, so whatever looks for the name itself comes to this one.
    pub first: bool,
}

/// What [`host_command`] starts for `program`.
pub fn host_path(program: &str, cwd: &Path) -> Option<HostPath> {
    host_program(program, cwd).map(|(found, _)| found)
}

/// The first executable `program` on PATH outside a tree a contained process writes, and its target.
/// Temp roots stay searched: no PATH in the field has one, and the suite's git shims live there.
fn host_program(program: &str, cwd: &Path) -> Option<(HostPath, PathBuf)> {
    let home = crate::plugin::home();
    let search = (home.as_deref())
        .and_then(crate::plugin::search_path)
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_else(|| "/usr/bin:/bin".into());
    let own = std::env::current_dir().ok();
    host_program_on(program, cwd, own.as_deref(), home.as_deref(), &search)
}

/// The folder in another repository that the `.git` file of a linked worktree names. An agent can
/// write that file, so it is a file alone, of a bounded length, and only ever adds a project.
fn made_from(repo: &Path) -> Option<PathBuf> {
    use std::os::unix::{ffi::OsStrExt as _, fs::OpenOptionsExt as _};
    // `O_NONBLOCK`: a pipe that is put there would hold the open until something writes to it.
    const NONBLOCK: i32 = if cfg!(target_os = "linux") { 0o4000 } else { 4 };
    let mut options = std::fs::OpenOptions::new();
    let options = options.read(true).custom_flags(NONBLOCK);
    let (file, mut said) = (options.open(repo.join(".git")).ok()?, Vec::new());
    file.metadata().ok().filter(std::fs::Metadata::is_file)?;
    file.take(8 << 10).read_to_end(&mut said).ok()?;
    let named = said.strip_prefix(b"gitdir:")?.trim_ascii();
    Some(repo.join(std::ffi::OsStr::from_bytes(named)))
}

/// `own` is this process's folder, a project as `cwd` is one.
fn host_program_on(
    program: &str,
    cwd: &Path,
    own: Option<&Path>,
    home: Option<&Path>,
    search: &std::ffi::OsStr,
) -> Option<(HostPath, PathBuf)> {
    let real = |dir: &Path| dir.canonicalize().ok();
    let tree = |dir: &Path| git_root(dir).unwrap_or_else(|| dir.to_path_buf());
    let person = home.and_then(real);
    // Incident: a server started from the home folder said that no cargo is installed. That folder
    // holds the person's own programs; any other the server was started in is a project.
    let server = own.filter(|dir| real(dir) != person).map(tree);
    // A worktree or a nested repository is in another, whose programs are a project's as well.
    let up = |dir: PathBuf| {
        std::iter::successors(git_root(&dir), |repo| git_root(repo.parent()?)).collect::<Vec<_>>()
    };
    let over = real(cwd).map(up).unwrap_or_default();
    // Incident: a chat's own checkout under `~/.yi/lanes` ran a planted `git` of its project.
    let made = over.iter().filter_map(|repo| made_from(repo)).flat_map(up);
    let over = (made.chain(over.iter().cloned()))
        .filter(|repo| !person.as_ref().is_some_and(|home| home.starts_with(repo)));
    let trees: Vec<PathBuf> = std::iter::once(tree(cwd))
        .chain(server)
        .chain(over)
        .chain(
            home.iter()
                .flat_map(|home| [home.join(".yi/lanes"), home.join(".yi/forks")]),
        )
        .filter_map(|tree| tree.canonicalize().ok())
        .filter(|tree| tree.parent().is_some())
        .collect();
    // A path someone configured (`lanes.land`) is no PATH lookup, and is held to the same rule: a
    // relative one resolves in the lane, and the canonical target is judged, never the spelling.
    let clear = |real: &Path| !trees.iter().any(|tree| real.starts_with(tree));
    let found = |path: PathBuf, first: bool| {
        let real = path.canonicalize().ok()?;
        let outside = crate::exec::is_executable_file(&real) && clear(&real);
        outside.then_some((HostPath { path, first }, real))
    };
    // On PATH a link in a project gives a program outside it whatever name it likes. One in the home
    // folder is the person's own, but not in a chat's folder or the server's below it.
    let within = |at: &Path, dir: Option<&Path>| {
        let dir = dir
            .and_then(real)
            .filter(|dir| Some(dir) != person.as_ref());
        dir.is_some_and(|dir| at.starts_with(dir))
    };
    let theirs = |at: &Path, tree: &Path| {
        let home = person.as_ref().filter(|home| home.starts_with(tree));
        home.is_some_and(|home| at.starts_with(home)) && !within(at, Some(cwd)) && !within(at, own)
    };
    let named = |path: &Path| {
        let at = path.parent().and_then(real);
        at.is_some_and(|at| !(trees.iter()).any(|tree| at.starts_with(tree) && !theirs(&at, tree)))
    };
    if program.contains('/') {
        return found(cwd.join(program), true);
    }
    let all = std::env::split_paths(search).filter(|dir| dir.is_absolute());
    let there = all
        .map(|dir| dir.join(program))
        .filter(|path| path.exists());
    there
        .enumerate()
        .filter(|(_, path)| named(path))
        .find_map(|(at, path)| found(path, at == 0))
}

/// Config the host's git takes from nobody: most of these run code, and a contained process can
/// reach a tree's hooks path and its config. Env, so a git's own argv reads the same.
const HOST_GIT_CONFIG: [(&str, &str); 8] = [
    ("core.fsmonitor", "false"),
    // Either would send git into a planted gitlink, where that repository's config names programs.
    ("diff.ignoreSubmodules", "dirty"),
    ("submodule.recurse", "false"),
    ("core.hooksPath", "/dev/null"),
    ("commit.gpgsign", "false"),
    ("tag.gpgsign", "false"),
    // By a person's own choice of these, git writes the shared config as it makes a worktree or a
    // branch, and another Yi puts that back.
    ("worktree.useRelativePaths", "false"),
    ("branch.autoSetupMerge", "true"),
];

/// How many of [`HOST_GIT_CONFIG`] hold for [`person_git`] too.
const PERSON_GIT_CONFIG: usize = 3;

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
    /// How many chunks that wait at the limit are still taken: someone loud never ends them.
    spare: usize,
}

impl Piped {
    const QUEUE: usize = 8;

    fn new(
        mut pipe: impl Read + Send + 'static,
        ended: &Arc<OnceLock<std::time::Instant>>,
    ) -> Self {
        let (chunk, chunks) = std::sync::mpsc::sync_channel(Self::QUEUE);
        std::thread::spawn(move || {
            let mut bytes = [0_u8; 8192];
            // It reads on though nobody listens, so what was left behind never meets a dead pipe.
            while let Ok(n @ 1..) = pipe.read(&mut bytes) {
                let _not_kept = chunk.send(bytes.get(..n).unwrap_or_default().to_vec());
            }
        });
        Self {
            chunks,
            ended: Arc::clone(ended),
            left: VecDeque::new(),
            spare: Self::QUEUE,
        }
    }
}

impl Read for Piped {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        use std::sync::mpsc::RecvTimeoutError::Timeout;
        while self.left.is_empty() && self.spare > 0 {
            let ended = self.ended.get();
            let wait = ended.map_or(DRAIN, |at| DRAIN.saturating_sub(at.elapsed()));
            if wait.is_zero() {
                self.spare = self.spare.saturating_sub(1);
            }
            match self.chunks.recv_timeout(wait) {
                Ok(chunk) => self.left = chunk.into(),
                Err(Timeout) if !wait.is_zero() => {}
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

/// Runs `command`, its words to `live`: its exit code, and if `cancelled`, given its process id, ended it.
/// Incident: a hook's `server &` kept the pipes open, and a commit already made waited on it.
pub fn run_told(
    command: Command,
    cancelled: &dyn Fn(u32) -> bool,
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
        if !stopped && cancelled(child.id()) {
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

    /// Dies with a stopped command's last words dropped though they were read, with a wait past
    /// the drain, or with someone loud who holds the pipe read for ever.
    #[test]
    fn a_pipe_is_read_for_the_drain_and_what_waits_is_kept() -> Fallible {
        let long_ago = Instant::now().checked_sub(DRAIN * 2).ok_or("no past")?;
        let (chunk, chunks) = std::sync::mpsc::sync_channel(Piped::QUEUE);
        for _ in 0..3 {
            chunk.send(b"last ".to_vec())?;
        }
        let mut waiting = Piped {
            chunks,
            ended: Arc::new(OnceLock::from(long_ago)),
            left: VecDeque::new(),
            spare: Piped::QUEUE,
        };
        let mut text = String::new();
        waiting.read_to_string(&mut text)?;
        assert_eq!(text, "last last last ");

        // Some 80 MB, so that no thread reads for ever.
        let loud = std::io::repeat(b'y').take(80_000_000);
        let mut loud = Piped::new(loud, &Arc::new(OnceLock::from(long_ago)));
        assert!(loud.read_to_end(&mut Vec::new())? <= Piped::QUEUE * 8192);

        let (quiet, _held) = std::os::unix::net::UnixStream::pair()?;
        let ended = Arc::new(OnceLock::new());
        let mut quiet = Piped::new(quiet, &ended);
        let begun = Instant::now();
        std::thread::spawn(move || {
            std::thread::sleep(DRAIN / 5);
            ended.get_or_init(Instant::now);
        });
        quiet.read_to_end(&mut Vec::new())?;
        // A second whole drain after the first would end at twice that.
        assert!(begun.elapsed() < DRAIN * 9 / 5, "{:?}", begun.elapsed());
        Ok(())
    }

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
    /// Dies with a chat that never opens as its agent put a pipe where `.git` was.
    #[test]
    fn a_pipe_named_git_is_not_waited_for() -> Fallible {
        let scratch = crate::scratch::Scratch::new("yi-git-pipe")?;
        let repo = scratch.to_path_buf();
        let made = command("mkfifo").arg(repo.join(".git")).status()?;
        assert!(made.success());
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || tell.send(made_from(&repo)));
        let named = told.recv_timeout(std::time::Duration::from_secs(5))?;
        assert_eq!(named, None);
        Ok(())
    }

    /// Dies with a project's own `git` run on the host as a chat in it is opened, or with the
    /// person's cargo said to be missing.
    #[test]
    fn a_program_is_found_only_outside_every_project() -> Fallible {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let scratch = crate::scratch::Scratch::new("yi-host-program")?;
        let base = &scratch.canonicalize()?;
        for repo in ["home/p", "home/p/sub", "other", "dots", "dots/repo"] {
            std::fs::create_dir_all(base.join(repo).join(".git"))?;
        }
        std::fs::create_dir_all(base.join("home/p/wt"))?;
        std::fs::write(base.join("home/p/wt/.git"), "gitdir: ../.git/worktrees/wt")?;
        let real = [
            "out",
            "relative",
            "other/bin",
            "home/bin",
            "home/p/bin",
            "home/plain/bin",
            "dots/bin",
            "home/.yi/lanes/x",
            "home/.yi/forks/x",
        ];
        let links = [
            ("called", "out"),
            ("home/.local", "out"),
            ("home/p/links", "out"),
            ("into", "home/p/bin"),
            ("dots/.local", "out"),
            ("dots/plain/bin", "out"),
            ("dangling", "gone"),
        ];
        for dir in real.iter().chain(links.iter().map(|(dir, _)| dir)) {
            std::fs::create_dir_all(base.join(dir))?;
        }
        for dir in real {
            let at = base.join(dir).join("prog");
            std::fs::write(&at, "#!/bin/sh\n")?;
            std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755))?;
        }
        for (dir, to) in links {
            symlink(base.join(to).join("prog"), base.join(dir).join("prog"))?;
        }
        // A chat's own checkout names what it was made from; an agent can write any name in it.
        for (lane, of) in [
            ("p", "home/p"),
            ("sub", "home/p/sub"),
            ("out", "other"),
            ("none", "gone"),
        ] {
            let lane = base.join("home/.yi/lanes").join(lane);
            std::fs::create_dir_all(&lane)?;
            let of = base.join(of).join(".git/worktrees/x");
            std::fs::write(lane.join(".git"), format!("gitdir: {}\n", of.display()))?;
        }
        std::fs::create_dir_all(base.join("home/plain/x"))?;
        std::fs::create_dir_all(base.join("far"))?;
        symlink(base.join("home/p/wt"), base.join("near"))?;
        // Spelled from the process cwd, so it is a real outside program if the walk follows it.
        let up = std::env::current_dir()?.components().count() - 1;
        let up = (0..up).fold(PathBuf::new(), |path, _| path.join(".."));
        let spelled = up.join(base.join("relative").strip_prefix("/")?);

        // Where the server was started, the home folder, the chat's folder, PATH, and which folder
        // of it gives the program: as the first that has the name, or after others.
        let table = "
            # What a project holds is not run, nor what a link outside it leads to in it.
            far         home  home/p        missing:dangling:home/p/bin:into:REL      no
            far         home  home/p        missing:dangling:home/p/bin:into:REL:out  later out
            far         home  home/p        home/.yi/lanes/x:home/.yi/forks/x         no
            far         home  far           home/p/bin                                first home/p/bin
            # By the name it is called: a program with many of them does what that one says.
            far         home  home/p        called                                    first called
            # A link in a project gives any program any name.
            far         home  home/p        home/p/links:called                       later called
            # The folder the server was started in is a project.
            other       home  home/p        other/bin                                 no
            other       home  far           other/bin                                 no
            .           home  far           home/bin                                  no
            home        -     far           home/bin                                  no
            # The home folder is not, nor is the one over all.
            home        home  home/p        home/bin                                  first home/bin
            home        home  far           home/bin                                  first home/bin
            home        home  home/p        home/.local                               first home/.local
            /           home  /             home/bin                                  first home/bin
            /           home  /             home/.local                               first home/.local
            # A project over the chat's folder stays one, wherever the server was started.
            home/p      home  home/p        home/p/bin                                no
            home/p      home  home/p/wt     home/p/bin                                no
            home/p      home  home/p/sub    home/p/bin                                no
            home/plain  home  home/plain/x  home/plain/bin                            no
            home        home  home/p/wt     home/p/bin                                no
            home        home  home/p/sub    home/p/bin                                no
            home        home  near          home/p/bin                                no
            far         home  home/p/wt     home/p/links                              no
            far         home  home/p/wt     home/bin                                  first home/bin
            # So it does for a checkout made from it, which lies elsewhere.
            home        home  home/.yi/lanes/p    home/p/bin                          no
            home        home  home/.yi/lanes/p    home/p/links:called                 later called
            home        home  home/.yi/lanes/sub  home/p/bin                          no
            home        home  home/.yi/lanes/p    home/bin                            first home/bin
            # Whatever such a checkout says it was made from, it is a project itself.
            home        home  home/.yi/lanes/out  other/bin                           no
            home        home  home/.yi/lanes/out  home/.yi/lanes/x:home/.yi/forks/x   no
            home        home  home/.yi/lanes/none  home/.yi/lanes/x:home/bin           later home/bin
            home/p      home  home/.yi/lanes/none  home/p/bin                          no
            # A link in the home folder is the person's own, also in a chat there.
            far         home  home          home/.local                               first home/.local
            far         home  home          home/bin                                  no
            far         -     home          home/.local                               no
            # So it is where that is a repository, but not in the folder of a chat or server below it.
            far         dots  dots/plain    dots/.local                               first dots/.local
            far         dots  dots/plain    dots/plain/bin                            no
            dots        dots  dots/plain    dots/plain/bin                            no
            dots/plain  dots  far           dots/plain/bin                            no
            dots/plain  dots  far           dots/bin                                  no
            far         dots  dots/plain    dots/bin                                  no
            far         dots  dots          dots/.local                               first dots/.local
            far         dots  dots/repo     dots/bin                                  first dots/bin
            dots        dots  dots/repo     dots/bin                                  first dots/bin
            dots        dots  far           dots/bin                                  first dots/bin
        ";
        let found = |path: PathBuf, first| {
            let real = path.canonicalize()?;
            Ok::<_, std::io::Error>((HostPath { path, first }, real))
        };
        let mut wrong = Vec::new();
        for row in
            (table.lines().map(str::trim)).filter(|row| !row.is_empty() && !row.starts_with('#'))
        {
            let cells: Vec<&str> = row.split_whitespace().collect();
            let [own, home, chat, on, wanted @ ..] = cells.as_slice() else {
                return Err(row.into());
            };
            let search = std::env::join_paths(on.split(':').map(|dir| match dir {
                "REL" => spelled.clone(),
                dir => base.join(dir),
            }))?;
            let home = (*home != "-").then(|| base.join(home));
            let (own, chat) = (base.join(own), base.join(chat));
            let is = host_program_on("prog", &chat, Some(&own), home.as_deref(), &search);
            let wanted = match wanted {
                [at, dir] => Some(found(base.join(dir).join("prog"), *at == "first")?),
                _ => None,
            };
            if is != wanted {
                wrong.push(format!("{row}: {is:?}"));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        // One with a path is what a person wrote: only what it leads to is judged, by the same rule.
        let (home, chat) = (base.join("home"), base.join("home/p/wt"));
        for (program, runs) in [
            ("../links/prog", true),
            ("../../../called/prog", true),
            ("../bin/prog", false),
            ("../../../into/prog", false),
            ("../../../other/bin/prog", false),
            ("../../../gone/prog", false),
        ] {
            let of = |name: &str| {
                let own = base.join("other");
                host_program_on(
                    name,
                    &chat,
                    Some(&own),
                    Some(&home),
                    std::ffi::OsStr::new(""),
                )
            };
            let at = chat.join(program);
            let wanted = runs.then(|| found(at.clone(), true)).transpose()?;
            assert_eq!(of(program), wanted, "{program}");
            assert_eq!(of(&at.to_string_lossy()), wanted, "{at:?}");
        }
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
