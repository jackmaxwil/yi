//! Start-up: the user's own files, the inbox, the wire client, the effect sink and the
//! sources a window needs, and what quitting stops and writes.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::mpsc::{SyncSender, TrySendError, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rune::AppHandle;
use yd_core::command::table::{Route, Run};
use yd_core::feed::{FeedEvent, FeedStatus, SourceCmd, TERMINAL, WEB};
use yd_core::findings::triage::{self, Triage, TriageMsg};
use yd_core::ids::{FeedId, Millis, SettingKey};
use yd_core::inbox::{Sender, inbox};
use yd_core::msg::{Effect, Msg};
use yd_core::pane::PaneKind;
use yd_core::reduce::step::commands::CANCEL_ASKS;
use yd_core::reduce::step::detach::LEFT;
use yd_core::settings::schema::{Control, Setting, SettingValue, Store};
use yd_core::wire::client::{Client, Clock, Config, UnixLink};
use yd_core::wire::event::{Down, WireEvent};
use yd_panes::settings::pane::{bind, file};
use yd_sources::browser::{self, Chrome};
use yd_sources::pty::{self, Screen, Spawn};
use yd_sources::{registry, server};
use yd_ui::disk::Disk;
use yd_ui::shown::{self, Resting};
use yd_ui::term::view::state::Shells;
use yd_ui::theme;
use yd_ui::win::{Hub, Win, dispatch, hand_over};

mod asks;
mod folder;

/// The flag that points the app at another server; a journey's private one, say.
pub const SOCKET_FLAG: &str = "--socket";
/// A headless run's own folder of user files, as `--files <folder>`: a journey's, never the user's.
pub const FILES_FLAG: &str = "--files";
pub const SOCKET_KEY: &str = "app.socket";
/// Where Yi's daemon listens unless the setting or the flag says otherwise.
pub const SOCKET_DEFAULT: &str = "~/.yi/daemon.sock";
pub const SOCKET: Setting = Setting {
    key: SettingKey::fixed(SOCKET_KEY),
    group: std::borrow::Cow::Borrowed("Server"),
    name: std::borrow::Cow::Borrowed("Socket"),
    description: std::borrow::Cow::Borrowed("Where yi serve listens."),
    control: Control::Text,
    store: Store::App,
    default: Some(SettingValue::Text(std::borrow::Cow::Borrowed(
        SOCKET_DEFAULT,
    ))),
    value: None,
};
const POLL: Duration = Duration::from_secs(5);
/// How long quitting waits for the wire's threads; a handshake in flight can take longer.
const GRACE: Duration = Duration::from_secs(2);
/// How long quitting waits for the sources: a shell is hung up, then killed after two seconds.
const SOURCES_GRACE: Duration = Duration::from_secs(3);
/// Asks queued for one source before more are refused: a source that falls this far behind
/// is stuck, and the UI thread never waits on it.
const ASKS: usize = 256;

/// What the app started: the client, each running source's ask channel, and messages the
/// sink made that must be stepped after it returns.
pub struct Running {
    client: Option<Client>,
    sources: HashMap<FeedId, SyncSender<SourceCmd>>,
    resting: Resting,
    /// Since when nobody sees a window and no thread works, and whether the client rests by now.
    idle: (Option<Millis>, bool),
    /// Each started source's thread, so quitting can wait for it to stop its child.
    threads: Vec<JoinHandle<Option<()>>>,
    pending: Vec<Msg>,
    inbox: Sender,
    clock: Clock,
    hub: Weak<RefCell<Hub>>,
}

/// Where the hub keeps the running app, so the sink, `poll` and quitting share it.
#[derive(Default)]
pub struct Started(Option<Rc<RefCell<Running>>>);

/// The app's folder name under the user's config folder, shared with the windows' places.
const APP: &str = "yi-desktop";

/// Where the user's own files are: the settings file, the themes folder, the triage file and
/// the folder of plugin panes.
pub struct Files {
    pub settings: file::Disk,
    pub themes: PathBuf,
    pub triage: PathBuf,
    pub panes: PathBuf,
    /// The approvals that wait, as Yi asked them: Yi answers only the id it asked under.
    pub asks: PathBuf,
}

impl Files {
    /// The native app's: under its config folder. None when the Mac names no home.
    pub fn app() -> Option<Self> {
        let folder = rune::dirs::AppDirs::new(APP)?.config().to_path_buf();
        Some(Self {
            settings: file::Disk::app(),
            ..Self::under(&folder)
        })
    }

    /// The folder a headless run was told with `--files <folder>`, if it was.
    pub fn told(args: &[String]) -> Option<Self> {
        let at = args.iter().position(|arg| arg == FILES_FLAG)?;
        let folder = args.get(at.saturating_add(1))?;
        Some(Self::under(Path::new(folder)))
    }

