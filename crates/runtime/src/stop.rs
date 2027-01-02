//! SIGTERM, SIGINT and SIGHUP read as a request to stop, the same way in every Yi process: the
//! first is a normal quit, the second ends what would outlive the process and then ends it.

use std::io::IsTerminal;
use std::os::fd::AsFd;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rustix::event::{PollFd, PollFlags, poll};
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::watch;
use tokio::time::Instant;

/// Invariant: stays under the 20 s launchd allows a stopping service before it kills it; what a
/// stop still has to do reads what is left of it from [`left`].
pub const SETTLE: Duration = Duration::from_secs(15);
/// What a worker keeps back, so that it ends by itself before its daemon kills it.
const AHEAD: Duration = Duration::from_secs(1);
/// How long a worker's turns have to stop before its jobs are ended whatever it is blocked on.
const TURNS_STEP: Duration = Duration::from_secs(2);
/// What [`Stop::next`] answers for a SIGHUP: the terminal went, nobody asked for a stop.
pub const HANGUP: i32 = 128 + 1;
/// Past a command's 2 s from SIGTERM to SIGKILL; a job that never settles holds a quit no longer.
const KILL_STEP: Duration = Duration::from_secs(5);

static DUE: OnceLock<std::time::Instant> = OnceLock::new();

/// How long this process still has, once it was told to end.
pub fn left() -> Option<Duration> {
    let now = std::time::Instant::now();
    DUE.get().map(|due| due.saturating_duration_since(now))
}

fn due_in(limit: Duration) -> bool {
    (std::time::Instant::now().checked_add(limit)).is_some_and(|due| DUE.set(due).is_ok())
}

