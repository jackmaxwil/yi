//! Joining a host: the inbox, the wire client over a link, and the sink that carries effects.

pub mod far;

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::{Duration, Instant};

use rune::credentials::Credentials;
use rune::{Tx, Waker};
use yd_core::feed::{
    CHANGES, FILES, FOLDERS, FeedEvent, FeedStatus, HOSTS, SourceCmd, TERMINAL, WEB,
};
use yd_core::ids::{FeedId, Millis, ThreadId};
use yd_core::inbox::{Sender, inbox};
use yd_core::msg::{Effect, Msg};
use yd_core::pane::PaneKind;
use yd_core::reduce::state::Link as State;
use yd_core::reduce::threads::Run;
use yd_core::wire::client::{Asker, Client, Clock, Config, Link, UnixLink};
use yd_core::wire::event::{Down, WireEvent};
use yd_panes::live_page;
use yd_panes::settings::pane::{bind, file};
use yd_sources::pty::Screen;
use yd_ui::grid_view::view::narrow::{self, Screen as Seen};
use yd_ui::shown::{self, Resting};
use yd_ui::term::view::state::Shells;
use yd_ui::win::{Hub, Win, dispatch, hand_over};

use crate::root::MAIN;
use crate::{cache, hosts};

/// The flag that names the host's socket, as Desktop spells it.
pub const SOCKET_FLAG: &str = "--socket";
/// The name `initialize` gives the server.
pub const CLIENT: &str = "yi-phone";
/// The phone's plugin folder, in the folder of its settings.
pub(crate) const PANES: &str = "panes";
/// What a pane is told when its feed is one only the host can fill.
pub const FAR: &str = yd_ui::states::status::UNSENT;
const POLL: Duration = Duration::from_secs(5);
/// Asks a far source holds before one more is refused, as Desktop's sources do.
const ASKS: usize = 256;

/// The client and what the sink could not step itself.
pub struct Running {
    client: Option<Client>,
    pending: Vec<Msg>,
    clock: Clock,
    /// The client's way to call the host outside the model, and the waker that redraws the window.
    asker: Option<(Asker, Waker)>,
    /// Feeds already told they have no source here, so each is told once.
    refused: HashSet<FeedId>,
    /// The host the far sources call: the daemon at the other end of the link.
    host: Option<far::Host>,
    /// The far sources, by feed, each started on its first ask.
    sources: HashMap<FeedId, SyncSender<SourceCmd>>,
    inbox: Sender,
    hub: Weak<RefCell<Hub>>,
    /// The last writing tool end the far feeds were read for, as [`yd_core::reduce::turns::ToolCall::order`] counts:
    /// one that ends later reads them again, whatever clock stamped it.
    read_at: u64,
    /// When the link last came up, and whether it fell since: its coming back reads the far
    /// feeds again, while its first coming up finds no source to read.
    up: (Option<Millis>, bool),
    /// The watched feeds a window showed a pane of at the last settle, as their sources were told.
    shown: BTreeSet<FeedId>,
    resting: Resting,
    /// Whether the window was in sight when it last ran.
    seen: bool,
}

/// Where the hub keeps the running app, so the sink and the poll share it.
#[derive(Default)]
pub struct Started(Option<Rc<RefCell<Running>>>);

/// The socket to join: the one `--socket <path>` names, else the daemon's own under `home`.
pub fn socket(args: &[String], home: Option<PathBuf>) -> Option<PathBuf> {
    let flag = args
        .iter()
        .position(|arg| arg == SOCKET_FLAG)
        .and_then(|at| args.get(at.saturating_add(1)));
    flag.map(PathBuf::from)
        .or_else(|| home.map(|home| home.join(".yi/daemon.sock")))
}

/// The app's start: joins the Mac's own daemon when run in a simulator, whose apps are Mac
/// processes told the Mac's home, or the socket it was told. A scene is told neither.
pub fn setup(win: &mut Win, wake: Waker) {
    keep_settings(win);
    let home = std::env::var_os("SIMULATOR_HOST_HOME").map(PathBuf::from);
    if let Some(socket) = socket(rune::extra_args(), home) {
        // An iPhone app starts no process: a host with no daemon running says so.
        let link: Box<dyn Link> = Box::new(UnixLink::new(socket, None));
        let link = match folder() {
            Some(dir) => cache::keep(win, dir, link, yd_sources::server::clock()),
            None => link,
        };
        connect(win, link, Arc::clone(&wake));
    }
    // The list and the key live where the system keeps an app's own files, and backs them up.
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let kept = home.join("Library/Application Support/yi-phone");
        hosts::begin(win, kept, folder(), Credentials::system(), wake);
    }
}

