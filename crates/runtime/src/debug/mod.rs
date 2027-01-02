//! One debugger per session, for a person: programs start, pause and step here for every app at
//! once, and the model only reads what is paused.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use yi_tools::jobs::JobOwner;
use yi_types::debug::{AcpDebugChanged, DebugAsk, DebugLaunch};

use link::Input;
use session::Debugger;

pub use launch::{Native, TOOLS, Tools};

mod breaks;
mod launch;
mod link;
mod marks;
mod page;
mod protocol;
mod session;
mod variables;

/// Messages queued for the debugger before the adapter's reader waits.
const QUEUE: usize = 1024;
/// How often a deadline and the project's breakpoints are looked at, with a program and without.
const TICK: Duration = Duration::from_millis(250);
const IDLE: Duration = Duration::from_secs(1);

/// Hears every change of one session's debugger, from the debugger's own thread.
pub type Tell = Arc<dyn Fn(AcpDebugChanged) + Send + Sync>;

/// Where a session works: its folder, and the project folder whose breakpoints it shares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub home: PathBuf,
    pub root: PathBuf,
    pub project: PathBuf,
}

/// A session's debugger. Dropping it ends the program and its adapter before it returns.
pub struct Debug {
    place: Place,
    inputs: SyncSender<Input>,
    live: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Debug {
    #[must_use]
    pub fn new(place: Place, tools: Tools, tell: Tell) -> Self {
        let (inputs, inbox) = sync_channel(QUEUE);
        let live = Arc::new(AtomicBool::new(false));
        let (own, shown) = (inputs.clone(), Arc::clone(&live));
        let at = session::whole(place.clone());
        let thread = std::thread::Builder::new().spawn(move || {
            let debugger = Debugger::new(at, tools, tell, own);
            serve(debugger, &inbox, &shown);
        });
        Self {
            place,
            inputs,
            live,
            thread: thread.ok(),
        }
    }

    /// Asks and waits for how the debugger stands then: a moment, however long the program runs.
    pub fn ask(&self, ask: DebugAsk) -> Result<AcpDebugChanged, String> {
        self.send(ask, None)
    }

    /// Runs a command line under the debugger and stops it at `stop`, a file's line, as a test
    /// runner asks: `argv` as a shell has it, its first word a built test, `python` or `node`.
    pub fn command(
        &self,
        argv: &[String],
        cwd: Option<String>,
        stop: (String, u64),
    ) -> Result<AcpDebugChanged, String> {
        let (program, args) = argv.split_first().ok_or("the command line is empty")?;
        let launch = DebugLaunch {
            program: program.clone(),
            args: args.to_vec(),
            cwd,
            ..DebugLaunch::default()
        };
        self.send(DebugAsk::Launch(launch), Some(stop))
    }

    fn send(&self, ask: DebugAsk, stop: Option<(String, u64)>) -> Result<AcpDebugChanged, String> {
        let gone = || "the debugger has ended".to_owned();
        let (reply, answer) = sync_channel(1);
        let ask = Input::Ask { ask, stop, reply };
        self.inputs.send(ask).map_err(|_| gone())?;
        answer.recv().map_err(|_| gone())
    }

    /// A program is being built, run or held, so its session is not one to unload.
    #[must_use]
    pub fn live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }
}

impl Drop for Debug {
    fn drop(&mut self) {
        let _already_over = self.inputs.send(Input::Gone);
        if let Some(thread) = self.thread.take() {
            let _panicked = thread.join();
        }
    }
}

fn serve(mut debugger: Debugger, inbox: &Receiver<Input>, live: &AtomicBool) {
    let (mut ticked, mut going) = (Instant::now(), false);
    while !(going && debugger.idle()) {
        let due = debugger.due();
        let tick = if debugger.live() { TICK } else { IDLE };
        let wait = due.map_or(tick, |due| due.saturating_duration_since(Instant::now()));
        match inbox.recv_timeout(wait.min(tick)) {
            Ok(Input::Ask { ask, stop, reply }) => {
                let after = match ask {
                    DebugAsk::Look => 0,
                    _ => u64::MAX,
                };
                debugger.ask(ask, stop);
                live.store(debugger.live(), Ordering::SeqCst);
                let _asker_gone = reply.send(debugger.whole(after));
            }
            Ok(Input::Planned { run, plan }) => debugger.planned(run, plan),
            Ok(Input::Said { run, role, text }) => debugger.said(run, role, &text),
            Ok(Input::Listening { run }) => debugger.listening(run),
            Ok(Input::Message { conn, message }) => debugger.message(conn, message),
            Ok(Input::Ended { conn, why }) => debugger.ended(conn, &why),
            Ok(Input::Gone) => {
                going = true;
                debugger.ask(DebugAsk::Stop, None);
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if ticked.elapsed() >= tick {
            ticked = Instant::now();
            debugger.tick();
        }
        live.store(debugger.live(), Ordering::SeqCst);
        if debugger.due().is_some_and(|due| due <= Instant::now()) {
            debugger.publish();
        }
    }
}

/// Each session's debugger, by the owner its jobs have too.
static OPEN: Mutex<Option<HashMap<JobOwner, Arc<Debug>>>> = Mutex::new(None);

fn open() -> MutexGuard<'static, Option<HashMap<JobOwner, Arc<Debug>>>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The debugger of the session `owner` is, made at the first ask, and made again when the session
/// moved to another folder with nothing running.
pub fn of(owner: JobOwner, place: Place, tell: Tell) -> Arc<Debug> {
    let mut open = open();
    let all = open.get_or_insert_default();
    if let Some(held) = all.get(&owner)
        && ((held.place == place && held.thread.is_some()) || held.live())
    {
        return Arc::clone(held);
    }
    let made = Arc::new(Debug::new(place, TOOLS, tell));
    if let Some(moved_away) = all.insert(owner, Arc::clone(&made)) {
        // Its program is over; its end waits for its adapter, which no other session waits for.
        let _or_dropped_here = std::thread::Builder::new().spawn(move || drop(moved_away));
    }
    made
}

/// The session's debugger when an app has asked for one.
#[must_use]
pub fn held(owner: JobOwner) -> Option<Arc<Debug>> {
    open().as_ref()?.get(&owner).cloned()
}

#[must_use]
pub fn live(owner: JobOwner) -> bool {
    held(owner).is_some_and(|debug| debug.live())
}

/// Ends a retired session's debugger, and its program with it.
pub(crate) fn retire(owner: JobOwner) {
    let gone = open().as_mut().and_then(|open| open.remove(&owner));
    drop(gone);
}
