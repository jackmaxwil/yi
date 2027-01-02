#![forbid(unsafe_code)]
#![deny(clippy::string_slice)]

//! The page engine for the browser pane: Moli, or a Chrome or Chromium, driven by CDP over
//! `--remote-debugging-pipe`, frames as base64 PNG.

mod ask;
mod gate;
mod origin;
mod router;
#[cfg(test)]
#[path = "../../types/tests/support/threads.rs"]
mod threads;
mod trace_sink;

pub use origin::{
    MAX_FENCE, Origin, fits, mime, page_file, page_html, picture_page, visual_fences,
};

pub use trace_sink::install_from_env;

pub use ask::MAX_ELEMENTS;
pub use gate::Allow;
pub use router::{Router, Update};

use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::{Duration, Instant};

use rustix::fs::{Mode, OFlags};
use yi_types::cdp::CdpMessage;
pub use yi_types::config::BrowserEngine;

const APPS: [&str; 2] = [
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
];
const NAMES: [&str; 5] = [
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "chrome",
];
const FLAGS: [&str; 6] = [
    "--remote-debugging-pipe",
    "--headless=new",
    "--no-first-run",
    "--no-default-browser-check",
    "--hide-scrollbars",
    "--mute-audio",
];
/// Incident: the postmerge runner is root and runs the pinned headless shell, which Chrome
/// refuses to start as root with its sandbox on. Root drops it for that shell alone; a user's
/// installed Chrome keeps its sandbox around untrusted pages even under root.
fn flags(no_sandbox: bool) -> impl Iterator<Item = &'static str> {
    FLAGS
        .into_iter()
        .chain(no_sandbox.then_some("--no-sandbox"))
}

fn no_sandbox(root: bool, chrome: &Path, pinned: Option<&Path>) -> bool {
    root && Some(chrome) == pinned
}

/// The macOS keychain directory inside an account home.
pub fn keychain_dir(home: &Path) -> PathBuf {
    home.join("Library/Keychains")
}

/// Chrome's flags for `home`: a mock keychain when the home has none to store sign-ins in.
pub fn keychain_flags(home: &Path) -> Vec<String> {
    (!keychain_dir(home).is_dir())
        .then(|| "--use-mock-keychain".to_owned())
        .into_iter()
        .collect()
}

/// `--layout` builds the frames a screencast sends; without it Moli paints nothing.
/// Incident: without `--resource` Moli fetches no image, font, audio or video, and an `<img>` still fires `load` at 0x0.
const MOLI_FLAGS: [&str; 6] = [
    "serve",
    "--layout",
    "--resource",
    "--remote-debugging-pipe",
    "--screencast-interval-ms",
    "100",
];

fn args(engine: BrowserEngine, no_sandbox: bool, profile: &Path) -> Vec<OsString> {
    match engine {
        BrowserEngine::Chrome => {
            let mut profile_flag = OsString::from("--user-data-dir=");
            profile_flag.push(profile);
            flags(no_sandbox)
                .map(OsString::from)
                .chain([profile_flag])
                .collect()
        }
        BrowserEngine::Moli => MOLI_FLAGS
            .into_iter()
            .map(OsString::from)
            .chain([OsString::from("--profile-dir"), profile.into()])
            .collect(),
    }
}
/// A frame past this is drained to its NUL and refused; a 4K screencast PNG is about 12 MiB
/// of base64.
const MAX_FRAME: u64 = 32 << 20;

/// Where `engine` may be, in order: Chrome's installed apps and names before its pin, and
/// Moli's verified pin before a `moli` on PATH, which is a version Yi did not check.
fn candidates(engine: BrowserEngine, dirs: &[PathBuf], pinned: Option<&Path>) -> Vec<PathBuf> {
    let named = |names: &'static [&'static str]| {
        names
            .iter()
            .flat_map(move |name| dirs.iter().map(move |dir| dir.join(name)))
    };
    match engine {
        BrowserEngine::Chrome => APPS
            .iter()
            .map(PathBuf::from)
            .chain(named(&NAMES))
            .chain(pinned.map(Path::to_owned))
            .collect(),
        BrowserEngine::Moli => pinned
            .map(Path::to_owned)
            .into_iter()
            .chain(named(&["moli"]))
            .collect(),
    }
}

