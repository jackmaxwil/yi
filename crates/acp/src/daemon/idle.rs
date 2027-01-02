//! A worker nobody has used for ten minutes ends, and after it the daemon, once neither owes
//! anything. What keeps one up is named by `yi ps`.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::process::Child;
use tokio::sync::mpsc;
use yi_runtime::kernel::lifecycle::{RECLAIM_AFTER, TICK, cleanup_after, look_soon, not_short};
use yi_runtime::stop::{SETTLE, Stop};
use yi_types::acp_app::PREPARE_EXIT_METHOD;

use super::handover::Served;
use super::sole::{ENDING, Sole, holder};
use super::{ClientId, Input, Supervisor, now_ms, stopped_marker};

const EXIT_ID: &str = "exit_";
/// How soon a worker that owed something is asked again.
const AGAIN: Duration = Duration::from_secs(60);
/// How long no daemon answers before the process a service manager watches gives up on one.
pub(super) const UNANSWERED: Duration = Duration::from_secs(30);

/// As long as an idle kernel keeps. A wait set to nothing still leaves a daemon the moment its
/// first client takes to come.
fn after() -> Duration {
    cleanup_after().max(Duration::from_secs(1))
}

/// How often the daemon looks, sooner where the wait was shortened.
pub(super) fn every() -> Duration {
    (after() / 4).min(TICK)
}

/// Why a daemon never ends by itself: who started it expects to find it running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stays {
    Service,
    Terminal,
}

impl Stays {
    /// Invariant: asked once, as the process starts: a daemon that takes over from one under a
    /// service has the manager's own variables and its parent too, and is not what it watches.
    pub(super) fn now() -> Option<Self> {
        let parent = std::os::unix::process::parent_id();
        let named = std::fs::read_to_string(format!("/proc/{parent}/comm")).ok();
        let var = |name: &str| std::env::var(name).ok();
        if managed(var, std::process::id(), parent, named.as_deref()) {
            return Some(Self::Service);
        }
        std::io::IsTerminal::is_terminal(&std::io::stdin()).then_some(Self::Terminal)
    }

    pub(super) const fn word(self) -> &'static str {
        match self {
            Self::Service => "service",
            Self::Terminal => "terminal",
        }
    }

    pub(super) fn read(word: &str) -> Option<Self> {
        [Self::Service, Self::Terminal]
            .into_iter()
            .find(|stays| stays.word() == word)
    }
}

/// Whether launchd or systemd started this very process. Their variables reach all it starts, and
/// launchd names every app's too, so its parent is asked as well; systemd names the process.
fn managed(
    var: impl Fn(&str) -> Option<String>,
    own: u32,
    parent: u32,
    parent_named: Option<&str>,
) -> bool {
    let launchd = var("XPC_SERVICE_NAME")
        .is_some_and(|name| name != "0" && !name.is_empty() && !name.starts_with("application."));
    let systemd = match var("SYSTEMD_EXEC_PID") {
        Some(pid) => pid.parse() == Ok(own),
        // systemd before 248 names no process.
        None => var("INVOCATION_ID").is_some() && parent_named.map(str::trim) == Some("systemd"),
    };
    (launchd && parent == 1) || systemd
}

/// How long a worker has gone unused, and what it last said it owes.
pub(crate) struct Sign {
    used: Instant,
    ask_at: Instant,
    asked: Option<String>,
    owes: Vec<String>,
}

impl Default for Sign {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            used: now,
            ask_at: now,
            asked: None,
            owes: Vec::new(),
        }
    }
}

impl Sign {
    /// Invariant: a line written after the ask takes the ask back, or the worker that says it may
    /// go would take that line with it.
    pub(crate) fn written(&mut self) {
        self.asked = None;
    }

    /// Asks again later, `why` being what keeps the worker until then.
    fn wait(&mut self, why: &str) {
        self.asked = None;
        self.ask_at = Instant::now() + AGAIN.min(after());
        self.owes = vec![why.to_owned()];
    }
}

pub(super) struct Idle {
    /// When the daemon was last used, or last owed something of its own.
    pub(super) quiet: Instant,
    /// The workers that were let go and still end: each with its pid and since when.
    pub(super) leaving: Vec<(Child, Option<u32>, Instant)>,
    pub(super) stays: Option<Stays>,
}