    /// All of them in `folder`: what a test keeps under the lane's `target/`.
    pub fn under(folder: &Path) -> Self {
        Self {
            settings: file::Disk::in_folder(folder),
            themes: folder.join("themes"),
            triage: folder.join("findings.json"),
            panes: folder.join("panes"),
            asks: folder.join("asks.jsonl"),
        }
    }
}

/// The triage file, and the revision of the triage last handed to be written. No path
/// means nothing is saved: no file was asked for, or the one there did not read.
#[derive(Default)]
struct Kept {
    triage: Option<PathBuf>,
    revision: u64,
    asks: Option<PathBuf>,
    /// The asks as last handed to be written.
    written: String,
}

/// Reads the user's files into the hub and starts the worker that writes them: the themes,
/// the settings and the theme they name, the folder of plugin panes, then the triage.
pub fn files(hub: &mut Hub, files: Files) {
    theme::files::open(hub, files.themes);
    bind::list_themes(hub);
    file::restore(hub, files.settings);
    bind::theme(hub);
    yd_panes::script_pane::pane::open(hub, files.panes);
    let read = triage::open(&files.triage);
    if !read.may_save {
        let path = files.triage.display();
        let _ = writeln!(
            std::io::stderr(),
            "yi-desktop: {path} did not read; triage is not saved over it"
        );
    }
    let revision = read.triage.revision;
    yd_core::msg::step(&mut hub.model, Msg::Triage(TriageMsg::Loaded(read.triage)));
    asks::restore(hub, &files.asks);
    let written = hub.model.wire.kept();
    if let Some(kept) = hub.panes.get_mut::<Kept>(None) {
        *kept = Kept {
            triage: read.may_save.then_some(files.triage),
            revision,
            asks: Some(files.asks),
            written,
        };
    }
    match (Disk::start(), hub.panes.get_mut::<Disk>(None)) {
        (Ok(started), Some(disk)) => *disk = started,
        (Err(why), _) => {
            let _ = writeln!(
                std::io::stderr(),
                "yi-desktop: no thread for file writes: {why}"
            );
        }
        (Ok(_), None) => {}
    }
}

/// The triage to write and where, when it changed since it was last handed over.
fn unsaved(hub: &mut Hub) -> Option<(PathBuf, Triage)> {
    let revision = hub.model.findings.triage.revision;
    let kept = hub.panes.get_mut::<Kept>(None)?;
    let path = kept.triage.clone().filter(|_| kept.revision != revision)?;
    kept.revision = revision;
    Some((path, hub.model.findings.triage.clone()))
}

fn save(path: &Path, triage: &Triage) {
    if let Err(why) = triage::save(path, triage) {
        let _ = writeln!(std::io::stderr(), "yi-desktop: {why}");
    }
}

/// Hands the triage to the worker when its revision has moved. The poll calls it; nothing
/// a window draws changes.
pub fn keep(win: &mut Win) {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    if let Some((path, asks)) = asks::unsaved(&mut hub) {
        match hub.panes.get::<Disk>(None) {
            Some(disk) => disk.run(move || asks::save(&path, &asks)),
            None => asks::save(&path, &asks),
        }
    }
    let Some((path, triage)) = unsaved(&mut hub) else {
        return;
    };
    match hub.panes.get::<Disk>(None) {
        Some(disk) => disk.run(move || save(&path, &triage)),
        None => save(&path, &triage),
    }
}

/// Lets the worker finish, then writes what no poll handed over: quitting waits for both.
fn settle_files(win: &mut Win) {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    if let Some(disk) = hub.panes.get_mut::<Disk>(None) {
        disk.finish();
    }
    theme::files::close(&mut hub);
    if let Some((path, triage)) = unsaved(&mut hub) {
        save(&path, &triage);
    }
    if let Some((path, asks)) = asks::unsaved(&mut hub) {
        asks::save(&path, &asks);
    }
}

/// The socket from `--socket <path>`, else the setting, with `~/` taken as `home`.
pub fn socket(args: &[String], setting: Option<&str>, home: &Path) -> PathBuf {
    let flag = args
        .iter()
        .position(|arg| arg == SOCKET_FLAG)
        .and_then(|at| args.get(at.saturating_add(1)));
    let path = flag.map_or(setting.unwrap_or(SOCKET_DEFAULT), String::as_str);
    path.strip_prefix("~/")
        .map_or_else(|| PathBuf::from(path), |rest| home.join(rest))
}

/// Whether [`start`] will connect: the native app, or a run told its socket.
pub fn connects(native: bool) -> bool {
    native || rune::extra_args().iter().any(|arg| arg == SOCKET_FLAG)
}