/// The configured path, else the engine's first candidate on disk; `Err` lists where it looked.
pub fn find(
    engine: BrowserEngine,
    configured: Option<&Path>,
    pinned: Option<&Path>,
) -> Result<PathBuf, Vec<String>> {
    if let Some(path) = configured {
        if path.is_file() {
            return Ok(path.to_owned());
        }
        return Err(vec![path.display().to_string()]);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = std::env::split_paths(&path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .collect();
    let found = candidates(engine, &dirs, pinned)
        .into_iter()
        .find(|p| p.is_file());
    found.ok_or_else(|| {
        let mut looked: Vec<String> = Vec::new();
        if engine == BrowserEngine::Chrome {
            looked.extend(APPS.iter().map(|app| (*app).to_owned()));
        }
        looked.extend(pinned.map(|path| path.display().to_string()));
        let names = match engine {
            BrowserEngine::Chrome => NAMES.join(", "),
            BrowserEngine::Moli => "moli".to_owned(),
        };
        looked.push(format!("{names} on PATH"));
        looked
    })
}

/// The `yi` words that install `engine`'s pin.
#[must_use]
pub fn install_words(engine: BrowserEngine) -> &'static [&'static str] {
    match engine {
        BrowserEngine::Chrome => &["plugin", "add", "chrome"],
        BrowserEngine::Moli => &["browser", "install"],
    }
}

/// Runs the one verb that pins `engine` and returns the program it names; the verb is
/// idempotent, re-verifying an installed pin. Its `error:` lines are the failure, verbatim.
pub fn add_pinned(yi: &Path, engine: BrowserEngine) -> Result<PathBuf, String> {
    let words = install_words(engine);
    #[expect(
        clippy::disallowed_methods,
        reason = "a client installs the pinned engine through the verb that pins it"
    )]
    let ran = std::process::Command::new(yi)
        .args(words)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{}: {error}", yi.display()))?;
    if ran.status.success() {
        let stdout = String::from_utf8_lossy(&ran.stdout);
        return installed_at(&stdout)
            .ok_or_else(|| format!("`yi {}` named no program: {stdout}", words.join(" ")));
    }
    let stderr = String::from_utf8_lossy(&ran.stderr);
    let errors: Vec<&str> = (stderr.lines())
        .filter(|line| line.starts_with("error:"))
        .collect();
    Err(match errors.is_empty() {
        true => format!("`yi {}` exited {}", words.join(" "), ran.status),
        false => errors.join(" · "),
    })
}

/// The path in the install verb's `<name> <version> installed at <path>` line.
fn installed_at(stdout: &str) -> Option<PathBuf> {
    stdout
        .lines()
        .rev()
        .find_map(|line| line.split_once(" installed at "))
        .map(|(_, path)| PathBuf::from(path.trim()))
}

/// One `<pid>-<n>` directory per browser under here: two Chromes cannot share a profile.
pub fn profile_root(home: &Path) -> PathBuf {
    home.join(".yi/browser/profile")
}

/// A profile per browser, removed when it drops.
pub fn profile_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map_or_else(std::env::temp_dir, PathBuf::from);
    profile_in(&profile_root(&home))
}

/// A profile under `root`, by the one name [`profile_orphaned`] reads.
pub fn profile_in(root: &Path) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    root.join(format!("{}-{n}", std::process::id()))
}

/// Incident: a crash or SIGHUP skips [`Browser`]'s drop and left its profile for good. True
/// when the pid in the name is gone; a recycled pid keeps one until it ends too.
pub fn profile_orphaned(dir: &Path) -> bool {
    let pid = dir
        .file_name()
        .and_then(OsStr::to_str)
        .and_then(|name| name.split_once('-'))
        .and_then(|(pid, _)| pid.parse::<i32>().ok())
        .and_then(rustix::process::Pid::from_raw);
    pid.is_some_and(|pid| rustix::process::test_kill_process(pid) == Err(rustix::io::Errno::SRCH))
}

enum Inbound {
    Message(Box<CdpMessage>),
    Skipped(String),
    Closed(String),
}