impl Default for Idle {
    fn default() -> Self {
        Self {
            quiet: Instant::now(),
            leaving: Vec::new(),
            stays: None,
        }
    }
}

impl Idle {
    pub(super) fn touch(&mut self) {
        self.quiet = Instant::now();
    }
}

fn strings(rows: &[Value]) -> Vec<String> {
    let said = rows.iter().filter_map(Value::as_str);
    said.map(str::to_owned).collect()
}

impl Supervisor {
    pub(super) fn used(&mut self, root: &str) {
        self.idle.touch();
        if let Some(worker) = self.workers.get_mut(root) {
            worker.idle = Sign::default();
        }
    }

    /// A client leaves one session, or all: what it showed was in use until now.
    pub(super) fn let_go(&mut self, client: ClientId, session: Option<&str>) {
        let shown = (self.sessions.iter_mut())
            .filter(|(id, _)| session.is_none_or(|session| session == id.as_str()));
        let roots: Vec<String> = shown
            .filter_map(|(_, entry)| {
                super::turns::forget(entry, client);
                (entry.attached.remove(&client)).then(|| entry.root.clone())
            })
            .collect();
        roots.iter().for_each(|root| self.used(root));
    }

    /// A client shows a session of it, or an answer is still owed on either side.
    fn in_use(&self, root: &str) -> bool {
        let attached =
            |entry: &super::SessionEntry| entry.root == root && !entry.attached.is_empty();
        self.sessions.values().any(attached)
            || self.requests.values().any(|request| request.root == root)
            || self.worker_requests.values().any(|held| held.root == root)
            || self.swapping(root)
    }

    /// Asks each worker unused for long enough whether it may end, and sees off those that do. One
    /// costs less to start again than a kernel, so while the host is `short` it goes that soon.
    pub(super) async fn ask_idle(&mut self, short: bool) {
        let mut ended = Vec::new();
        self.idle.leaving.retain_mut(|(child, pid, since)| {
            if since.elapsed() > SETTLE {
                let _killed = child.start_kill();
            }
            let left = matches!(child.try_wait(), Ok(None));
            if !left {
                ended.push(*pid);
            }
            left
        });
        ended.into_iter().for_each(|pid| self.reap_worker(pid));
        for worker in self.workers.values_mut() {
            let late = worker.idle.asked.is_some() && worker.idle.ask_at.elapsed() > SETTLE;
            if late {
                worker.idle.wait("it has not said what it owes");
            }
        }
        let unused = |sign: &Sign| sign.used.elapsed() >= RECLAIM_AFTER;
        let mut workers = self.workers.iter();
        if workers.any(|(root, worker)| unused(&worker.idle) && !self.in_use(root)) {
            look_soon();
        } else {
            not_short();
        }
        let wait = if short {
            RECLAIM_AFTER.min(after())
        } else {
            after()
        };
        let idle = |sign: &Sign| {
            sign.asked.is_none() && sign.used.elapsed() >= wait && sign.ask_at <= Instant::now()
        };
        let workers = self.workers.iter();
        let roots: Vec<String> = workers
            .filter(|(root, worker)| idle(&worker.idle) && !self.in_use(root))
            .map(|(root, _)| root.clone())
            .collect();
        for root in roots {
            let id = format!("{EXIT_ID}{}", self.swap.fresh_id());
            let ask = json!({"jsonrpc": "2.0", "id": id, "method": PREPARE_EXIT_METHOD});
            let taken = self.write_worker(&root, ask.to_string()).await;
            if let Some(worker) = self.workers.get_mut(&root).filter(|_| taken) {
                worker.idle.asked = Some(id);
                worker.idle.ask_at = Instant::now();
            }
        }
    }

    /// Takes a worker's answer to [`Self::ask_idle`]. One that cannot say owes: a build older than
    /// the question refuses it.
    pub(super) fn exit_answered(&mut self, root: &str, frame: &Value) -> bool {
        let id = frame.get("id").and_then(Value::as_str);
        let Some(id) = id.filter(|id| id.starts_with(EXIT_ID) && frame.get("method").is_none())
        else {
            return false;
        };
        let used = self.in_use(root);
        let asked = |sign: &Sign| sign.asked.as_deref() == Some(id);
        let Some(worker) = (self.workers.get_mut(root)).filter(|worker| asked(&worker.idle)) else {
            return true;
        };
        let owes = frame.pointer("/result/owes").and_then(Value::as_array);
        if owes.is_some_and(Vec::is_empty) && !used {
            self.let_worker_go(root);
            return true;
        }
        worker.idle.wait("its build cannot say what it owes");
        if let Some(owes) = owes {
            worker.idle.owes = strings(owes);
        }
        true
    }