/// Whether the window is joined to a daemon, this machine's or a host's.
pub fn running(win: &Win) -> bool {
    let hub = win.hub.try_borrow().ok();
    let started = hub.as_ref().and_then(|hub| hub.panes.get::<Started>(None));
    started.is_some_and(|started| started.0.is_some())
}

/// Keeps the saved projects and the theme in a file of the app's own, so a folder used once is
/// offered again.
fn keep_settings(win: &Win) {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    keep_settings_at(
        win,
        &PathBuf::from(home).join("Library/Application Support/yi-phone"),
    );
}

/// The settings folder the phone reads and writes: `dir` holds the saved record and `panes/`.
pub(crate) fn keep_settings_at(win: &Win, dir: &std::path::Path) {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    if std::fs::create_dir_all(dir).is_ok() {
        file::restore(&mut hub, file::Disk::in_folder(dir));
    }
    // The theme the phone's Settings last picked, as Desktop's start puts its own in use.
    bind::theme(&mut hub);
    // The phone's own plugins, run here as Desktop runs its own from its settings' folder.
    yd_panes::script_pane::pane::open(&mut hub, dir.join(PANES));
    if let Some(library) = yd_panes::script_pane::pane::library(&mut hub) {
        library.writes_to = Some(far::plugins::WRITES_TO.to_owned());
    }
}

/// `App::on_memory_warning`: what was typed last goes to the host, then every thread no view
/// shows is let out of memory. Of a host out of reach this is the only copy, so that one stays.
pub(crate) fn lean(win: &mut Win, _: &mut Tx) -> bool {
    hand_over(win, hosts::GRACE);
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && !hub.model.wire.offline()
    {
        hub.model.wire.slim(yd_sources::server::clock()());
    }
    false
}

/// Where the saved view lives: the app's own caches, which the system may empty.
fn folder() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join("Library/Caches/yi-phone"))
}

