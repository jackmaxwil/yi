//! The hosts this device is paired with: the list kept in the app's folder, the key pair kept
//! in the Keychain, the screens that add, pick and forget a host, and a square code's question.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rune::credentials::Credentials;
use rune::{Cursor, El, Key, KeyEvent, TextEdit, Tx, Waker, col, el, row, text, text_input};
use serde_json::{Value, json};
use yd_core::feed::{FeedEvent, HOSTS};
use yd_core::msg::Msg;
use yd_core::reduce::state;
use yd_core::row::{Dot, Row, Rows, Value as Cell};
use yd_core::wire::client::Link;
use yd_core::wire::event::Down;
use yd_ui::chrome::tabs::{MONITOR, PLUS};
use yd_ui::kit::button::{Button, button};
use yd_ui::kit::icons::glyph;
use yd_ui::kit::status;
use yd_ui::theme::look::{BODY, META, READ_GREETING, READ_SMALL, TITLE, colour};
use yd_ui::theme::scale::{HOVER_QUIET, PRESS, RADIUS_CARD, SOFT};
use yd_ui::win::{Field, Hub, Win, dispatch, hand_over};
use yi_types::pairing::{NoiseKey, PairHello, PairLink, PairingCode};

use crate::link::{self, KeySource, Keys, NoiseLink, Refusal};
use crate::start::far::plugins;
use crate::{cache, push, root, start};

#[cfg(test)]
mod tests;

/// The relay a host made from yi-host dials. Yi's daemon holds the same address; the public
/// name waits on its deployment, and moving to it changes that line and this one.
pub const RELAY: &str = "relay.example.invalid:7421";
/// Where the Keychain keeps this device's key pair.
pub const SERVICE: &str = "dev.yi.phone.channel-key";
const ACCOUNT: &str = "this device";
const FILE: &str = "hosts.json";
/// The list is a few hundred bytes a host; a file past this is not one this app wrote.
const FILE_MAX: u64 = 1 << 20;
pub const CODE: Field = (None, "phone.hosts.code");
pub const RELAY_FIELD: Field = (None, "phone.hosts.relay");
pub const NAME_FIELD: Field = (None, "phone.hosts.name");
/// When each host was last seen, beside the list: a host's row is the pairing's and is kept whole.
const SEEN: &str = "seen.json";
/// The smallest a finger hits reliably.
const HIT: f32 = 44.0;
/// How long a switch waits for the host to take the words typed last.
/// How long the app holds still for the host to answer for the words typed last.
pub(crate) const GRACE: Duration = Duration::from_secs(1);
const HELP: &str = "On the host, run `yi daemon pair` and point the Camera at the square, or run \
                    `yi daemon pair code` and type the code it shows.";

/// A paired host. Nothing here is secret: the key is the host's public one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    pub name: String,
    /// The name the host gave itself when it paired. `name` is the row's: a second host that
    /// called itself the same is renamed beside it, and a push names the host by this one.
    pub hello: String,
    pub key: NoiseKey,
    pub relay: String,
}

/// The hosts saved in `dir`; a file that is missing or is not the list is no hosts.
pub fn load(dir: &Path) -> Vec<Host> {
    let path = dir.join(FILE);
    let small = fs::metadata(&path).is_ok_and(|meta| meta.len() <= FILE_MAX);
    let text = small.then(|| fs::read_to_string(&path).ok()).flatten();
    let doc: Value = text
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let rows = doc["hosts"].as_array().into_iter().flatten();
    let host = |row: &Value| {
        let name = row["name"].as_str().filter(|name| !name.is_empty())?;
        Some(Host {
            name: name.to_owned(),
            hello: row["hello"].as_str().unwrap_or(name).to_owned(),
            key: NoiseKey::parse(row["key"].as_str()?).ok()?,
            relay: row["relay"].as_str()?.to_owned(),
        })
    };
    rows.filter_map(host).collect()
}

/// Writes the list whole: a crash leaves the old file or the new one, never half of one.
pub fn save(dir: &Path, hosts: &[Host]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let row = |host: &Host| json!({"name": host.name, "hello": host.hello, "key": host.key.hex(), "relay": host.relay});
    let rows: Vec<Value> = hosts.iter().map(row).collect();
    let staging = dir.join(".hosts.json.tmp");
    let mut file = File::create(&staging)?;
    file.write_all(json!({"version": 1, "hosts": rows}).to_string().as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&staging, dir.join(FILE))?;
    File::open(dir)?.sync_all()
}

/// This device's key pair from `store`, made and written the first time. Blocks, and the
/// Keychain may ask the person: call it on a worker thread.
pub fn keys(store: &Credentials) -> Result<Keys, String> {
    let failed = |error| format!("the Keychain: {error}");
    if let Some(found) = store.read(SERVICE).map_err(failed)? {
        let held = Keys::from_secret(found.secret());
        return held.ok_or_else(|| "the Keychain holds a key that is not one".to_owned());
    }
    let made = Keys::make()?;
    store
        .write(SERVICE, ACCOUNT, made.secret().as_slice())
        .map_err(failed)?;
    Ok(made)
}