pub struct Browser {
    pub router: Router,
    engine: BrowserEngine,
    child: Child,
    inbox: Receiver<Inbound>,
    outbox: Option<SyncSender<Vec<u8>>>,
    profile: PathBuf,
    origins: Vec<(PathBuf, Origin)>,
    gate: std::sync::Arc<gate::Gate>,
    /// When the last frame came that the engine drew at one pixel a point.
    soft: Option<Instant>,
    /// What [`Browser::hold_until_exit`] was given.
    held: Option<Box<dyn std::any::Any + Send>>,
}

/// Incident: Moli's screencast is one pixel a point whatever the page's scale, so words were
/// blurred on every sharper screen; a page this long unchanged is drawn once more, sharp.
const SETTLED: Duration = Duration::from_millis(200);

/// Files a page keeps served at once; the oldest stops when another is opened.
const ORIGINS: usize = 4;

/// The file a `file://` address names, its `%XX` escapes read back.
fn file_path(url: &str) -> Option<PathBuf> {
    let path = url.strip_prefix("file://")?;
    let path = path.split(['?', '#']).next()?;
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        let hex = tail.get(..2).and_then(|h| std::str::from_utf8(h).ok());
        match (byte, hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(decoded)) => {
                bytes.push(decoded);
                rest = tail.get(2..).unwrap_or_default();
            }
            _ => {
                bytes.push(byte);
                rest = tail;
            }
        }
    }
    Some(PathBuf::from(String::from_utf8(bytes).ok()?))
}

/// Incident: Moli refuses `file://` ("Navigation to a local file URL requires an explicitly
/// granted browser capability"), so the one file is served over loopback instead.
fn served(engine: BrowserEngine, origins: &mut Vec<(PathBuf, Origin)>, url: &str) -> String {
    let Some(file) = file_path(url).filter(|_| engine == BrowserEngine::Moli) else {
        return url.to_owned();
    };
    if let Some((_, origin)) = origins.iter().find(|(at, _)| *at == file) {
        return origin.url();
    }
    let Ok(origin) = Origin::serve(&file) else {
        return url.to_owned();
    };
    let address = origin.url();
    if origins.len() >= ORIGINS {
        origins.remove(0);
    }
    origins.push((file, origin));
    address
}