/// Wires the window to the world. Only the native app may reach the default socket; any
/// other run connects only when told one, so a scene or a test never reaches the user's own.
pub fn start(win: &mut Win, app: AppHandle<Win>, native: bool) {
    let args = rune::extra_args();
    if !connects(native) {
        return;
    }
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    if hub
        .panes
        .get::<Started>(None)
        .is_some_and(|s| s.0.is_some())
    {
        return;
    }
    let setting = match hub.model.settings.value(SOCKET_KEY) {
        Some(SettingValue::Text(path)) => Some(path.to_string()),
        _ => None,
    };
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let socket = socket(args, setting.as_deref(), &home);
    let wake = app.clone();
    let (sender, inbox) = inbox(move || wake.wake());
    hub.set_inbox(inbox);
    let running = Rc::new(RefCell::new(Running::new(
        Rc::downgrade(&win.hub),
        sender.clone(),
        server::clock(),
    )));
    let start = server::starter(server::installed_yi().unwrap_or_else(|missing| missing.fallback));
    let config = Config {
        link: Box::new(UnixLink::new(socket, Some(start))),
        poll: Some(POLL),
        client: APP,
    };
    if let Ok(mut run) = running.try_borrow_mut() {
        match Client::spawn(config, sender, run.clock.clone()) {
            Ok(client) => run.client = Some(client),
            Err(error) => {
                let at = (run.clock)();
                let why = Down::StartFailed(error.to_string());
                run.pending.push(Msg::Wire(WireEvent::Down { at, why }));
            }
        }
    }
    let sink = Rc::clone(&running);
    hub.set_sink(move |effect| {
        if let Ok(mut run) = sink.try_borrow_mut() {
            run.carry(effect);
        }
    });
    if let Some(started) = hub.panes.get_mut::<Started>(None) {
        started.0 = Some(running);
    }
}

/// Steps what the sink could not step itself; true when there was any.
pub fn settle(win: &mut Win) -> bool {
    let pending = running(win).map(|run| {
        run.try_borrow_mut()
            .map(|mut run| std::mem::take(&mut run.pending))
            .unwrap_or_default()
    });
    let pending = pending.unwrap_or_default();
    let any = !pending.is_empty();
    pending.into_iter().for_each(|msg| dispatch(win, msg));
    any
}

/// Rests the connection while no window is in sight and no thread works, and takes it up again.
pub fn rest(win: &Win) {
    let Some(running) = running(win) else { return };
    let (Ok(hub), Ok(mut run)) = (win.hub.try_borrow(), running.try_borrow_mut()) else {
        return;
    };
    let now = (run.clock)();
    let mut windows = hub.model.grid.windows.iter();
    let seen = windows.any(|window| shown::seen(&hub, window.id));
    run.rest(!seen && hub.model.wire.unused(now), now);
}

/// The file whose words the server does not have, after giving it a moment to take them.
pub fn unkept(win: &mut Win) -> Option<(String, u64)> {
    hand_over(win, GRACE)
}

/// Hands over unsaved words, answers every waiting ask `cancelled`, writes the user's files, then
/// stops the client and every source the app started. The daemon is left running: others share it.
pub fn quit(win: &mut Win) {
    hand_over(win, GRACE);
    dispatch(win, Msg::Command(Route::Wire, Run::new(CANCEL_ASKS)));
    settle_files(win);
    let Some(running) = running(win) else { return };
    // Nobody steps the model any more: a source that waited for room could not stop its child.
    let inbox = win.hub.try_borrow_mut().ok();
    if let Some(inbox) = inbox.and_then(|mut hub| hub.take_inbox()) {
        std::thread::spawn(move || inbox.discard());
    }
    if let Ok(mut run) = running.try_borrow_mut() {
        // Dropping an ask channel ends its source: a shell is hung up, a watcher stops.
        run.sources.clear();
        let threads = std::mem::take(&mut run.threads);
        let asked = Instant::now();
        if let Some(client) = run.client.take() {
            client.close(GRACE).ok();
        }
        join_within(threads, SOURCES_GRACE.saturating_sub(asked.elapsed()));
    }
}