/// Wires the window to a host over `link`; `wake` is called from the client's threads.
pub fn connect(win: &mut Win, link: Box<dyn Link>, wake: Waker) {
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    let woken = Arc::clone(&wake);
    let (sender, inbox) = inbox(move || woken());
    hub.set_inbox(inbox);
    let far = link.far();
    hub.model.wire.far.clone_from(&far);
    // A phone runs no daemon of its own: even its Mac's folders are another machine's.
    hub.model.wire.host = Some(far.clone().unwrap_or_else(|| "this Mac".to_owned()));
    // Hosts lists the computers this phone is paired with, which the phone itself knows.
    let served = far::SERVED
        .iter()
        .map(|(kind, _)| *kind)
        .chain(PaneKind::WIRED);
    // Plugins and Script run the phone's own plugins; Plugin kit has Yi build one for it.
    let own = [
        PaneKind::Hosts,
        PaneKind::Plugins,
        PaneKind::Script,
        PaneKind::PluginKit,
    ];
    hub.model.wire.served = Some(served.chain(own).collect());
    let clock: Clock = yd_sources::server::clock();
    let mut run = Running {
        client: None,
        pending: Vec::new(),
        clock: clock.clone(),
        asker: None,
        refused: HashSet::new(),
        host: None,
        sources: HashMap::new(),
        inbox: sender.clone(),
        hub: Rc::downgrade(&win.hub),
        read_at: 0,
        up: (None, false),
        shown: BTreeSet::new(),
        resting: Resting::default(),
        seen: true,
    };
    let config = Config {
        link,
        poll: Some(POLL),
        client: CLIENT,
    };
    match Client::spawn(config, sender, clock) {
        Ok(client) => {
            run.asker = Some((client.asker(), wake));
            // The Mac's own daemon serves a phone's files as a far host does: the simulator's.
            let name = far.unwrap_or_else(|| "this Mac".to_owned());
            run.host = Some(far::Host::new(client.asker(), name));
            run.client = Some(client);
        }
        Err(error) => {
            let at = (run.clock)();
            let why = Down::StartFailed(error.to_string());
            run.pending.push(Msg::Wire(WireEvent::Down { at, why }));
        }
    }
    let running = Rc::new(RefCell::new(run));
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

/// The joined host's calls outside the model, and the waker to redraw when one is answered.
pub fn asker(win: &Win) -> Option<(Asker, Waker)> {
    let hub = win.hub.try_borrow().ok()?;
    let started = hub.panes.get::<Started>(None)?.0.as_ref()?;
    let run = started.try_borrow().ok()?;
    run.asker.clone()
}

/// Says `method` to the joined host and lets its link go once it answered, or had `patience` to:
/// the last word of a phone that forgets it.
pub fn last_word(win: &Win, method: &'static str, patience: Duration) {
    let Some((asker, _)) = asker(win) else { return };
    let running = win.hub.try_borrow().ok();
    let running = running.and_then(|hub| hub.panes.get::<Started>(None)?.0.clone());
    let client = running.and_then(|run| run.try_borrow_mut().ok()?.client.take());
    let Some(client) = client else { return };
    let waits = move || {
        if let Ok(pending) = asker.send(method, serde_json::json!({})) {
            pending.wait(Instant::now() + patience).ok();
        }
        drop(client);
    };
    std::thread::Builder::new()
        .name("farewell".to_owned())
        .spawn(waits)
        .ok();
}

/// Steps what the sink could not step itself, and reads the far feeds again when the window
/// shows another session or the shown one's turn ends; true when there was anything to step.
pub fn settle(win: &mut Win) -> bool {
    live_page::watch(win);
    let (running, (open, seen)) = match win.hub.try_borrow() {
        Ok(hub) => {
            // All's tiles speak for every one of them, so All reads them as their panes do.
            let all = narrow::of(&hub, win.window).is_some_and(|one| one.screen == Seen::All)
                && shown::seen(&hub, win.window);
            let open = far::WATCHED.iter();
            let open = open.filter(|(_, kind)| all || shown::sees(&hub, *kind));
            let open = open.map(|(feed, _)| *feed).collect::<BTreeSet<_>>();
            let running = hub.panes.get::<Started>(None).and_then(|s| s.0.clone());
            (running, (open, shown::seen(&hub, win.window)))
        }
        Err(_) => (None, (BTreeSet::new(), false)),
    };
    let from = crate::hosts::joined_key(win).map(|key| key.hex());
    if let Some(run) = &running
        && let Ok(mut run) = run.try_borrow_mut()
    {
        // Back in front, the wait of a minute between two tries is over at once.
        if seen
            && !std::mem::replace(&mut run.seen, seen)
            && let Some(client) = &run.client
        {
            client.wake();
        }
        run.seen = seen;
        run.follow(from);
        run.watch(open);
    }
    let pending = running
        .and_then(|run| Some(std::mem::take(&mut run.try_borrow_mut().ok()?.pending)))
        .unwrap_or_default();
    let any = !pending.is_empty();
    pending.into_iter().for_each(|msg| dispatch(win, msg));
    any
}

impl Running {
    /// The sink: a request to the client; a source's ask to its far source when the host fills
    /// the feed, else refused once, since the phone fills none itself. Windows and notices drop.
    fn carry(&mut self, effect: Effect) {
        match effect {
            Effect::Wire(request) => {
                let id = request.id.clone();
                let sent = self.client.as_ref().map(|client| client.send(request));
                if let (Some(id), Some(Err(_)) | None) = (id, sent) {
                    let at = (self.clock)();
                    self.pending.push(Msg::Wire(WireEvent::Unsent { at, id }));
                }
            }
            // The phone fills Hosts from its own list of paired hosts: no source is asked.
            Effect::Source(HOSTS, _) => {}
            Effect::Source(feed, ask) => {
                if let (Some(host), true) = (self.host.clone(), feed.source == TERMINAL.source) {
                    return self.shell(host, feed, ask);
                }
                if let (Some(host), Some(run)) = (self.host.clone(), far::source(feed)) {
                    return self.ask(host, feed, run, ask);
                }
                let asks = !matches!(ask, SourceCmd::Close | SourceCmd::Seen(_));
                if asks && self.refused.insert(feed) {
                    self.fail(feed, FAR.to_owned());
                }
            }
            Effect::Finished(notice) => crate::push::finished(&notice),
            Effect::Window(_) | Effect::Notify(_) => {}
        }
    }

    /// Hands `ask` to the far source of `feed`, starting it on its first ask. A new folder, but a
    /// browsed one, is the shown thread's, whose session the host is asked for files from then on.
    fn ask(&mut self, host: far::Host, feed: FeedId, run: far::Source, ask: SourceCmd) {
        if let (SourceCmd::Root(folder), false) = (&ask, feed == FOLDERS) {
            let (session, wrote) = self.shown();
            if host.aim(session) {
                self.read_at = wrote;
            }
            host.root(folder.clone());
        }
        if ask == SourceCmd::Close {
            self.sources.remove(&feed);
            return;
        }
        if self.resting.note(feed, &ask) && !self.sources.contains_key(&feed) {
            return;
        }
        if !self.sources.contains_key(&feed) {
            if feed.source == WEB.source {
                match self.page(feed) {
                    Some(screen) => host.show(feed, screen),
                    None => return self.fail(feed, "no pane shows this page".to_owned()),
                }
            }
            let (tx, rx) = sync_channel(ASKS);
            let out = self.inbox.feed(feed);
            let name = format!("yi-far-{}", feed.source);
            let spawned = std::thread::Builder::new().name(name);
            match spawned.spawn(move || run(&host, out, rx).ok()) {
                Ok(_) => {
                    if self.resting.has(feed) {
                        tx.try_send(SourceCmd::Seen(false)).ok();
                    }
                    self.sources.insert(feed, tx);
                }
                Err(why) => return self.fail(feed, why.to_string()),
            }
        }
        let sent = self.sources.get(&feed).map(|tx| tx.try_send(ask));
        if let Some(Err(_)) = sent {
            self.fail(feed, format!("{} is not keeping up", feed.source));
        }
    }

    /// The screen a page of the `web` family is drawn to, found as Desktop finds it.
    fn page(&self, feed: FeedId) -> Option<yd_ui::screen::surface::Screen> {
        let hub = self.hub.upgrade()?;
        let hub = hub.try_borrow().ok()?;
        yd_panes::live_page::screen_of(&hub, feed)
    }

    /// Hands `ask` to the far shell of a terminal tab, started on its first ask with the tab's
    /// own screen. A closed tab's `Close` is passed on, so its shell on the host is hung up.
    fn shell(&mut self, host: far::Host, feed: FeedId, ask: SourceCmd) {
        let close = ask == SourceCmd::Close;
        if !self.sources.contains_key(&feed) && !close {
            let Some(screen) = self.screen(feed) else {
                return self.fail(feed, "no terminal tab holds this shell".to_owned());
            };
            let (tx, rx) = sync_channel(ASKS);
            let (out, tab) = (self.inbox.feed(feed), feed.instance);
            let spawned = std::thread::Builder::new().name(format!("yi-far-terminal-{tab}"));
            match spawned.spawn(move || far::terminal(&host, tab, &screen, out, rx).ok()) {
                Ok(_) => drop(self.sources.insert(feed, tx)),
                Err(why) => return self.fail(feed, why.to_string()),
            }
        }
        let sent = self.sources.get(&feed).map(|tx| tx.try_send(ask));
        if let Some(Err(_)) = sent {
            self.fail(feed, "the terminal is not keeping up".to_owned());
        }
        if close {
            self.sources.remove(&feed);
        }
    }

    /// The screen the terminal tab of `feed` draws, found among the terminal panes' tabs.
    fn screen(&self, feed: FeedId) -> Option<Screen> {
        let hub = self.hub.upgrade()?;
        let hub = hub.try_borrow().ok()?;
        let panes = hub.model.grid.panes.iter();
        let terminals = panes.filter(|pane| pane.kind == PaneKind::Terminal);
        let ids = terminals
            .map(|pane| pane.id)
            .chain([yd_ui::pane::SCENE_PANE]);
        ids.into_iter().find_map(|pane| {
            let surface = &hub.panes.get::<Shells>(Some(pane))?.shell(feed)?.surface;
            Some(Screen {
                parser: surface.parser.clone(),
                lines: surface.lines.clone(),
            })
        })
    }

    /// The thread the window shows, none in New chat, whose folder has no session yet; and its
    /// last writing tool end.
    fn shown(&self) -> (Option<ThreadId>, u64) {
        let Some(hub) = self.hub.upgrade() else {
            return (None, 0);
        };
        let Ok(hub) = hub.try_borrow() else {
            return (None, 0);
        };
        let thread = shown::thread(&hub, MAIN).filter(|_| !shown::fresh(&hub, MAIN));
        (
            thread.map(|t| t.id.clone()),
            thread.map_or(0, |t| t.transcript.wrote),
        )
    }

    fn fail(&mut self, feed: FeedId, why: String) {
        let status = FeedEvent::Status(FeedStatus::Error(why));
        self.pending.push(Msg::Feed(feed, status));
    }

    /// Tells a watched feed's source when a window starts or stops showing a pane of it, so the
    /// host is read on a timer only while someone looks; the first `Seen(true)` starts the source.
    fn watch(&mut self, open: BTreeSet<FeedId>) {
        let Some(host) = self.host.clone() else {
            return;
        };
        for (feed, _) in far::WATCHED {
            let (was, now) = (self.shown.contains(&feed), open.contains(&feed));
            let Some(run) = far::source(feed) else {
                continue;
            };
            if was != now {
                self.ask(host.clone(), feed, run, SourceCmd::Seen(now));
            }
        }
        self.shown = open;
    }

    /// Reads the far feeds again after a writing turn, a link back up, or a session shown in the
    /// folder they read; a session in another folder waits for that folder, so it walks once.
    fn follow(&mut self, from: Option<String>) {
        let (Some(host), Some(hub)) = (self.host.clone(), self.hub.upgrade()) else {
            return;
        };
        let (session, here, wrote, up, last, plugins, fresh) = {
            let Ok(hub) = hub.try_borrow() else {
                return;
            };
            let library = hub
                .panes
                .get::<yd_panes::script_pane::pane::library::Library>(None);
            let plugins = library.and_then(|library| library.folder.clone());
            let thread = shown::thread(&hub, MAIN).filter(|_| !shown::fresh(&hub, MAIN));
            let root = host.folder();
            let root = root.as_deref();
            let here = thread.is_some_and(|t| {
                let folders = [shown::works_in(&hub, t), t.cwd.as_str()];
                folders.iter().any(|folder| Some(Path::new(folder)) == root)
            });
            let up = match hub.model.wire.link {
                State::Up { since, .. } => (Some(since), false),
                State::Down { .. } => (None, true),
                State::Starting => (None, false),
            };
            let id = thread.map(|thread| thread.id.clone());
            let idle = thread.filter(|thread| matches!(thread.state, Run::Idle { .. }));
            let fresh = thread
                .filter(|t| t.transcript.wrote > self.read_at)
                .map(|t| far::plugins::written(&t.transcript, self.read_at));
            (
                id,
                here,
                idle.map(|t| t.transcript.wrote),
                up,
                thread.map_or(0, |t| t.transcript.wrote),
                plugins,
                fresh.unwrap_or_default(),
            )
        };
        let (mut again, moved) = (false, host.aim(session));
        if moved {
            (self.read_at, again) = (last, here);
        }
        if let Some(wrote) = wrote.filter(|wrote| *wrote > self.read_at) {
            (self.read_at, again) = (wrote, true);
        }
        let back = match (self.up, up.0) {
            ((Some(was), _), Some(now)) => was != now,
            ((None, fell), Some(_)) => fell,
            (_, None) => false,
        };
        self.up = (up.0, (self.up.1 || up.1) && up.0.is_none());
        let watched = far::WATCHED.map(|(feed, _)| feed);
        if again && let Some(into) = plugins {
            let host = host.clone();
            let copying = std::thread::Builder::new().name("yi-far-plugins".to_owned());
            copying
                .spawn(move || far::plugins::copy(&host, &into, &fresh, from.as_deref()))
                .ok();
        }
        let files = [FILES, CHANGES].into_iter().filter(|_| again || back);
        let host_feeds = watched.into_iter().filter(|_| moved || again || back);
        for feed in files.chain(host_feeds) {
            if let Some(tx) = self.sources.get(&feed) {
                tx.try_send(SourceCmd::Refresh).ok();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_socket_is_the_flags_else_the_daemons_own_under_the_mac_home() {
        let args = |words: &[&str]| words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        let home = || Some(PathBuf::from("/Users/me"));
        assert_eq!(
            socket(&args(&[]), home()),
            Some(PathBuf::from("/Users/me/.yi/daemon.sock"))
        );
        assert_eq!(
            socket(&args(&["--socket", "/tmp/y.sock"]), home()),
            Some(PathBuf::from("/tmp/y.sock"))
        );
        assert_eq!(socket(&args(&[]), None), None, "a test joins nothing");
        assert_eq!(socket(&args(&["--socket"]), None), None);
    }
}
