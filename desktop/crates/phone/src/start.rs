//! Joining a host: the inbox, the wire client over a link, and the sink that carries effects.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use rune::Waker;
use yd_core::feed::{FeedEvent, FeedStatus, SourceCmd};
use yd_core::ids::FeedId;
use yd_core::inbox::inbox;
use yd_core::msg::{Effect, Msg};
use yd_core::wire::client::{Client, Clock, Config, Link, UnixLink};
use yd_core::wire::event::{Down, WireEvent};
use yd_panes::settings::pane::file;
use yd_ui::win::{Win, dispatch};

use crate::cache;

/// The flag that names the host's socket, as Desktop spells it.
pub const SOCKET_FLAG: &str = "--socket";
/// The name `initialize` gives the server.
pub const CLIENT: &str = "yi-phone";
/// What a pane is told when its feed is one only the host can fill.
pub const FAR: &str = "This needs the host to send it.";
const POLL: Duration = Duration::from_secs(5);

/// The client and what the sink could not step itself.
pub struct Running {
    client: Option<Client>,
    pending: Vec<Msg>,
    clock: Clock,
    /// Feeds already told they have no source here, so each is told once.
    refused: HashSet<FeedId>,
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
/// processes told the Mac's home, or the socket it was told. A test or a scene is told neither.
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
        connect(win, link, wake);
    }
}

/// Keeps the saved projects in a file of the app's own, so a folder used once is offered again.
fn keep_settings(win: &Win) {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let dir = PathBuf::from(home).join("Library/Application Support/yi-phone");
    let Ok(mut hub) = win.hub.try_borrow_mut() else {
        return;
    };
    if std::fs::create_dir_all(&dir).is_ok() {
        file::restore(&mut hub, file::Disk::at(dir.join("settings.json")));
    }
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
    let (sender, inbox) = inbox(move || wake());
    hub.set_inbox(inbox);
    hub.model.wire.far = link.far();
    let clock: Clock = yd_sources::server::clock();
    let mut run = Running {
        client: None,
        pending: Vec::new(),
        clock: clock.clone(),
        refused: HashSet::new(),
    };
    let config = Config {
        link,
        poll: Some(POLL),
        client: CLIENT,
    };
    match Client::spawn(config, sender, clock) {
        Ok(client) => run.client = Some(client),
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

/// Steps what the sink could not step itself; true when there was any.
pub fn settle(win: &mut Win) -> bool {
    let running = match win.hub.try_borrow() {
        Ok(hub) => hub.panes.get::<Started>(None).and_then(|s| s.0.clone()),
        Err(_) => None,
    };
    let pending = running
        .and_then(|run| Some(std::mem::take(&mut run.try_borrow_mut().ok()?.pending)))
        .unwrap_or_default();
    let any = !pending.is_empty();
    pending.into_iter().for_each(|msg| dispatch(win, msg));
    any
}

impl Running {
    /// The sink: a request to the client; a source's ask is refused once, since no feed is
    /// filled on the phone itself. Windows and notices are the Mac's.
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
            Effect::Source(feed, ask) => {
                if ask != SourceCmd::Close && self.refused.insert(feed) {
                    let status = FeedEvent::Status(FeedStatus::Error(FAR.to_owned()));
                    self.pending.push(Msg::Feed(feed, status));
                }
            }
            Effect::Window(_) | Effect::Notify(_) => {}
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