/// Waits up to `grace` for the source threads to end; how many were still running.
fn join_within(mut threads: Vec<JoinHandle<Option<()>>>, grace: Duration) -> usize {
    let deadline = Instant::now().checked_add(grace);
    loop {
        let (done, running): (Vec<_>, Vec<_>) =
            threads.into_iter().partition(JoinHandle::is_finished);
        done.into_iter().for_each(|thread| drop(thread.join()));
        threads = running;
        if threads.is_empty() || deadline.is_none_or(|at| Instant::now() >= at) {
            return threads.len();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn running(win: &Win) -> Option<Rc<RefCell<Running>>> {
    let hub = win.hub.try_borrow().ok()?;
    hub.panes.get::<Started>(None)?.0.clone()
}

impl Running {
    pub fn new(hub: Weak<RefCell<Hub>>, inbox: Sender, clock: Clock) -> Self {
        Self {
            client: None,
            sources: HashMap::new(),
            resting: Resting::default(),
            idle: (None, false),
            threads: Vec::new(),
            pending: Vec::new(),
            inbox,
            clock,
            hub,
        }
    }

    /// The sink: a request to the client, an ask to its source, a window effect to the
    /// window layer, a notice to the system.
    pub fn carry(&mut self, effect: Effect) {
        match effect {
            Effect::Wire(request) => {
                // Incident: the app's own poll began the wait again, so the link never rested.
                if self.idle.1 {
                    self.idle = (None, false);
                }
                let id = request.id.clone();
                let sent = self.client.as_ref().map(|client| client.send(request));
                if let (Some(id), Some(Err(_)) | None) = (id, sent) {
                    let at = (self.clock)();
                    self.pending.push(Msg::Wire(WireEvent::Unsent { at, id }));
                }
            }
            Effect::Source(feed, ask) => self.ask(feed, ask),
            Effect::Window(_) => {
                if let Some(hub) = self.hub.upgrade() {
                    crate::windows::hub::reconcile(&hub);
                }
            }
            Effect::Notify(notice) => crate::notify::post(&notice),
            Effect::Finished(_) if self.quiet() => {}
            Effect::Finished(_) => yd_sources::sound::ping(),
        }
    }

    /// A headless run makes no sound, as the console's does not.
    fn quiet(&self) -> bool {
        let hub = self.hub.upgrade();
        hub.is_some_and(|hub| {
            let hub = hub.try_borrow().ok();
            let windows = hub
                .as_ref()
                .and_then(|hub| hub.panes.get::<crate::windows::hub::Registry>(None));
            windows.is_some_and(crate::windows::hub::Registry::headless)
        })
    }

    /// Lets the connection go once the app was `quiet` for [`LEFT`], so it holds no daemon up;
    /// a window in sight takes it up again.
    fn rest(&mut self, quiet: bool, now: Millis) {
        let Some(client) = &self.client else { return };
        let (idle, rests) = &mut self.idle;
        if !quiet {
            if std::mem::take(rests) {
                client.wake();
            }
            *idle = None;
            return;
        }
        let since = *idle.get_or_insert(now);
        if !*rests && now.0.saturating_sub(since.0) >= LEFT.0 {
            client.rest();
            *rests = true;
        }
    }

    /// Hands `ask` to the source of `feed`, starting it on its first ask.
    fn ask(&mut self, feed: FeedId, ask: SourceCmd) {
        let close = ask == SourceCmd::Close;
        if self.resting.note(feed, &ask) && !self.sources.contains_key(&feed) {
            return;
        }
        let sent = match self.sources.get(&feed) {
            Some(tx) => tx.try_send(ask),
            None => Err(TrySendError::Disconnected(ask)),
        };
        let ask = match sent {
            Ok(()) => None,
            Err(TrySendError::Full(_)) => {
                self.fail(feed, format!("{} is not keeping up", feed.source));
                None
            }
            Err(TrySendError::Disconnected(ask)) => Some(ask),
        };
        if let Some(ask) = ask.filter(|_| !close) {
            match self.spawn(feed) {
                Ok((tx, thread)) => {
                    if self.resting.has(feed) {
                        tx.try_send(SourceCmd::Seen(false)).ok();
                    }
                    tx.try_send(ask).ok();
                    self.threads.retain(|thread| !thread.is_finished());
                    self.threads.push(thread);
                    self.sources.insert(feed, tx);
                }
                Err(why) => self.fail(feed, why),
            }
        }
        if close {
            self.sources.remove(&feed);
        }
    }

    fn fail(&mut self, feed: FeedId, why: String) {
        let status = FeedEvent::Status(FeedStatus::Error(why));
        self.pending.push(Msg::Feed(feed, status));
    }

    fn spawn(
        &self,
        feed: FeedId,
    ) -> Result<(SyncSender<SourceCmd>, JoinHandle<Option<()>>), String> {
        let (tx, rx) = sync_channel(ASKS);
        let out = self.inbox.feed(feed);
        let name = format!("yd-{}-{}", feed.source, feed.instance);
        let builder = std::thread::Builder::new().name(name);
        let spawned = if feed.source == TERMINAL.source {
            let (screen, spawn) = self.shell(feed).ok_or("no terminal tab holds this shell")?;
            builder.spawn(move || pty::serve(&screen, &spawn, out, rx).ok())
        } else if feed.source == WEB.source {
            let screen = self.page(feed).ok_or("no pane shows this page")?;
            let chrome = Chrome::installed();
            let launch = move |url: &str, size, scale| chrome.launch(url, size, scale);
            // The frame is decoded here, on the source's thread, into the pane's own picture.
            let laid = screen.clone();
            let show = move |png: Vec<u8>, points| {
                let shown = screen.push_page(&png, points);
                shown.map_err(|why| why.to_string())
            };
            builder.spawn(move || browser::serve(launch, show, || laid.glass(), out, rx).ok())
        } else {
            let def = registry::find(feed).ok_or("no source fills this feed")?;
            builder.spawn(move || (def.run)(out, rx).ok())
        };
        let thread = spawned.map_err(|error| error.to_string())?;
        Ok((tx, thread))
    }

    /// The screen a page is drawn to: the web pane's for the first page of the browser
    /// source, the report pane's for its second. The first pane of the kind has the page.
    fn page(&self, feed: FeedId) -> Option<yd_ui::screen::surface::Screen> {
        let hub = self.hub.upgrade()?;
        let hub = hub.try_borrow().ok()?;
        yd_panes::live_page::screen_of(&hub, feed)
    }

    /// The screen a terminal tab draws and how to start its shell: a terminal ask names
    /// only its feed instance, so the tab is found among the terminal panes' state.
    pub fn shell(&self, feed: FeedId) -> Option<(Screen, Spawn)> {
        let shared = self.hub.upgrade()?;
        if let Ok(mut hub) = shared.try_borrow_mut() {
            yd_ui::term::view::state::hand_off(&mut hub, feed);
        }
        let (pane, screen, cwd, project, args) = {
            let hub = shared.try_borrow().ok()?;
            let panes = hub.model.grid.panes.iter();
            let terminals = panes.filter(|pane| pane.kind == PaneKind::Terminal);
            let ids = terminals
                .map(|pane| pane.id)
                .chain([yd_ui::pane::SCENE_PANE]);
            ids.into_iter().find_map(|pane| {
                let shell = hub.panes.get::<Shells>(Some(pane))?.shell(feed)?;
                let surface = &shell.surface;
                let screen = Screen {
                    parser: surface.parser.clone(),
                    lines: surface.lines.clone(),
                };
                let cwd = match shell.cwd.as_str() {
                    "" => folder::of_pane(&hub, pane),
                    cwd => Some(cwd.to_owned()),
                };
                let project = yd_ui::shown::of_pane(&hub, pane).map(|t| t.cwd.clone());
                let args = shell.args.iter().map(Into::into).collect();
                Some((pane, screen, cwd.unwrap_or_default(), project, args))
            })?
        };
        let cwd = folder::start_in(&screen, cwd, project);
        // The tab keeps where its shell started: a thread that works elsewhere hangs it up.
        if let Ok(mut hub) = shared.try_borrow_mut()
            && let Some(shell) = hub
                .panes
                .get_mut::<Shells>(Some(pane))
                .and_then(|shells| shells.shell_mut(feed))
        {
            shell.cwd.clone_from(&cwd);
        }
        let spawn = Spawn::installed(PathBuf::from(cwd));
        Some((screen, Spawn { args, ..spawn }))
    }
}

/// The app's own log, the file the Logs pane tails; none when the Mac names no home.
pub fn app_log() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some(yd_sources::logs::places(&[], &home).app)
}

/// Says a panic in one line on stderr and at the end of `log`, then runs the default hook.
pub fn on_panic(log: Option<PathBuf>) {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let at = info.location().map(ToString::to_string).unwrap_or_default();
        let said = info
            .payload_as_str()
            .unwrap_or("no message")
            .replace('\n', " ");
        // Incident: std::thread::current panics once a thread's storage is gone, and a panic in
        // the hook aborts, so the thread is named only by the default hook that runs after.
        let line = format!("{APP}: panicked at {at}: {said}");
        let _ = writeln!(std::io::stderr(), "{line}");
        if let Some(log) = &log {
            let _ = log.parent().map(std::fs::create_dir_all);
            let file = std::fs::File::options().create(true).append(true).open(log);
            let _ = file.and_then(|mut file| writeln!(file, "{line}"));
        }
        default(info);
    }));
}