    /// Invariant: not a crash: its sessions stay listed, not loaded, with their terminals, and the
    /// next request of any of them starts another worker.
    fn let_worker_go(&mut self, root: &str) {
        let Some(worker) = self.workers.remove(root) else {
            return;
        };
        drop(worker.stdin);
        let pid = worker.child.id();
        (self.idle.leaving).push((worker.child, pid, Instant::now()));
        self.lsp_permits.release_root(root);
        self.keep_serving_permits();
        self.swap.begun.remove(root);
        let sessions = &mut self.sessions;
        for entry in sessions.values_mut().filter(|entry| entry.root == root) {
            entry.loaded = false;
            entry.last_state = entry.last_state.take().map(|_| "idle".to_owned());
        }
        let others = |id: &String| sessions.get(id).is_none_or(|entry| entry.root != root);
        self.lenders.retain(|id, _| others(id));
        self.parked.retain(|id, _| others(id));
        self.persist();
    }

    /// What the daemon still owes, named; `but` is the client that asks.
    pub(super) fn owes(&self, but: Option<ClientId>) -> Vec<String> {
        let clients = self.clients.keys().filter(|id| Some(**id) != but).count();
        let programs = self.terminals.running();
        let settings = (self.settings_tail.as_ref()).is_some_and(|task| !task.is_finished());
        let channels = self.options.session_dir.join("channels");
        let letters = yi_runtime::post::unread_letters(&channels, now_ms());
        // One that started its session once is not tried again, whatever became of it.
        let tried = |letter: &yi_runtime::post::Waiting| {
            (self.woken).contains(&(letter.session.clone(), letter.request.id.0.clone()))
        };
        let letters = letters
            .iter()
            .filter(|letter| self.starts(&letter.session, &letter.request) && !tried(letter));
        let letters = letters.count();
        let facts = [
            (clients > 0, format!("{clients} connected client(s)")),
            (
                programs > 0,
                format!("{programs} terminal(s) running a program"),
            ),
            (
                letters > 0,
                format!("{letters} unread letter(s) to stopped sessions"),
            ),
            (
                settings || self.swap.updating.load(Ordering::SeqCst),
                "an update or a settings change is being written".to_owned(),
            ),
        ];
        let held = facts.into_iter().filter(|(is, _)| *is);
        held.map(|(_, said)| said).collect()
    }

    /// Why this daemon stays however idle it is. A pairing list that cannot be read counts.
    pub(super) fn stays(&self) -> Option<&'static str> {
        let unpaired =
            || crate::pair::paired(&self.options.home).is_ok_and(|list| list.clients.is_empty());
        match self.idle.stays {
            Some(Stays::Service) => Some("a service runs it"),
            Some(Stays::Terminal) => Some("it was started by hand in a terminal"),
            None if self.options.relay.is_some() => Some("it waits at a relay"),
            None if !unpaired() => Some("a device is paired with it"),
            None => None,
        }
    }

    /// All that is owed here, for the daemon's status.
    pub(super) fn keeps(&self, but: ClientId) -> Vec<String> {
        let mut keeps = self.owes(Some(but));
        for (root, worker) in &self.workers {
            match worker.idle.owes.as_slice() {
                [] => keeps.push(format!(
                    "{root}: used {} s ago",
                    worker.idle.used.elapsed().as_secs()
                )),
                owes => keeps.extend(owes.iter().map(|why| format!("{root}: {why}"))),
            }
        }
        keeps.sort_unstable();
        let leaving = self.idle.leaving.len();
        keeps.extend((leaving > 0).then(|| format!("{leaving} worker(s) ending")));
        keeps
    }

    /// Whether nothing was owed for as long as an idle kernel keeps.
    fn over(&mut self) -> bool {
        if self.stays().is_some() || !self.workers.is_empty() || !self.idle.leaving.is_empty() {
            return false;
        }
        if !self.owes(None).is_empty() {
            self.idle.touch();
        }
        self.idle.quiet.elapsed() >= after()
    }
}