impl Browser {
    /// Starts `program`, the `engine` named, through `shim __fds`, which hands it this pipe pair
    /// on fds 3 and 4.
    #[expect(
        clippy::too_many_arguments,
        reason = "one launch of one page: the engine, its program and pin, and the page's shape"
    )]
    pub fn launch(
        shim: &Path,
        engine: BrowserEngine,
        program: &Path,
        pinned: Option<&Path>,
        profile: &Path,
        url: &str,
        size: (u32, u32),
        scale: u32,
    ) -> std::io::Result<Self> {
        Self::launch_with(
            shim,
            engine,
            program,
            pinned,
            profile,
            url,
            size,
            scale,
            &[],
        )
    }

    /// [`Browser::launch`] with `flags` passed to the engine after Yi's own.
    #[expect(
        clippy::too_many_arguments,
        reason = "one launch of one page: the engine, its program and pin, the page's shape and flags"
    )]
    pub fn launch_with(
        shim: &Path,
        engine: BrowserEngine,
        program: &Path,
        pinned: Option<&Path>,
        profile: &Path,
        url: &str,
        size: (u32, u32),
        scale: u32,
        flags: &[String],
    ) -> std::io::Result<Self> {
        let root = rustix::process::geteuid().is_root();
        #[expect(
            clippy::disallowed_methods,
            reason = "the page engine is started by the client that shows its frames"
        )]
        let mut child = std::process::Command::new(shim)
            .arg("__fds")
            .arg(program)
            .args(args(engine, no_sandbox(root, program, pinned), profile))
            .args(flags)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(std::io::Error::other("Chrome's pipe was not opened"));
        };
        let (frames, inbox) = sync_channel(64);
        let (outbox, commands) = sync_channel::<Vec<u8>>(256);
        let gate = std::sync::Arc::new(gate::Gate::default());
        let (judging, answers) = (std::sync::Arc::clone(&gate), outbox.clone());
        let read = move || read_frames(stdout, &frames, &judging, &answers);
        let write = move || {
            for bytes in commands {
                if stdin
                    .write_all(&bytes)
                    .and_then(|()| stdin.flush())
                    .is_err()
                {
                    break;
                }
            }
        };
        let started = (std::thread::Builder::new().spawn(read))
            .and_then(|_| std::thread::Builder::new().spawn(write));
        if let Err(error) = started {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        let mut origins = Vec::new();
        let url = served(engine, &mut origins, url);
        Ok(Self {
            router: Router::new(&url, size, scale),
            engine,
            child,
            inbox,
            outbox: Some(outbox),
            profile: profile.to_owned(),
            origins,
            gate,
            soft: None,
            held: None,
        })
    }

    /// Holds what `hold` makes of the engine's process id until the engine is gone.
    pub fn hold_until_exit<T: Send + 'static>(&mut self, hold: impl FnOnce(u32) -> T) {
        self.held = Some(Box::new(hold(self.child.id())));
    }

    /// Pauses every request the page makes until `allow` judges its address; one it refuses, or
    /// one that cannot be judged, never leaves. Call before the page attaches.
    pub fn gate(&mut self, allow: Allow) {
        self.gate.set(allow);
        self.router.gate();
    }

    /// Requests the gate refused since the last look.
    #[must_use]
    pub fn blocked(&self) -> u64 {
        self.gate.blocked()
    }

    /// Opens `url` in the page; a `file://` one under Moli through its file's origin.
    pub fn navigate(&mut self, url: &str) {
        let url = served(self.engine, &mut self.origins, url);
        self.router.navigate(&url);
    }

    pub fn poll(&mut self) -> Vec<Update> {
        let mut updates = Vec::new();
        while let Ok(message) = self.inbox.try_recv() {
            match message {
                Inbound::Message(message) => {
                    if self.engine == BrowserEngine::Moli
                        && message.method.as_deref() == Some("Page.screencastFrame")
                    {
                        self.soft = Some(Instant::now());
                    }
                    updates.extend(self.router.feed(*message));
                }
                Inbound::Skipped(why) => updates.push(Update::Skipped(why)),
                Inbound::Closed(why) => updates.push(Update::Failed(why)),
            }
        }
        if self.soft.is_some_and(|at| at.elapsed() >= SETTLED) {
            self.soft = None;
            self.router.still();
        }
        for command in self.router.take() {
            let mut bytes = serde_json::to_vec(&command).unwrap_or_default();
            bytes.push(0);
            let sent = self
                .outbox
                .as_ref()
                .is_some_and(|out| out.try_send(bytes).is_ok());
            if !sent {
                updates.push(Update::Failed("Chrome stopped reading its pipe".to_owned()));
                break;
            }
        }
        updates
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        // The writer thread closes the pipe only once it wakes, so the kill usually lands first
        // and Chrome never quits on its own; the profile goes after the wait.
        self.outbox = None;
        // Its helpers are in its group, and a killed engine ends none of them.
        let group = i32::try_from(self.child.id()).ok();
        if let Some(group) = group.and_then(rustix::process::Pid::from_raw) {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::Kill);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile);
    }
}

/// Reads the engine's pipe. A paused request is answered here and now through `answers`, on
/// this thread and without waiting for room: a reader that waited on the writer could stop both.
fn read_frames(
    stdout: impl Read,
    frames: &SyncSender<Inbound>,
    gate: &gate::Gate,
    answers: &SyncSender<Vec<u8>>,
) {
    let mut reader = BufReader::new(stdout);
    loop {
        let mut frame = Vec::new();
        let read = (&mut reader).take(MAX_FRAME).read_until(0, &mut frame);
        let message = match read {
            Ok(0) => Inbound::Closed("Chrome closed its pipe".to_owned()),
            Err(error) => Inbound::Closed(format!("reading Chrome's pipe: {error}")),
            Ok(_) if frame.last() == Some(&0) => {
                frame.pop();
                match serde_json::from_slice::<CdpMessage>(&frame) {
                    Ok(message) => {
                        match gate.answer(&message).map(|answer| answers.try_send(answer)) {
                            Some(Ok(())) => continue,
                            Some(Err(_)) => {
                                Inbound::Closed("Chrome stopped reading its pipe".to_owned())
                            }
                            None => Inbound::Message(Box::new(message)),
                        }
                    }
                    Err(error) => Inbound::Skipped(format!("an unreadable CDP frame: {error}")),
                }
            }
            Ok(_) if u64::try_from(frame.len()).is_ok_and(|len| len < MAX_FRAME) => {
                Inbound::Closed("Chrome closed its pipe mid-frame".to_owned())
            }
            Ok(_) => {
                let mut rest = Vec::new();
                let drained = (&mut reader).take(MAX_FRAME).read_until(0, &mut rest);
                let why = format!("a CDP frame passed {MAX_FRAME} bytes");
                match drained.is_err() || rest.last() != Some(&0) {
                    true => Inbound::Closed(why),
                    false => Inbound::Skipped(why),
                }
            }
        };
        let end = matches!(message, Inbound::Closed(_));
        if frames.send(message).is_err() || end {
            return;
        }
    }
}