#[cfg(test)]
mod tests {
    use std::error::Error;
    use std::time::Instant;

    use super::*;
    use yd_core::feed::{FILES, REPORT};

    #[test]
    fn the_socket_is_the_flag_else_the_setting_else_the_daemons() {
        let home = Path::new("/Users/someone");
        let flag = [
            "--scene".to_owned(),
            "x".to_owned(),
            "--socket".to_owned(),
            "/t/y.sock".to_owned(),
        ];
        assert_eq!(
            socket(&flag, Some("/s.sock"), home),
            PathBuf::from("/t/y.sock")
        );
        assert_eq!(socket(&[], Some("/s.sock"), home), PathBuf::from("/s.sock"));
        assert_eq!(socket(&[], None, home), home.join(".yi/daemon.sock"));
    }

    #[test]
    fn a_folder_ask_starts_the_files_source_and_its_rows_arrive() -> Result<(), Box<dyn Error>> {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/shell");
        let win = crate::root::init();
        let (sender, inbox) = inbox(|| {});
        let clock: Clock = std::sync::Arc::new(|| Millis(0));
        let mut running = Running::new(Rc::downgrade(&win.hub), sender, clock);
        running.carry(Effect::Source(FILES, SourceCmd::Root(folder)));
        assert!(
            running.sources.contains_key(&FILES),
            "started on its first ask"
        );
        let mut hub = win.hub.try_borrow_mut().map_err(|_| "hub")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            inbox.drain(&mut hub.model);
            let table = hub.model.tables.get(FILES);
            let rows = table.map_or(0, yd_core::row::Rows::len);
            if rows > 0 {
                break;
            }
            if Instant::now() > deadline {
                return Err("the files source sent no rows".into());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    /// No address is asked for, so no browser starts: the source waits for one.
    #[test]
    fn a_page_ask_starts_the_browser_source_drawing_to_the_panes_own_screen()
    -> Result<(), Box<dyn Error>> {
        use yd_panes::{report, web};
        use yd_ui::pane::SCENE_PANE;

        let win = crate::root::init();
        let (sender, _inbox) = inbox(|| {});
        let clock: Clock = std::sync::Arc::new(|| Millis(0));
        let mut running = Running::new(Rc::downgrade(&win.hub), sender, clock);
        assert!(
            running.page(WEB).is_none(),
            "a page with no pane to draw it"
        );
        {
            let mut hub = win.hub.try_borrow_mut().map_err(|_| "hub")?;
            hub.panes.get_mut::<web::pane::State>(Some(SCENE_PANE));
            hub.panes.get_mut::<report::pane::State>(Some(SCENE_PANE));
        }
        let page = running.page(WEB).ok_or("no screen for the web page")?;
        page.push(2, 1, vec![255; 8])?;
        let report = running.page(REPORT).ok_or("no screen for the report")?;
        report.push(1, 3, vec![255; 12])?;
        let sizes = {
            let hub = win.hub.try_borrow().map_err(|_| "hub")?;
            let web = hub.panes.get::<web::pane::State>(Some(SCENE_PANE));
            let report = hub.panes.get::<report::pane::State>(Some(SCENE_PANE));
            (
                web.and_then(|state| state.screen.size()),
                report.and_then(|state| state.screen.size()),
            )
        };
        assert_eq!(
            sizes,
            (Some((2, 1)), Some((1, 3))),
            "each pane's own picture"
        );
        assert!(running.page(TERMINAL).is_none(), "a feed that is no page");
        let size = SourceCmd::Resize {
            cols: 400,
            rows: 300,
        };
        running.carry(Effect::Source(WEB, size));
        assert!(
            running.sources.contains_key(&WEB),
            "started on its first ask"
        );
        assert_eq!(running.pending.len(), 0, "{:?}", running.pending);
        Ok(())
    }

    #[test]
    fn a_window_effect_opens_the_window_the_grid_made() -> Result<(), Box<dyn Error>> {
        use crate::windows::hub::{Launch, Registry, specs};
        use yd_core::grid::step::GridMsg;
        use yd_core::ids::{PaneId, WindowId};

        let shared = crate::root::init().hub;
        let launch = Launch {
            headless: true,
            places: crate::windows::places::Places::memory(),
        };
        let _specs = specs(&shared, &[], launch);
        let (sender, _inbox) = inbox(|| {});
        let clock: Clock = std::sync::Arc::new(|| Millis(0));
        let mut running = Running::new(Rc::downgrade(&shared), sender, clock);
        let leave = Msg::Grid(GridMsg::Leave(PaneId(4)));
        let effects = yd_core::msg::step(&mut shared.try_borrow_mut()?.model, leave);
        assert!(matches!(effects.as_slice(), [Effect::Window(_)]));
        effects.into_iter().for_each(|effect| running.carry(effect));
        let hub = shared.try_borrow()?;
        let registry = hub.panes.get::<Registry>(None).ok_or("no registry")?;
        assert!(
            registry.shows(WindowId(1)),
            "the sink reached the window layer"
        );
        Ok(())
    }

    /// Dies with a quit that leaves before a source has stopped its child, or one that
    /// waits on a source that never ends.
    #[test]
    fn quitting_waits_for_sources_up_to_the_grace() -> Result<(), Box<dyn Error>> {
        let (done, heard) = std::sync::mpsc::channel();
        let quick = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            done.send(()).ok()
        });
        let stuck = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(3));
            Some(())
        });
        let asked = Instant::now();
        let left = join_within(vec![quick, stuck], Duration::from_millis(600));
        assert!(
            asked.elapsed() < Duration::from_secs(2),
            "quit waited past the grace"
        );
        assert_eq!(left, 1, "the source that ended was waited for");
        assert!(
            heard.try_recv().is_ok(),
            "the quick source finished before quit returned"
        );
        Ok(())
    }

    /// Dies with a quit that leaves a browser or a shell behind, its thread waiting for room.
    #[test]
    fn a_source_with_more_to_say_than_the_inbox_holds_still_ends_at_quit()
    -> Result<(), Box<dyn Error>> {
        let mut win = crate::root::init();
        let (sender, inbox) = inbox(|| {});
        let clock: Clock = std::sync::Arc::new(|| Millis(0));
        let mut running = Running::new(Rc::downgrade(&win.hub), sender.clone(), clock);
        let (done, ended) = std::sync::mpsc::channel();
        let feed = sender.feed(FILES);
        running.threads.push(std::thread::spawn(move || {
            for _ in 0..yd_core::inbox::BOUND * 3 {
                feed.send(FeedEvent::Status(FeedStatus::Live)).ok();
            }
            done.send(()).ok()
        }));
        {
            let mut hub = win.hub.try_borrow_mut()?;
            hub.set_inbox(inbox);
            let started = hub.panes.get_mut::<Started>(None).ok_or("no slot")?;
            started.0 = Some(Rc::new(RefCell::new(running)));
        }
        quit(&mut win);
        ended.try_recv()?;
        Ok(())
    }

    /// Dies with an app that holds a daemon up for ever, or one that lets go of running work.
    #[test]
    fn the_connection_rests_ten_minutes_after_the_last_look_and_is_back_on_the_next()
    -> Result<(), Box<dyn Error>> {
        let win = crate::root::init();
        let (sender, _inbox) = inbox(|| {});
        let clock: Clock = std::sync::Arc::new(|| Millis(0));
        let mut run = Running::new(Rc::downgrade(&win.hub), sender.clone(), clock.clone());
        let config = Config {
            link: Box::new(UnixLink::new(PathBuf::from("/nowhere/daemon.sock"), None)),
            poll: None,
            client: APP,
        };
        run.client = Some(Client::spawn(config, sender, clock)?);
        run.rest(true, Millis(1));
        run.rest(true, LEFT);
        assert!(!run.idle.1, "let go before ten minutes");
        run.rest(false, LEFT);
        run.rest(true, Millis(LEFT.0 + 1));
        run.rest(true, Millis(LEFT.0 * 2));
        assert!(!run.idle.1, "work in between starts the wait again");
        run.rest(true, Millis(LEFT.0 * 2 + 1));
        assert!(run.idle.1, "still connected after ten minutes");
        run.rest(false, Millis(LEFT.0 * 3));
        assert!(!run.idle.1, "a window in sight takes it up again");
        // The app lists its threads every five seconds for as long as it is connected.
        let list = || {
            Effect::Wire(yd_core::wire::request::Request::call(
                1,
                "session/list",
                serde_json::json!({}),
            ))
        };
        for at in (0..=LEFT.0).step_by(5_000) {
            run.carry(list());
            run.rest(true, Millis(LEFT.0 * 4 + at));
        }
        assert!(run.idle.1, "its own poll kept it connected");
        run.carry(list());
        assert!(!run.idle.1, "a request takes it up again");
        Ok(())
    }

    /// Dies with words typed while no server is there gone at ⌘Q with nothing said, or an app
    /// that never quits.
    #[test]
    fn a_quit_waits_once_for_words_that_are_kept_nowhere() -> Result<(), Box<dyn Error>> {
        use crate::root::may_quit;
        use rune::{QuitResponse, Tx};
        use yd_core::ids::ThreadId;
        use yd_core::msg::step;
        use yd_core::reduce::drafts::stand_in::Host;
        use yd_core::reduce::drafts::{DraftAct, DraftId, DraftMsg};
        use yd_core::reduce::state::Link;

        let mut win = crate::root::init();
        let id = DraftId {
            thread: ThreadId::new("s"),
            path: "/repo/limit.rs".to_owned(),
        };
        let act = |act| Msg::Draft(DraftMsg::Act(id.clone(), act));
        {
            let mut hub = win.hub.try_borrow_mut()?;
            hub.model.wire.link = Link::Up {
                server: "1".to_owned(),
                since: Millis(1),
                latency: None,
            };
            let _asks_go_with_the_clock = step(&mut hub.model, act(DraftAct::Open));
            let asked = step(&mut hub.model, Msg::Draft(DraftMsg::Now(Millis(1))));
            Host::on(&id, "limit.rs", "fn limit() {}\n").answer(&mut hub.model, asked);
        }
        let tx = &mut Tx::default();
        assert_eq!(may_quit(&mut win, tx), QuitResponse::Quit);
        win.hub.try_borrow_mut()?.model.wire.link = Link::Starting;
        for words in ["fn mine() {}\n", "fn mine_again() {}\n"] {
            dispatch(&mut win, act(DraftAct::Type(words.to_owned())));
            assert_eq!(may_quit(&mut win, tx), QuitResponse::Defer, "{words}");
        }
        assert_eq!(may_quit(&mut win, tx), QuitResponse::Quit);
        Ok(())
    }

    #[test]
    fn quitting_writes_a_cancelled_answer_for_the_ask_that_waits() -> Result<(), Box<dyn Error>> {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixListener;

        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/in5");
        std::fs::create_dir_all(&dir)?;
        let socket = dir.join(format!("quit-{}.sock", std::process::id()));
        if socket.exists() {
            std::fs::remove_file(&socket)?;
        }
        let listener = UnixListener::bind(&socket)?;
        let (report, heard) = std::sync::mpsc::channel();
        std::thread::Builder::new().spawn(move || {
            let serve = || -> Option<bool> {
                let (stream, _) = listener.accept().ok()?;
                let mut writer = stream.try_clone().ok()?;
                let mut lines = BufReader::new(stream).lines();
                let hello = lines.next()?.ok()?;
                let id = hello.split("\"id\":").nth(1)?.split([',', '}']).next()?;
                let agent = r#"{"protocolVersion":2,"agentInfo":{"name":"yi","version":"0"}}"#;
                writeln!(writer, r#"{{"jsonrpc":"2.0","id":{id},"result":{agent}}}"#).ok()?;
                let heard = lines.map_while(Result::ok).any(|l| l.contains("cancelled"));
                Some(heard)
            };
            report.send(serve()).ok();
        })?;

        let mut win = crate::root::init();
        let (sender, _inbox) = inbox(|| {});
        let clock: Clock = std::sync::Arc::new(|| Millis(0));
        let mut running = Running::new(Rc::downgrade(&win.hub), sender.clone(), clock.clone());
        let config = Config {
            link: Box::new(UnixLink::new(socket.clone(), None)),
            poll: None,
            client: APP,
        };
        running.client = Some(Client::spawn(config, sender, clock)?);
        let running = Rc::new(RefCell::new(running));
        {
            let mut hub = win.hub.try_borrow_mut()?;
            let whole = crate::shell::view::SCENES.iter();
            let scene = whole.clone().find(|scene| scene.name == "shell/everything");
            (scene.ok_or("no scene")?.setup)(&mut hub);
            assert!(!hub.model.wire.asks.is_empty(), "an approval waits");
            let sink = Rc::clone(&running);
            hub.set_sink(move |effect| sink.borrow_mut().carry(effect));
            hub.panes.get_mut::<Started>(None).ok_or("no slot")?.0 = Some(running);
        }
        quit(&mut win);
        let cancelled = heard.recv_timeout(Duration::from_secs(10))?;
        std::fs::remove_file(&socket)?;
        assert_eq!(cancelled, Some(true), "the server heard it cancelled");
        Ok(())
    }

    #[test]
    fn a_run_that_is_not_the_native_app_and_names_no_socket_connects_nowhere() {
        let mut win = crate::root::init();
        let app = crate::root::app().handle();
        start(&mut win, app, false);
        assert!(running(&win).is_none(), "no client, no sink, no daemon");
    }

    #[test]
    fn a_request_with_no_client_comes_back_unsent() {
        let win = crate::root::init();
        let (sender, _inbox) = inbox(|| {});
        let clock: Clock = std::sync::Arc::new(|| Millis(7));
        let mut running = Running::new(Rc::downgrade(&win.hub), sender, clock);
        let thread = yd_core::ids::ThreadId::new("t1");
        let params = yd_core::wire::request::of_thread(&thread);
        let request = yd_core::wire::request::Request::call(3, "session/load", params);
        running.carry(Effect::Wire(request));
        let unsent = matches!(
            running.pending.as_slice(),
            [Msg::Wire(WireEvent::Unsent { at: Millis(7), .. })]
        );
        assert!(unsent, "the model hears it never left");
    }
}