/// True once nothing is owed and no path leads here. Invariant: the path goes first and comes back
/// for whoever connected before it went, so no client finds a daemon that will not answer.
pub(super) async fn leave(
    sup: &mut Supervisor,
    rx: &mut mpsc::UnboundedReceiver<Input>,
    served: &mut Served,
    sole: &Sole,
    came: impl FnOnce(),
) -> std::io::Result<bool> {
    if !sup.over() {
        return Ok(false);
    }
    served.pause();
    came();
    let gone = sole.step_aside();
    let first = served.waiting();
    // A request is written before its sender looks for a daemon, and this looks after the path went.
    if gone && first.is_none() && rx.is_empty() && sup.owes(None).is_empty() {
        sole.withdraw();
        return Ok(true);
    }
    sole.step_back();
    sup.idle.touch();
    if let Some(stream) = first {
        served.take(stream, &sup.input)?;
    }
    served.accept(sup.input.clone())?;
    Ok(false)
}

fn answers(socket: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(socket).is_ok()
}

/// What the process a service manager started does once another daemon serves: it passes a stop on,
/// and fails when none has answered for `within`, unless a person stopped it.
pub(super) async fn watch(socket: &Path, stop: &mut Stop, within: Duration) -> i32 {
    let mut answered = Instant::now();
    while stop.asked().is_none() {
        if answers(socket) {
            answered = Instant::now();
        } else if answered.elapsed() >= within {
            return i32::from(!stopped_marker(socket).exists());
        }
        tokio::select! {
            () = tokio::time::sleep(within / 6) => {}
            _asked = stop.next() => break,
        }
    }
    pass_on(socket).await;
    0
}