/// [`keys`] read once and kept: a link asks at every attempt to connect, and two threads that
/// ask at the first run get one pair, not two.
pub fn source(store: Credentials) -> KeySource {
    let held = Mutex::new(None::<Keys>);
    Arc::new(move || {
        let mut held = held
            .lock()
            .map_err(|_| "the key was lost with the thread that read it".to_owned())?;
        if let Some(keys) = held.as_ref() {
            return Ok(keys.clone());
        }
        let read = keys(&store)?;
        *held = Some(read.clone());
        Ok(read)
    })
}

/// What this device tells a host of itself. The host pins a client under its name, so the
/// name carries the key's first digits: a second phone does not take the first one's place.
fn hello(keys: &Keys) -> PairHello {
    let short: String = keys.public.hex().chars().take(8).collect();
    PairHello {
        name: format!("phone-{short}"),
        os: std::env::consts::OS.to_owned(),
        arch: std::env::consts::ARCH.to_owned(),
        extra: Default::default(),
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    /// The threads, or a conversation.
    #[default]
    Off,
    List,
    Add,
    /// One host's details: rename, unpair, when it was last seen.
    Detail,
}

/// Where the list and the saved views live, the keys, and how a worker wakes the window.
struct Places {
    dir: PathBuf,
    cache: Option<PathBuf>,
    keys: KeySource,
    wake: Waker,
}

/// A pairing's answer to come, and the link it answers when a link started it.
type InFlight = (Receiver<Result<Host, String>>, Option<PairLink>);

/// The window's hosts, kept beside the hub: joining another host starts a new hub.
#[derive(Default)]
pub struct State {
    pub screen: Screen,
    pub hosts: Vec<Host>,
    /// The name of the host the window is joined to.
    pub joined: Option<String>,
    /// The last refusal, in the words of whoever refused.
    pub said: Option<String>,
    places: Option<Places>,
    pairing: Option<InFlight>,
    /// The joined link's standing refusal, if the host gave one.
    refused: Option<Refusal>,
    /// A square code's link, asked about over every other screen until a tap pairs or cancels.
    pub asked: Option<PairLink>,
    /// A host a link paired with, and the name the link gave it: kept only on a second tap,
    /// once the person has read the name the host itself sent.
    pub met: Option<(Host, String)>,
    /// The host whose details are open, by name.
    pub detail: Option<String>,
    /// The host pressed while words here were not kept yet, and the stamp of those words: pressed
    /// again, they are given up.
    leaving: Option<(String, u64)>,
    /// When each host's link last came up, in seconds of the Unix epoch, by key.
    pub seen: BTreeMap<String, u64>,
}

fn held(win: &Win) -> Option<&State> {
    win.local.get::<State>(None)
}

fn edit<T>(win: &mut Win, change: impl FnOnce(&mut State) -> T) -> Option<T> {
    win.local.get_mut::<State>(None).map(change)
}

/// Reads the list in `dir` and joins its first host; with none, opens on Add a host. A
/// window already joined to this machine's own daemon stays there until a host is picked.
pub fn begin(win: &mut Win, dir: PathBuf, cache: Option<PathBuf>, store: Credentials, wake: Waker) {
    let hosts = load(&dir);
    let first = hosts.first().cloned();
    let (keys, local) = (source(store), start::running(win));
    win.edits
        .entry(RELAY_FIELD)
        .or_insert_with(|| TextEdit::new(RELAY));
    let seen = fs::read_to_string(dir.join(SEEN)).ok();
    let seen = seen.and_then(|text| serde_json::from_str(&text).ok());
    edit(win, |state| {
        state.hosts = hosts;
        state.seen = seen.unwrap_or_default();
        state.places = Some(Places {
            dir,
            cache,
            keys,
            wake,
        });
        if first.is_none() && !local {
            state.screen = Screen::Add;
        }
    });
    if let (Some(host), false) = (first, local) {
        join(win, &host);
    }
}

/// Joins `host`. A window that was joined elsewhere starts over, so one host's threads are
/// never shown as another's.
fn join(win: &mut Win, host: &Host) {
    let places = held(win).and_then(|state| state.places.as_ref());
    let Some((cache, keys, wake)) =
        places.map(|at| (at.cache.clone(), Arc::clone(&at.keys), Arc::clone(&at.wake)))
    else {
        return;
    };
    if start::running(win) {
        empty(win, joined(win).as_ref() == Some(&host.name));
    }
    let link = NoiseLink::new(host.relay.clone(), host.name.clone(), host.key, keys);
    let refused = link.refusal();
    let link: Box<dyn Link> = Box::new(link);
    let link = match cache {
        Some(dir) => cache::keep(win, dir, link, yd_sources::server::clock()),
        None => link,
    };
    start::connect(win, link, wake);
    edit(win, |state| {
        state.joined = Some(host.name.clone());
        state.screen = Screen::Off;
        state.said = None;
        state.refused = Some(refused);
    });
}

/// Gives the window a hub of no host. Incident: words typed for one host stood in New chat of the
/// next, so what was typed in the panes goes too, unless it is the `same` host again.
fn empty(win: &mut Win, same: bool) {
    win.hub = root::init().hub;
    win.edits.retain(|(pane, _), _| same || pane.is_none());
    // Incident: the new hub was given no settings file, so a lock, a theme or a project set after
    // a switch was lost, and those set before it did not hold until the next start.
    if let Some(dir) = kept_in(win) {
        start::keep_settings_at(win, &dir);
    }
}

/// Where the app keeps the list and its settings.
fn kept_in(win: &Win) -> Option<PathBuf> {
    let places = held(win)?.places.as_ref()?;
    Some(places.dir.clone())
}

/// The key of the host the window is joined to.
pub(crate) fn joined_key(win: &Win) -> Option<NoiseKey> {
    let name = joined(win)?;
    let hosts = &held(win)?.hosts;
    hosts
        .iter()
        .find(|host| host.name == name)
        .map(|host| host.key)
}

/// The hosts this device is paired with.
pub(crate) fn paired(win: &Win) -> Vec<Host> {
    held(win)
        .map(|state| state.hosts.clone())
        .unwrap_or_default()
}

/// The name of the host the window is joined to.
pub(crate) fn joined(win: &Win) -> Option<String> {
    held(win).and_then(|state| state.joined.clone())
}

/// Puts `why` where a person reads a refusal: over the threads, on the Hosts screen.
pub(crate) fn refuse(win: &mut Win, why: String) {
    show(win, Screen::List);
    say(win, why);
}

/// Keeps `why` for the Hosts screen to show, without opening it.
pub(crate) fn say(win: &mut Win, why: String) {
    edit(win, |state| state.said = Some(why));
}

pub(crate) fn pick(win: &mut Win, name: &str) {
    let found = held(win).and_then(|state| state.hosts.iter().find(|host| host.name == name));
    if let Some(host) = found
        .cloned()
        .filter(|_| !stays(win, name, &format!("Pick {name}")))
    {
        join(win, &host);
    }
}

/// Whether the window stays on its host the first time `press` on `name` would leave it, and says
/// why: a new hub would take along words the host has not kept.
fn stays(win: &mut Win, name: &str, press: &str) -> bool {
    let owed = hand_over(win, GRACE);
    let asked = owed.as_ref().map(|(_, stamp)| (name.to_owned(), *stamp));
    let again = held(win).is_some_and(|state| state.leaving == asked);
    let owed = owed.filter(|_| !again);
    edit(win, |state| state.leaving = asked.filter(|_| !again));
    let Some((path, _)) = owed else {
        return false;
    };
    let file = path.rsplit('/').next().unwrap_or(&path);
    let from = joined(win).unwrap_or_else(|| "this host".to_owned());
    refuse(
        win,
        format!("What you typed in {file} is not kept on {from} yet. {press} again to lose it."),
    );
    true
}

/// Opens `name`'s details, its name ready to edit.
pub(crate) fn open(win: &mut Win, name: &str) {
    win.edits.insert(NAME_FIELD, TextEdit::new(name));
    edit(win, |state| {
        state.detail = Some(name.to_owned());
        state.screen = Screen::Detail;
        state.said = None;
    });
}

/// Names `from` as the name field says, kept on disk; a name another host has is refused.
fn rename(win: &mut Win, from: &str) {
    let to = win
        .edits
        .get(&NAME_FIELD)
        .map(|field| field.text.trim().to_owned());
    let Some(to) = to.filter(|to| !to.is_empty() && to != from) else {
        return;
    };
    edit(win, |state| {
        if state.hosts.iter().any(|host| host.name == to) {
            state.said = Some(format!("another host is already called {to}"));
            return;
        }
        for host in state.hosts.iter_mut().filter(|host| host.name == from) {
            host.name.clone_from(&to);
        }
        if state.joined.as_deref() == Some(from) {
            state.joined = Some(to.clone());
        }
        state.detail = Some(to.clone());
        let places = state.places.as_ref();
        if let Some(Err(error)) = places.map(|at| save(&at.dir, &state.hosts)) {
            state.said = Some(format!("the host list was not saved: {error}"));
        }
        // The saved view is kept under the name, so it moves with it.
        if let Some(cache) = places.and_then(|at| at.cache.as_ref()) {
            cache::rename(cache, from, &to);
        }
    });
}

/// Seconds of the Unix epoch, from the one wall clock the app's wire client is given.
fn now() -> u64 {
    yd_sources::server::clock()().0 / 1000
}

/// Notes when the joined paired host's link is up, written beside the list once a join.
fn saw(win: &mut Win) {
    let up = win
        .hub
        .try_borrow()
        .is_ok_and(|hub| matches!(hub.model.wire.link, state::Link::Up { .. }));
    edit(win, |state| {
        let joined = state.joined.as_deref();
        let host = state
            .hosts
            .iter()
            .find(|host| Some(host.name.as_str()) == joined);
        let Some(key) = host.map(|host| host.key.hex()).filter(|_| up) else {
            return;
        };
        let at = now();
        // ponytail: written at most once a minute; a link that flaps writes no more often.
        if state
            .seen
            .get(&key)
            .is_some_and(|was| at.saturating_sub(*was) < 60)
        {
            return;
        }
        state.seen.insert(key, at);
        if let (Some(at), Ok(text)) = (state.places.as_ref(), serde_json::to_string(&state.seen)) {
            fs::write(at.dir.join(SEEN), text).ok();
        }
    });
}

/// "now", "5 min ago", "3 h ago", "2 days ago" for a moment `secs` ago.
fn ago(at: u64) -> String {
    let millis = |secs: u64| yd_core::ids::Millis(secs.saturating_mul(1000));
    yd_panes::chat_doc::view::ago(millis(at), millis(now()))
}

/// Drops `name` from the list and its saved view; the host itself still holds this device's
/// key until `yi daemon unpair` there.
pub(crate) fn forget(win: &mut Win, name: &str) {
    if joined(win).as_deref() == Some(name) && stays(win, name, "Unpair") {
        return;
    }
    let key = held(win).and_then(|state| state.hosts.iter().find(|host| host.name == name));
    let key = key.map(|host| host.key);
    if let Some(key) = key {
        push::leave(win, &key);
        push::forgot(win, &key);
    }
    let left = edit(win, |state| {
        state.hosts.retain(|host| host.name != name);
        let was_joined = state.joined.as_deref() == Some(name);
        if was_joined {
            state.joined = None;
        }
        if state.hosts.is_empty() {
            state.screen = Screen::Add;
        }
        let places = state.places.as_ref();
        if let Some(Err(error)) = places.map(|at| save(&at.dir, &state.hosts)) {
            state.said = Some(format!("the host list was not saved: {error}"));
        }
        (was_joined, places.and_then(|at| at.cache.clone()))
    });
    let Some((was_joined, cache)) = left else {
        return;
    };
    if let Some(dir) = cache {
        cache::forget(&dir, name);
    }
    if let (Some(dir), Some(key)) = (kept_in(win), key) {
        plugins::forget(&dir.join(start::PANES), &key.hex());
    }
    if was_joined {
        empty(win, false);
    }
}

pub(crate) fn show(win: &mut Win, screen: Screen) {
    edit(win, |state| {
        state.screen = screen;
        state.said = None;
    });
}

/// A `yi://pair/…` link from the Camera reading a host's square code: it asks, and pairs only on
/// a tap. Invariant: every link into the app comes through here, the one call the lock wraps.
pub fn open_link(win: &mut Win, url: &str) {
    let link = PairLink::parse(url);
    edit(win, |state| match link {
        Ok(link) => (state.asked, state.said) = (Some(link), None),
        Err(error) => (state.screen, state.said) = (Screen::Add, Some(error.to_string())),
    });
}

/// Pairs with the code and relay typed.
fn submit(win: &mut Win) {
    let typed = |win: &Win, at: Field| win.edits.get(&at).map(|edit| edit.text.clone());
    let relay = typed(win, RELAY_FIELD)
        .unwrap_or_default()
        .trim()
        .to_owned();
    match PairingCode::parse(&typed(win, CODE).unwrap_or_default()) {
        Ok(code) => pair_under(win, relay, code, None),
        Err(error) => {
            edit(win, |state| state.said = Some(error.to_string()));
        }
    }
}

/// Pairs with the asked link's host, the one tap a square code needs.
fn confirm(win: &mut Win) {
    let asked = held(win).and_then(|state| state.asked.clone());
    if let Some(link) = asked {
        pair_under(win, link.relay.clone(), link.code.clone(), Some(link));
    }
}

/// Pairs under `code` at `relay` on a worker: the dial and the exchange block.
fn pair_under(win: &mut Win, relay: String, code: PairingCode, link: Option<PairLink>) {
    edit(win, |state| {
        let Some(places) = state.places.as_ref().filter(|_| state.pairing.is_none()) else {
            return;
        };
        let (keys, wake) = (Arc::clone(&places.keys), Arc::clone(&places.wake));
        let (done, pairing) = channel();
        let work = move || {
            let paired = keys().and_then(|keys| {
                let (them, key) = link::pair(&relay, &code, &keys, &hello(&keys))?;
                let (name, hello) = (them.name.clone(), them.name);
                Ok(Host {
                    name,
                    hello,
                    key,
                    relay,
                })
            });
            done.send(paired).ok();
            wake();
        };
        match std::thread::Builder::new()
            .name("pair".to_owned())
            .spawn(work)
        {
            Ok(_) => (state.pairing, state.said) = (Some((pairing, link)), None),
            Err(error) => state.said = Some(format!("pairing could not start: {error}")),
        }
    });
}

/// Adds a host just paired. Invariant: a name already pinned to another key is not taken over,
/// since the name picks the row and the saved view; the newcomer carries its key's digits.
fn admit(hosts: &mut Vec<Host>, mut host: Host) -> Host {
    let taken = |known: &Host| known.name == host.name && known.key != host.key;
    if hosts.iter().any(taken) {
        let short: String = host.key.hex().chars().take(8).collect();
        host.name = format!("{}-{short}", host.name);
    }
    hosts.retain(|known| known.key != host.key);
    hosts.push(host.clone());
    host
}

/// Lands a finished pairing: a typed code's host is saved and joined, a link's is held for a
/// second tap, or the refusal is kept to show. True when one landed.
pub fn poll(win: &mut Win) -> bool {
    let fed = feed(win);
    saw(win);
    let landed = edit(win, |state| {
        let done = match state.pairing.as_ref()?.0.try_recv() {
            Ok(done) => done,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("pairing stopped before it ended".to_owned()),
        };
        let link = state.pairing.take().and_then(|(_, link)| link);
        match (done, link) {
            (Ok(host), Some(link)) => {
                state.asked = state.asked.take().filter(|asked| *asked != link);
                state.met = Some((host, link.host));
            }
            (Ok(host), None) => return Some(Some(host)),
            (Err(why), _) => state.said = Some(why),
        }
        Some(None)
    });
    let Some(Some(landed)) = landed else {
        return fed;
    };
    if let Some(host) = landed {
        keep(win, host);
    }
    true
}

/// Saves `host` to the list and joins it.
fn keep(win: &mut Win, host: Host) {
    let host = edit(win, |state| {
        let host = admit(&mut state.hosts, host);
        if let Some(Err(error)) = state.places.as_ref().map(|at| save(&at.dir, &state.hosts)) {
            state.said = Some(format!("the host list was not saved: {error}"));
        }
        host
    });
    if let Some(host) = host {
        win.edits.remove(&CODE);
        // A host paired again is a new row: the token the old one was given is forgotten.
        push::forgot(win, &host.key);
        pick(win, &host.name);
    }
}

/// The dot a link's standing shows: up, still starting, or down.
fn dot(link: &state::Link) -> Dot {
    match link {
        state::Link::Up { .. } => Dot::Run,
        state::Link::Starting => Dot::Work,
        state::Link::Down { .. } => Dot::Fail,
    }
}

/// The Hosts panel's rows: the joined host first, with its link's standing, then every other
/// paired host. A phone's hosts are the computers it is paired with, not a Mac's box hosts.
pub fn rows(paired: &[Host], joined: Option<&str>, hub: &Hub) -> Vec<Row> {
    let dot = dot(&hub.model.wire.link);
    let row = |name: &str, place: String, address: &str, on: bool| {
        let (dot, said) = match on {
            true => (dot, format!("joined · {}", standing(hub))),
            false => (Dot::Stop, "paired".to_owned()),
        };
        let mut row = Row::new(format!("host:{name}"))
            .text("name", name)
            .cell("state", Cell::Dot(dot))
            .text("image", said)
            .text("address", address)
            .text("place", place);
        row.dim = !on;
        row
    };
    let through = |host: &Host| format!("through the relay at {}", host.relay);
    let mut out = Vec::new();
    if let Some(name) = joined.filter(|name| !paired.iter().any(|host| host.name == *name)) {
        out.push(row(name, "this Mac's own daemon".to_owned(), "", true));
    }
    let (on, off): (Vec<&Host>, Vec<&Host>) = paired
        .iter()
        .partition(|host| Some(host.name.as_str()) == joined);
    let listed = on
        .into_iter()
        .map(|host| row(&host.name, through(host), &host.relay, true));
    out.extend(listed);
    out.extend(
        off.into_iter()
            .map(|host| row(&host.name, through(host), &host.relay, false)),
    );
    out
}

/// Keeps the Hosts panel's rows to the paired list and the joined link's standing; the hub is
/// new with every host joined, so an empty table is filled again.
fn feed(win: &mut Win) -> bool {
    let rows = {
        let (Ok(hub), Some(state)) = (win.hub.try_borrow(), held(win)) else {
            return false;
        };
        let rows = rows(&state.hosts, hub.model.wire.host.as_deref(), &hub);
        let table = hub.model.tables.get(HOSTS);
        let had = table.map(|table| (0..table.len()).filter_map(|at| table.get(at)));
        if had.is_some_and(|had| had.eq(rows.iter())) {
            return false;
        }
        rows
    };
    dispatch(win, Msg::Feed(HOSTS, FeedEvent::Reset(rows)));
    true
}

/// Whether a hosts screen or a square code's question covers the threads.
pub fn showing(win: &Win) -> bool {
    held(win).is_some_and(|state| {
        state.screen != Screen::Off || state.asked.is_some() || state.met.is_some()
    })
}

fn code_field(win: &mut Win) -> &mut TextEdit {
    win.edits.entry(CODE).or_default()
}

fn relay_field(win: &mut Win) -> &mut TextEdit {
    win.edits.entry(RELAY_FIELD).or_default()
}

fn name_field(win: &mut Win) -> &mut TextEdit {
    win.edits.entry(NAME_FIELD).or_default()
}

/// One pressable row as tall as a finger needs.
fn press(key: String, label: &str, words: El) -> El {
    row()
        .key(key)
        .label(label)
        .min_h(HIT)
        .w_full()
        .px(12.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .child(words)
}

/// The row over the thread list that names the joined host and opens Hosts.
pub fn bar(win: &Win, hub: &Hub) -> El {
    let joined = held(win).and_then(|state| state.joined.as_deref());
    let said = format!("{} ›", joined.unwrap_or("Hosts"));
    let words = text(said).font(BODY).color(colour(hub.model.tokens.dim));
    press("phone.hosts.open".to_owned(), "Hosts", words)
        .on_press(|win: &mut Win| show(win, Screen::List))
}

/// Whether the chip is drawn away from the session list: the link dropped, or no host is joined.
pub(crate) fn wanted(win: &Win, hub: &Hub) -> bool {
    match hub.model.wire.link {
        state::Link::Up { .. } => false,
        state::Link::Down { .. } => true,
        state::Link::Starting => joined(win).is_none(),
    }
}

/// The joined host as a computer and its link's dot, which opens Hosts; its name is spoken.
pub fn chip(win: &Win, hub: &Hub) -> El {
    let tokens = &hub.model.tokens;
    let joined = held(win).and_then(|state| state.joined.as_deref());
    let said = joined.unwrap_or("Hosts");
    let (label, ink) = match hub.model.wire.link {
        state::Link::Up { .. } => (format!("{said}, connected: open Hosts"), tokens.ok),
        state::Link::Starting => (format!("{said}: open Hosts"), tokens.faint),
        state::Link::Down { .. } => (format!("{said}, not connected: open Hosts"), tokens.bad),
    };
    let dot = el().size(6.0, 6.0).radius(3.0).fill(colour(ink));
    let side = yd_ui::theme::scale::HIT.of(tokens);
    row()
        .key("phone.hosts.open")
        .role("button")
        .label(label)
        .size(side, side)
        .center()
        .cursor(Cursor::Pointer)
        .child(
            el().child(glyph(&MONITOR, 17.0, tokens.dim))
                .child(dot.absolute(14.0, -1.0)),
        )
        .on_press(|win: &mut Win| show(win, Screen::List))
}

/// How the joined host's link stands; a refusal in the words of whoever refused.
fn standing(hub: &Hub) -> String {
    match &hub.model.wire.link {
        state::Link::Starting => "connecting".to_owned(),
        state::Link::Up { .. } => "connected".to_owned(),
        state::Link::Down {
            why: Down::Closed(said),
            ..
        } => said.clone(),
        state::Link::Down { why, .. } => why.to_string(),
    }
}

/// The phone's own line under a host's refusal, whose words name a command a laptop has.
fn again(name: &str) -> String {
    format!("Pair again with a new code from {name}")
}

/// The most a host card's words reach before they wrap: a row a finger hits at a glance.
const CARD: f32 = 68.0;

/// A full-width card: a computer, the name over what it says, a state dot at the end; with no
/// dot it is an action, drawn with a plus.
fn card(hub: &Hub, key: String, label: &str, lines: [Option<String>; 3], dot: Option<Dot>) -> El {
    let drawing = if dot.is_some() { &MONITOR } else { &PLUS };
    let tokens = &hub.model.tokens;
    let [name, under, more] = lines;
    let meta = |said: String| {
        text(said)
            .font(META)
            .color(colour(tokens.dim))
            .wrap()
            .min_w(0.0)
    };
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .children(name.map(|name| text(name).font(READ_SMALL).color(colour(tokens.fg))))
        .children(under.map(meta))
        .children(more.map(meta));
    row()
        .key(key)
        .label(label)
        .role("button")
        .cursor(Cursor::Pointer)
        .w_full()
        .min_h(CARD)
        .px(14.0)
        .gap(12.0)
        .center_y()
        .radius(RADIUS_CARD.of(tokens))
        .fill(colour(SOFT.of(tokens)))
        .hover(colour(HOVER_QUIET.of(tokens)))
        .press(colour(PRESS.of(tokens)))
        .child(glyph(drawing, 18.0, tokens.dim))
        .child(words)
        .children(dot.map(|dot| status::dot(tokens, dot)))
}

/// The host this window is joined to: its name, how, its link's standing, its Yi and its work.
fn current(hub: &Hub, state: &State, refused: bool) -> Option<El> {
    let wire = &hub.model.wire;
    let name = state.joined.clone().or_else(|| wire.host.clone())?;
    let paired = state.hosts.iter().find(|host| host.name == name);
    let (name, how) = match paired {
        Some(host) => (
            name,
            format!("paired · relay {} · {}", host.relay, standing(hub)),
        ),
        None => (
            "This Mac".to_owned(),
            format!("its own daemon, by its socket · {}", standing(hub)),
        ),
    };
    let folders: BTreeSet<&str> = wire.threads.values().map(|t| t.cwd.as_str()).collect();
    let (sessions, folders) = (wire.threads.len(), folders.len());
    let yi = match &wire.link {
        state::Link::Up { server, .. } => format!("Yi {server} · "),
        state::Link::Starting | state::Link::Down { .. } => String::new(),
    };
    let work = format!("{yi}{sessions} sessions in {folders} folders");
    let dot = dot(&wire.link);
    let key = format!("phone.hosts.row.{name}");
    let shown = card(
        hub,
        key,
        &name,
        [Some(name.clone()), Some(how), Some(work)],
        Some(dot),
    );
    let opened = name.clone();
    let hint = (refused && paired.is_some()).then(|| {
        text(again(&name))
            .key(format!("phone.hosts.again.{name}"))
            .font(META)
            .color(colour(hub.model.tokens.fg))
            .wrap()
            .min_w(0.0)
    });
    let shown = shown.on_press(move |win: &mut Win| open(win, &opened));
    Some(col().w_full().gap(4.0).child(shown).children(hint))
}

/// A paired host this window is not joined to: a tap joins it, its ⓘ opens its details.
fn other(hub: &Hub, state: &State, host: &Host) -> El {
    let seen = state.seen.get(&host.key.hex());
    let seen = seen.map_or("never seen".to_owned(), |at| {
        format!("last seen {}", ago(*at))
    });
    let under = format!("paired · relay {}", host.relay);
    let key = format!("phone.hosts.row.{}", host.name);
    let (name, opened) = (host.name.clone(), host.name.clone());
    let info = button(&hub.model.tokens, Button::Ghost, "Details", None)
        .key(format!("phone.hosts.info.{}", host.name))
        .min_h(HIT)
        .on_press(move |win: &mut Win| open(win, &opened));
    card(
        hub,
        key,
        &host.name,
        [Some(host.name.clone()), Some(under), Some(seen)],
        Some(Dot::Stop),
    )
    .on_press(move |win: &mut Win| pick(win, &name))
    .child(info)
}

/// One host's details: its name to change, when it was last seen, and unpairing it here.
fn detail(win: &Win, hub: &Hub, state: &State, name: &str) -> El {
    let tokens = &hub.model.tokens;
    let host = state.hosts.iter().find(|host| host.name == name);
    let joined =
        state.joined.as_deref() == Some(name) || hub.model.wire.host.as_deref() == Some(name);
    let seen = match (joined, &hub.model.wire.link) {
        (true, state::Link::Up { .. }) => "Connected now".to_owned(),
        _ => host
            .and_then(|host| state.seen.get(&host.key.hex()))
            .map_or("Never seen".to_owned(), |at| {
                format!("Last seen {}", ago(*at))
            }),
    };
    let how = host.map_or("This Mac's own daemon, by its socket".to_owned(), |host| {
        format!("Paired through the relay at {}", host.relay)
    });
    let mut page = col()
        .w_full()
        .gap(6.0)
        .child(line(hub, "phone.hosts.how", &how, false))
        .child(line(hub, "phone.hosts.seen", &seen, false));
    if let Some(host) = host {
        let (from, gone, chosen) = (host.name.clone(), host.name.clone(), host.name.clone());
        let save = button(tokens, Button::Plain, "Rename", None)
            .key("phone.hosts.rename")
            .min_h(HIT)
            .px(24.0)
            .on_press(move |win: &mut Win| rename(win, &from));
        let join_it = (!joined).then(|| {
            button(tokens, Button::Primary, "Join", None)
                .key(format!("phone.hosts.join.{chosen}"))
                .min_h(HIT)
                .px(24.0)
                .on_press(move |win: &mut Win| pick(win, &chosen))
        });
        let unpair = button(tokens, Button::Ghost, "Unpair", None)
            .key(format!("phone.hosts.forget.{}", host.name))
            .min_h(HIT)
            .px(24.0)
            .on_press(move |win: &mut Win| {
                forget(win, &gone);
                edit(win, |state| {
                    if state.screen == Screen::Detail {
                        state.screen = Screen::List;
                    }
                });
            });
        page = page.child(field(win, hub, NAME_FIELD, "name")).child(
            row()
                .px(12.0)
                .py(6.0)
                .gap(8.0)
                .children(join_it)
                .child(save)
                .child(unpair),
        );
    }
    page
}

fn field(win: &Win, hub: &Hub, at: Field, hint: &str) -> El {
    let tokens = &hub.model.tokens;
    let blank = TextEdit::default();
    let lens: fn(&mut Win) -> &mut TextEdit = match at {
        CODE => code_field,
        NAME_FIELD => name_field,
        _ => relay_field,
    };
    let input = text_input(win.edits.get(&at).unwrap_or(&blank), BODY)
        .single_line()
        .key(at.1)
        .grow(1.0)
        .min_w(0.0)
        .color(colour(tokens.fg))
        .placeholder(hint, colour(tokens.faint))
        .label(hint)
        .caret(colour(tokens.accent), yd_ui::a11y::selection(tokens))
        .on_edit(lens)
        .on_input_key(move |win: &mut Win, event: &KeyEvent, _: &mut Tx| {
            let go = event.key == Key::Enter;
            if go && at != NAME_FIELD {
                submit(win);
            }
            go
        });
    row()
        .h(HIT)
        .mx(12.0)
        .px(10.0)
        .center_y()
        .radius(8.0)
        .fill(colour(tokens.panel))
        .border(1.0, colour(tokens.control_line))
        .child(input)
}

fn back(hub: &Hub, said: &str, to: Screen) -> El {
    let words = text(format!("‹ {said}"))
        .font(BODY)
        .color(colour(hub.model.tokens.dim));
    press("phone.hosts.back".to_owned(), said, words).on_press(move |win: &mut Win| show(win, to))
}

fn line(hub: &Hub, key: &'static str, said: &str, bad: bool) -> El {
    let tokens = &hub.model.tokens;
    let ink = if bad { tokens.bad } else { tokens.dim };
    let words = text(said.to_owned())
        .font(META)
        .color(colour(ink))
        .wrap()
        .min_w(0.0);
    row().key(key).w_full().px(12.0).py(6.0).child(words)
}

/// A code's shape as the host shows one, in the length the channel publishes: `XXXX-XXXX`.
fn code_shape() -> String {
    let blank = ["X"; yi_types::pairing::CODE_CHARS];
    let groups: Vec<String> = blank.chunks(4).map(<[&str]>::concat).collect();
    groups.join("-")
}

/// Hosts, or Add a host, in place of the threads.
pub fn view(win: &Win, hub: &Hub) -> El {
    let tokens = &hub.model.tokens;
    let blank = State::default();
    let state = held(win).unwrap_or(&blank);
    let title = |said: &str| {
        let words = text(said.to_owned()).font(TITLE).color(colour(tokens.fg));
        row().w_full().px(12.0).py(8.0).child(words)
    };
    let refusal = state
        .said
        .as_deref()
        .map(|said| line(hub, "phone.hosts.said", said, true));
    let page = col().key("phone.hosts").w_full().h_full().gap(4.0);
    if let Some((met, named)) = &state.met {
        let name = link::words(met.name.as_bytes(), yi_types::pairing::LINK_NAME_MAX);
        let save = button(tokens, Button::Primary, "Save and join", None)
            .key("phone.hosts.keep")
            .min_h(HIT)
            .px(24.0)
            .on_press(|win: &mut Win| {
                if let Some((host, _)) = edit(win, |state| state.met.take()).flatten() {
                    keep(win, host);
                }
            });
        let cancel = button(tokens, Button::Plain, "Cancel", None)
            .key("phone.hosts.cancel")
            .min_h(HIT)
            .px(24.0)
            .on_press(|win: &mut Win| {
                edit(win, |state| state.met = None);
            });
        let named = link::words(named.as_bytes(), yi_types::pairing::LINK_NAME_MAX);
        let through = match named == name {
            true => format!("Through the relay at {}, from a link.", met.relay),
            false => format!(
                "The link named it {named}. Through the relay at {}, from a link.",
                met.relay
            ),
        };
        return page
            .child(title(&format!("This host calls itself {name}")))
            .child(line(hub, "phone.hosts.through", &through, false))
            .child(row().px(12.0).py(6.0).gap(8.0).child(save).child(cancel))
            .children(refusal);
    }
    if let Some(link) = &state.asked {
        let busy = state.pairing.is_some();
        let host = link::words(link.host.as_bytes(), yi_types::pairing::LINK_NAME_MAX);
        let pair = button(
            tokens,
            Button::Primary,
            if busy { "Pairing…" } else { "Pair" },
            None,
        );
        let pair = pair
            .key("phone.hosts.confirm")
            .min_h(HIT)
            .px(24.0)
            .on_press(|win: &mut Win| confirm(win));
        let cancel = button(tokens, Button::Plain, "Cancel", None)
            .key("phone.hosts.cancel")
            .min_h(HIT)
            .px(24.0)
            .on_press(|win: &mut Win| {
                edit(win, |state| {
                    // Invariant: a cancelled link's pairing is dropped, so its late answer is never kept.
                    let asked = state.asked.take();
                    if state
                        .pairing
                        .as_ref()
                        .is_some_and(|(_, link)| *link == asked)
                    {
                        state.pairing = None;
                    }
                });
            });
        let through = format!("Through the relay at {}, from a link.", link.relay);
        return page
            .child(title(&format!("Pair with {host}?")))
            .child(line(hub, "phone.hosts.through", &through, false))
            .child(row().px(12.0).py(6.0).gap(8.0).child(pair).child(cancel))
            .children(refusal);
    }
    if state.screen == Screen::Add {
        let busy = state.pairing.is_some();
        let pair = button(
            tokens,
            Button::Primary,
            if busy { "Pairing…" } else { "Pair" },
            None,
        );
        let pair = row().px(12.0).py(6.0).child(
            pair.key("phone.hosts.pair")
                .min_h(HIT)
                .px(24.0)
                .on_press(|win: &mut Win| submit(win)),
        );
        return page
            .child(back(hub, "Hosts", Screen::List))
            .child(title("Add a host"))
            .child(line(hub, "phone.hosts.help", HELP, false))
            .child(field(win, hub, CODE, &code_shape()))
            .child(field(win, hub, RELAY_FIELD, "relay address"))
            .child(pair)
            .children(refusal);
    }
    let refused = state
        .refused
        .as_ref()
        .and_then(|refused| refused.lock().ok());
    let refused = refused.is_some_and(|refused| refused.is_some());
    if let (Screen::Detail, Some(name)) = (state.screen, state.detail.as_deref()) {
        return page
            .child(back(hub, "Hosts", Screen::List))
            .child(large(hub, name))
            .child(detail(win, hub, state, name))
            .children(refusal);
    }
    let shown = current(hub, state, refused);
    let joined = state.joined.clone().or_else(|| hub.model.wire.host.clone());
    let others = state
        .hosts
        .iter()
        .filter(|host| Some(&host.name) != joined.as_ref());
    let others: Vec<El> = others.map(|host| other(hub, state, host)).collect();
    let add = card(
        hub,
        "phone.hosts.add".to_owned(),
        "Add a host",
        [
            Some("Add a host".to_owned()),
            Some("pair by its square code or its 8-character code".to_owned()),
            None,
        ],
        None,
    )
    .on_press(|win: &mut Win| show(win, Screen::Add));
    let list = col()
        .w_full()
        .px(12.0)
        .gap(8.0)
        .children(shown)
        .children(others)
        .child(add);
    page.child(back(hub, "Sessions", Screen::Off))
        .child(large(hub, "Hosts"))
        .children(refusal)
        .child(list)
}

/// A screen's large title.
fn large(hub: &Hub, said: &str) -> El {
    let words = text(said.to_owned())
        .font(READ_GREETING)
        .color(colour(hub.model.tokens.fg));
    row().w_full().px(12.0).pt(4.0).pb(10.0).child(words)
}