/// A worker was told to end, by a signal or by its input closing. Invariant: on a thread of its
/// own, so the jobs and then the process end though everything else here is stuck.
pub fn worker_ends() {
    if !due_in(SETTLE.saturating_sub(AHEAD)) {
        return;
    }
    let watch = || {
        std::thread::sleep(TURNS_STEP);
        end_jobs();
        std::thread::sleep(left().unwrap_or_default());
        eprintln!("yi: what this worker ran did not all end in time, so it leaves now");
        std::process::exit(1);
    };
    let watching = std::thread::Builder::new().name("worker-ends".to_owned());
    if let Err(error) = watching.spawn(watch) {
        eprintln!("warning: nothing here limits how long this worker takes to end: {error}");
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Who {
    Server,
    Worker,
    Client,
}

type Restore = Box<dyn Fn() + Send + Sync>;

/// The signals this process was sent, each as the code an exit on it returns: 128 plus its number.
/// A clone reads on from the signals its original had read.
#[derive(Clone)]
pub struct Stop {
    heard: watch::Receiver<Vec<i32>>,
    read: usize,
    attended: Arc<OnceLock<Restore>>,
    /// Set once SIGHUP is registered or known to be ignored.
    ready: Arc<OnceLock<()>>,
}

impl Stop {
    /// A server's: each signal waits for [`Stop::next`], and the server ends its own children.
    pub fn server() -> Self {
        Self::listen(Who::Server)
    }

    /// A worker's: as a server's, and the first one starts [`worker_ends`].
    pub fn worker() -> Self {
        Self::listen(Who::Worker)
    }

    /// A client's: a signal before [`Stop::attend`], a second one, or a quit that outlasts
    /// [`SETTLE`] ends the running commands and exits, whatever the process is blocked on.
    pub fn client() -> Self {
        Self::listen(Who::Client)
    }

    /// Invariant: once this returns, SIGTERM and SIGINT no longer kill the process by themselves.
    fn listen(who: Who) -> Self {
        let (tell, heard) = watch::channel(Vec::new());
        let (attended, ready) = (Arc::new(OnceLock::new()), Arc::new(OnceLock::new()));
        let (first, registered) = std::sync::mpsc::channel::<()>();
        let (restore, all) = (Arc::clone(&attended), Arc::clone(&ready));
        let read = move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let ended = runtime
                .and_then(|runtime| runtime.block_on(relay(who, &tell, first, &all, &restore)));
            if let Err(error) = ended {
                eprintln!("warning: signals keep their default action: {error}");
            }
            let _ready_or_never = all.set(());
        };
        match std::thread::Builder::new()
            .name("signals".to_owned())
            .spawn(read)
        {
            Ok(_reads_until_the_exit) => drop(registered.recv()),
            Err(error) => {
                eprintln!("warning: signals keep their default action: {error}");
                let _never = ready.set(());
            }
        }
        if who != Who::Client {
            ready.wait();
        }
        Self {
            heard,
            read: 0,
            attended,
            ready,
        }
    }

    /// From here the first signal is left to this process to quit on; `restore` gives the
    /// terminal back before an exit that does not wait for it.
    pub fn attend(&self, restore: impl Fn() + Send + Sync + 'static) {
        self.ready.wait();
        let _already = self.attended.set(Box::new(restore));
    }

    /// The signal that asked this process to stop, if one did.
    pub fn asked(&self) -> Option<i32> {
        self.heard.borrow().first().copied()
    }

    /// Why a screen must close now: a signal, or a terminal that hung up without one.
    pub fn screen_over(&self) -> Option<i32> {
        self.asked().or_else(|| {
            terminal_lost().then(|| {
                mute_lost();
                HANGUP
            })
        })
    }

    /// The next signal nobody read from this handle.
    pub async fn next(&mut self) -> i32 {
        let read = self.read;
        let code = match self.heard.wait_for(|heard| heard.len() > read).await {
            Ok(heard) => heard.get(read).copied(),
            Err(_no_signal_is_read) => None,
        };
        let Some(code) = code else {
            return std::future::pending().await;
        };
        self.read = read.saturating_add(1);
        code
    }
}

async fn heard(signal: &mut Option<Signal>, code: i32) -> i32 {
    let came = match signal {
        Some(signal) => signal.recv().await,
        None => None,
    };
    match came {
        Some(()) => code,
        None => std::future::pending().await,
    }
}

async fn relay(
    who: Who,
    tell: &watch::Sender<Vec<i32>>,
    first: std::sync::mpsc::Sender<()>,
    ready: &OnceLock<()>,
    attended: &OnceLock<Restore>,
) -> std::io::Result<()> {
    let mut term = Some(signal(SignalKind::terminate())?);
    let mut int = Some(signal(SignalKind::interrupt())?);
    let _listening = first.send(());
    let mut hangup = match hangup_ignored().await {
        true => None,
        false => Some(signal(SignalKind::hangup())?),
    };
    let _listening = ready.set(());
    let mut due: Option<(Instant, i32)> = None;
    loop {
        let late = async {
            match due {
                Some((at, code)) => {
                    tokio::time::sleep_until(at).await;
                    code
                }
                None => std::future::pending().await,
            }
        };
        let (code, over) = tokio::select! {
            code = heard(&mut term, 128 + 15) => (code, false),
            code = heard(&mut int, 128 + 2) => (code, false),
            code = heard(&mut hangup, HANGUP) => (code, false),
            code = late => (code, true),
        };
        if code == HANGUP {
            mute_lost();
        }
        if who == Who::Client && (over || due.is_some() || attended.get().is_none()) {
            quit_now(code, attended);
        }
        due = Instant::now().checked_add(SETTLE).map(|at| (at, code));
        match who {
            Who::Worker => worker_ends(),
            Who::Client => drop(due_in(SETTLE)),
            Who::Server => {}
        }
        tell.send_modify(|heard| heard.push(code));
    }
}

/// Incident: `nohup yi ask &` is started with SIGHUP ignored, and a handler here would undo that.
/// No safe call reads a signal's action, but a child inherits an ignored one: it asks itself.
async fn hangup_ignored() -> bool {
    let asked = tokio::process::Command::new("/bin/sh")
        .args(["-c", "kill -HUP $$"])
        .stdin(std::process::Stdio::null())
        .status();
    asked.await.is_ok_and(|status| status.success())
}

fn quit_now(code: i32, attended: &OnceLock<Restore>) -> ! {
    if let Some(restore) = attended.get() {
        restore();
    }
    end_jobs();
    std::process::exit(code);
}

/// Every job ended, as the last thing before an exit. Incident: one whose container did not answer
/// was waited for past the time the daemon gives a worker, and the rest of the ending with it.
pub fn end_jobs() {
    let (done, ended) = std::sync::mpsc::channel();
    let killing = std::thread::Builder::new().spawn(move || {
        crate::kill_running_jobs();
        let _told = done.send(());
    });
    if killing.is_ok() {
        let _ended_or_late = ended.recv_timeout(KILL_STEP);
    }
}

/// Invariant: a thread stuck on a peer that answers nothing is left behind, since the exit ends it.
pub fn join_within(thread: std::thread::JoinHandle<()>, limit: Duration) {
    let started = std::time::Instant::now();
    while !thread.is_finished() {
        if started.elapsed() > limit {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let _ended = thread.join();
}

/// Whether nobody holds the other end: a terminal that hung up, a pipe or socket nobody reads.
pub fn gone(end: impl AsFd) -> bool {
    // macOS reports a hangup only to a poll that asks for something.
    let mut ends = [PollFd::new(&end, PollFlags::IN | PollFlags::OUT)];
    let asked = poll(&mut ends, 0);
    let lost = PollFlags::HUP | PollFlags::ERR;
    asked.is_ok() && ends.iter().any(|end| end.revents().intersects(lost))
}

/// Whether the terminal this process reads its keys from hung up.
pub fn terminal_lost() -> bool {
    // Invariant: asked once, since a terminal that hung up no longer reads as one on Linux.
    static READS_ONE: OnceLock<bool> = OnceLock::new();
    let stdin = std::io::stdin();
    *READS_ONE.get_or_init(|| stdin.is_terminal()) && gone(&stdin)
}

/// Waits until stdin has something to read, a signal lands, or `timeout` passes; true for the first.
pub fn wait_stdin(timeout: Duration) -> bool {
    let millis = timeout.as_micros().div_ceil(1000);
    let millis = i32::try_from(millis).unwrap_or(i32::MAX);
    let stdin = std::io::stdin();
    poll(&mut [PollFd::new(&stdin, PollFlags::IN)], millis).is_ok_and(|ready| ready > 0)
}

/// Incident: a line said to a terminal that is gone fails, and `eprintln!` panics on it, so what
/// quits after a hangup writes those lines nowhere instead of crashing half way.
pub fn mute_lost() {
    let Ok(null) = std::fs::File::options().write(true).open("/dev/null") else {
        return;
    };
    if gone(std::io::stdout()) {
        let _still_lost = rustix::stdio::dup2_stdout(&null);
    }
    if gone(std::io::stderr()) {
        let _still_lost = rustix::stdio::dup2_stderr(&null);
    }
}