/// Ends the daemon that serves `socket`, and waits for it.
async fn pass_on(socket: &Path) {
    // systemd may have asked the daemon itself; asked twice, it would end without saving.
    let asked = Instant::now();
    while answers(socket) && asked.elapsed() < Duration::from_secs(1) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let pid = holder(socket).filter(|_| answers(socket));
    let pid = pid.and_then(|pid| i32::try_from(pid).ok());
    if let Some(pid) = pid.and_then(rustix::process::Pid::from_raw) {
        let _gone = rustix::process::kill_process(pid, rustix::process::Signal::Term);
    }
    if pid.is_none()
        && let Ok(mut line) = std::os::unix::net::UnixStream::connect(socket)
    {
        // A daemon older than the lock, or in a folder that takes none, names no process.
        let ask = json!({"jsonrpc": "2.0", "id": 1, "method": "_yi/shutdown"});
        let _asked = std::io::Write::write_all(&mut line, format!("{ask}\n").as_bytes());
        while answers(socket) && asked.elapsed() < SETTLE {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    while holder(socket).is_some() && asked.elapsed() < ENDING {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::{UnixListener, UnixStream};

    use super::super::tests::supervisor_with_rows;
    use super::*;

    type Check = Result<(), Box<dyn std::error::Error>>;

    /// Dies with a daemon that believes itself a service because one is above it somewhere: a
    /// successor and a terminal's own shell have launchd's word, and all of a unit has systemd's.
    #[test]
    fn a_service_is_told_by_its_manager_and_its_parent() {
        let asked = |vars: &[(&str, &str)], parent: u32, named: Option<&str>| {
            let of = |name: &str| vars.iter().find(|(key, _)| *key == name);
            managed(
                |name| of(name).map(|(_, value)| (*value).to_owned()),
                70,
                parent,
                named,
            )
        };
        let launchd = [("XPC_SERVICE_NAME", "yi.daemon")];
        assert!(asked(&launchd, 1, None));
        assert!(
            !asked(&launchd, 60, None),
            "started by something launchd runs"
        );
        assert!(!asked(&[("XPC_SERVICE_NAME", "0")], 1, None));
        let app = [("XPC_SERVICE_NAME", "application.com.mitchellh.ghostty.1.2")];
        assert!(!asked(&app, 1, None), "detached from a terminal app");
        let id = ("INVOCATION_ID", "4f");
        assert!(asked(
            &[id, ("SYSTEMD_EXEC_PID", "70")],
            1,
            Some("systemd\n")
        ));
        let other = [id, ("SYSTEMD_EXEC_PID", "60")];
        assert!(
            !asked(&other, 1, Some("systemd\n")),
            "another process's word"
        );
        assert!(asked(&[id], 900, Some("systemd\n")));
        assert!(!asked(&[id], 900, Some("zsh\n")));
        assert!(!asked(&[], 1, Some("systemd\n")));
    }

    fn past() -> Result<Instant, String> {
        let long = after().saturating_add(Duration::from_secs(1));
        (Instant::now().checked_sub(long)).ok_or_else(|| "this machine just started".to_owned())
    }

    /// Dies with a worker that outlives its use, with one ended while it owes, or with one whose
    /// end takes its sessions or a line written after the ask.
    #[tokio::test]
    async fn a_worker_that_owes_nothing_ends_and_its_sessions_stay() -> Check {
        let mut sup = supervisor_with_rows();
        let root = sup.sessions.values().next().ok_or("no row")?.root.clone();
        for entry in sup.sessions.values_mut() {
            (entry.loaded, entry.root) = (true, root.clone());
            entry.attached.clear();
        }
        let rows = sup.sessions.len();
        sup.workers.clear();
        let mut child = tokio::process::Command::new("cat")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let worker = super::super::Worker {
            child,
            stdin,
            generation: 1,
            idle: Sign::default(),
        };
        sup.workers.insert(root.clone(), worker);
        let asked = |sup: &Supervisor| {
            let worker = sup.workers.get(&root);
            worker.and_then(|worker| worker.idle.asked.clone())
        };
        let old = |sup: &mut Supervisor| -> Result<(), String> {
            let sign = &mut sup.workers.get_mut(&root).ok_or("no worker")?.idle;
            (sign.used, sign.ask_at) = (past()?, past()?);
            Ok(())
        };
        sup.ask_idle(false).await;
        assert_eq!(asked(&sup), None, "asked while it was used");
        sup.workers.get_mut(&root).ok_or("no worker")?.idle.used =
            (Instant::now().checked_sub(RECLAIM_AFTER)).ok_or("no past")?;
        sup.ask_idle(false).await;
        assert_eq!(asked(&sup), None, "asked early with room to spare");
        sup.ask_idle(true).await;
        assert!(asked(&sup).is_some(), "kept on a host that is short");
        (sup.workers.get_mut(&root).ok_or("no worker")?.idle).written();
        old(&mut sup)?;
        let (client, entry) = (7, sup.sessions.values_mut().next().ok_or("no row")?);
        entry.attached.insert(client);
        sup.ask_idle(false).await;
        assert_eq!(asked(&sup), None, "asked while a client shows it");
        sup.let_go(client, None);
        sup.ask_idle(false).await;
        assert_eq!(asked(&sup), None, "asked as its last client left");

        old(&mut sup)?;
        sup.ask_idle(false).await;
        sup.workers.get_mut(&root).ok_or("no worker")?.idle.ask_at = past()?;
        sup.ask_idle(false).await;
        assert_eq!(asked(&sup), None, "an ask nobody answers was waited on");
        assert!(sup.keeps(0).iter().any(|why| why.contains("has not said")));

        old(&mut sup)?;
        sup.ask_idle(false).await;
        let id = asked(&sup).ok_or("never asked")?;
        assert!(sup.write_worker(&root, "{}".to_owned()).await);
        let free = |id: &str| json!({"jsonrpc": "2.0", "id": id, "result": {"owes": []}});
        assert!(sup.exit_answered(&root, &free(&id)));
        assert!(sup.workers.contains_key(&root), "ended with a line unread");

        sup.ask_idle(false).await;
        let id = asked(&sup).ok_or("not asked again")?;
        let refused = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601}});
        assert!(sup.exit_answered(&root, &refused));
        assert!(sup.workers.contains_key(&root), "an older build was ended");
        assert!(sup.keeps(0).iter().any(|why| why.contains("cannot say")));

        old(&mut sup)?;
        sup.ask_idle(false).await;
        let id = asked(&sup).ok_or("not asked a third time")?;
        assert!(sup.exit_answered(&root, &free(&id)));
        assert!(sup.workers.is_empty());
        assert_eq!(sup.sessions.len(), rows, "its sessions went with it");
        assert!(sup.sessions.values().all(|entry| !entry.loaded));
        let until = Instant::now() + Duration::from_secs(10);
        while !sup.idle.leaving.is_empty() && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(10)).await;
            sup.ask_idle(false).await;
        }
        assert!(sup.idle.leaving.is_empty(), "its process was left");
        Ok(())
    }

    /// Dies with a client lost to a daemon that was ending: one that comes before the path goes is
    /// served by it, and one that comes after finds no path, so it starts the next.
    #[tokio::test]
    async fn a_client_that_comes_while_the_daemon_ends_is_served() -> Check {
        let dir = std::env::temp_dir().join(format!("yi-leave-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let socket = dir.join("s.sock");
        let mut sup = supervisor_with_rows();
        sup.workers.clear();
        (sup.options.socket, sup.options.home) = (socket.clone(), dir.clone());
        sup.options.session_dir = dir.join("sessions");
        let (input, mut rx) = mpsc::unbounded_channel();
        sup.input = input.clone();
        let (fd, sole) = Sole::claim(&socket, || true)?.ok_or("nobody serves")?;
        let (_ledger, writer) = super::super::spawn_ledger_writer(dir.join("ledger"));
        let mut served = Served::new(fd, writer);
        served.accept(input)?;
        assert!(!leave(&mut sup, &mut rx, &mut served, &sole, || {}).await?);

        sup.idle.quiet = past()?;
        let mut came = None;
        let connects = || came = UnixStream::connect(&socket).ok();
        assert!(!leave(&mut sup, &mut rx, &mut served, &sole, connects).await?);
        assert!(came.is_some(), "it found no path");
        assert!(
            matches!(rx.recv().await, Some(Input::Client(..))),
            "not served"
        );
        assert!(socket.exists(), "the path did not come back");
        let _later = UnixStream::connect(&socket)?;
        let heard = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await?;
        assert!(
            matches!(heard, Some(Input::Client(..))),
            "it stopped accepting"
        );

        drop(came);
        sup.idle.quiet = past()?;
        sup.idle.stays = Some(Stays::Terminal);
        assert!(!leave(&mut sup, &mut rx, &mut served, &sole, || {}).await?);
        sup.idle.stays = None;
        while rx.try_recv().is_ok() {}
        sup.idle.quiet = past()?;
        assert!(leave(&mut sup, &mut rx, &mut served, &sole, || {}).await?);
        let after = UnixStream::connect(&socket).err().map(|error| error.kind());
        assert_eq!(after, Some(std::io::ErrorKind::NotFound));
        assert!(!stopped_marker(&socket).exists(), "nobody stopped it");
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    /// Dies with a service manager told a daemon failed that a person stopped, or told all is well
    /// when none answers; and with a watcher that gives up on one that does.
    #[tokio::test]
    async fn a_watcher_ends_as_a_failure_unless_the_daemon_was_stopped() -> Check {
        let dir = std::env::temp_dir().join(format!("yi-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let socket = dir.join("s.sock");
        let (mut stop, short) = (Stop::server(), Duration::from_millis(300));
        let answering = UnixListener::bind(&socket)?;
        let still = tokio::time::timeout(short * 4, watch(&socket, &mut stop, short)).await;
        assert!(still.is_err(), "it left beside a daemon that answers");
        drop(answering);
        assert_eq!(watch(&socket, &mut stop, short).await, 1);
        std::fs::write(stopped_marker(&socket), b"")?;
        assert_eq!(watch(&socket, &mut stop, short).await, 0);

        // A daemon without the lock is asked over its socket.
        std::fs::remove_file(&socket)?;
        let older = UnixListener::bind(&socket)?;
        let asked = std::thread::Builder::new().spawn(move || {
            loop {
                let mut said = String::new();
                let (client, _) = older.accept().map_err(|error| error.to_string())?;
                let _read =
                    std::io::BufRead::read_line(&mut std::io::BufReader::new(client), &mut said);
                if said.contains("_yi/shutdown") {
                    return Ok::<(), String>(());
                }
            }
        })?;
        pass_on(&socket).await;
        asked.join().map_err(|_| "panicked")??;
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