/// `yi __fds <program> <args…>`: Chrome's pipe reads fd 3 and writes fd 4, and no `pre_exec`
/// runs under `forbid(unsafe_code)`, so this moves stdin and stdout there and execs the program.
pub fn exec_on_pipe_fds(args: &[OsString]) -> std::io::Error {
    let Some((program, rest)) = args.split_first() else {
        return std::io::Error::other("usage: yi __fds <program> [args…]");
    };
    let fds = match pipe_fds() {
        Ok(fds) => fds,
        Err(error) => return error,
    };
    #[expect(
        clippy::disallowed_methods,
        reason = "the exec replaces this shim with the program the browser pane asked for"
    )]
    let error = std::process::Command::new(program).args(rest).exec();
    drop(fds);
    error
}

fn pipe_fds() -> std::io::Result<[OwnedFd; 2]> {
    let null = || {
        let flags = OFlags::RDWR | OFlags::CLOEXEC;
        rustix::fs::open(OsStr::new("/dev/null"), flags, Mode::empty())
    };
    // Invariant: open takes the lowest free descriptor, so these are 3 and 4 unless one was
    // inherited; dup2 then clears close-on-exec on both.
    let (mut three, mut four) = (null()?, null()?);
    if three.as_raw_fd() != 3 || four.as_raw_fd() != 4 {
        return Err(std::io::Error::other(
            "file descriptors 3 and 4 were already open",
        ));
    }
    rustix::io::dup2(std::io::stdin(), &mut three)?;
    rustix::io::dup2(std::io::stdout(), &mut four)?;
    let quiet = null()?;
    rustix::stdio::dup2_stdin(&quiet)?;
    rustix::stdio::dup2_stdout(&quiet)?;
    Ok([three, four])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pinned_headless_shell_drops_its_sandbox() {
        let pinned = Path::new("/root/.yi/plugins/chrome");
        assert!(
            no_sandbox(true, pinned, Some(pinned)),
            "the pinned headless shell drops its sandbox under root"
        );
        let installed = Path::new("/usr/bin/google-chrome");
        assert!(
            !no_sandbox(true, installed, Some(pinned)),
            "a root launch of an installed Chrome keeps its sandbox"
        );
        assert!(
            !no_sandbox(false, pinned, Some(pinned)),
            "a non-root launch keeps its sandbox even for the pinned shell"
        );
        assert!(!no_sandbox(true, pinned, None));
        assert!(flags(true).any(|flag| flag == "--no-sandbox"));
        assert!(flags(false).all(|flag| flag != "--no-sandbox"));
    }

    /// Dies with Moli launched without `--layout` (no frame ever comes) or `--resource` (no
    /// picture ever draws), a `moli` on PATH preferred to the verified pin, or Chrome's order disturbed.
    #[test]
    fn each_engine_runs_its_own_flags_and_prefers_its_verified_pin() {
        let profile = Path::new("/p");
        let moli = args(BrowserEngine::Moli, false, profile);
        assert_eq!(
            moli,
            [
                "serve",
                "--layout",
                "--resource",
                "--remote-debugging-pipe",
                "--screencast-interval-ms",
                "100",
                "--profile-dir",
                "/p"
            ]
            .map(OsString::from)
        );
        let chrome = args(BrowserEngine::Chrome, false, profile);
        assert!(!chrome.iter().any(|arg| arg == "--use-mock-keychain"));
        assert_eq!(
            chrome.first(),
            Some(&OsString::from("--remote-debugging-pipe"))
        );
        assert_eq!(chrome.last(), Some(&OsString::from("--user-data-dir=/p")));
        assert!(!chrome.iter().any(|arg| arg == "serve"));
        let dirs = [PathBuf::from("/bin")];
        let pin = Path::new("/home/.yi/plugins/moli/1.1.28/moli");
        assert_eq!(
            candidates(BrowserEngine::Moli, &dirs, Some(pin)),
            vec![pin.to_owned(), PathBuf::from("/bin/moli")]
        );
        let shell = Path::new("/home/.yi/plugins/chrome/155/chrome-headless-shell");
        let chrome = candidates(BrowserEngine::Chrome, &dirs, Some(shell));
        assert_eq!(
            chrome.first().map(PathBuf::as_path),
            Some(Path::new(APPS[0]))
        );
        assert_eq!(chrome.last().map(PathBuf::as_path), Some(shell));
        assert!(!chrome.iter().any(|path| path.ends_with("moli")));
    }

    /// Dies with a `file://` page sent to Moli as is (it refuses every one), with an escaped
    /// name not found, or with Chrome's `file://` rewritten when it opens files itself.
    #[test]
    fn a_file_page_under_moli_is_served_alone() -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("yi-file-page-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("a b.html"), "<p>tide</p>")?;
        let url = format!("file://{}/a%20b.html", dir.display());
        let mut origins = Vec::new();
        let moli = served(BrowserEngine::Moli, &mut origins, &url);
        assert!(moli.starts_with("http://127.0.0.1:"), "{moli}");
        assert!(moli.ends_with("/a%20b.html"), "{moli}");
        let again = served(BrowserEngine::Moli, &mut origins, &url);
        assert_eq!((again, origins.len()), (moli, 1), "one file, one origin");
        assert_eq!(served(BrowserEngine::Chrome, &mut Vec::new(), &url), url);
        let web = "http://localhost:5173/";
        assert_eq!(served(BrowserEngine::Moli, &mut origins, web), web);
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn one_unreadable_or_oversized_frame_is_skipped_and_the_next_is_read() {
        let pipe = |bytes: Vec<u8>| {
            let (frames, inbox) = sync_channel(8);
            let (answers, _unread) = sync_channel(1);
            read_frames(bytes.as_slice(), &frames, &gate::Gate::default(), &answers);
            inbox.try_iter().collect::<Vec<_>>()
        };
        let good = br#"{"id":1,"result":{}}"#;
        let mut bytes = b"{not cdp".to_vec();
        bytes.push(0);
        bytes.extend_from_slice(good);
        bytes.push(0);
        let seen = pipe(bytes);
        assert!(
            matches!(
                &seen[..],
                [Inbound::Skipped(_), Inbound::Message(_), Inbound::Closed(_)]
            ),
            "an unreadable frame skipped, the next read, then the pipe closed"
        );
        let mut bytes = vec![b'a'; usize::try_from(MAX_FRAME).unwrap_or(0) + 5];
        bytes.push(0);
        bytes.extend_from_slice(good);
        bytes.push(0);
        let seen = pipe(bytes);
        assert!(
            matches!(
                &seen[..],
                [Inbound::Skipped(_), Inbound::Message(_), Inbound::Closed(_)]
            ),
            "an oversized frame skipped, the next read"
        );
    }

    /// Dies with the reader waiting for room to answer a paused request: it would stop reading
    /// the engine while the engine stops reading it. The page ends instead, with no request let by.
    #[test]
    fn a_paused_request_with_no_room_for_its_answer_ends_the_page() {
        let paused = br#"{"method":"Fetch.requestPaused","params":{"requestId":"r","request":{"url":"https://a.example/"}}}"#;
        let bytes = [&paused[..], &[0], &paused[..], &[0]].concat();
        let (frames, inbox) = sync_channel(8);
        let (answers, _unread) = sync_channel(1);
        crate::threads::spawn(move || {
            read_frames(bytes.as_slice(), &frames, &gate::Gate::default(), &answers);
        });
        let first = inbox.recv_timeout(std::time::Duration::from_secs(5));
        let ended =
            matches!(&first, Ok(Inbound::Closed(why)) if why == "Chrome stopped reading its pipe");
        assert!(ended, "the reader waited, or let the page go on");
    }
}
