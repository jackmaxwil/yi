//! The hosts this device is paired with: the list kept in the app's folder, the key pair kept
//! in the Keychain, and the two screens that add, pick and forget a host.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};

use rune::credentials::Credentials;
use rune::{Cursor, El, Key, KeyEvent, TextEdit, Tx, Waker, col, row, text, text_input};
use serde_json::{Value, json};
use yd_core::reduce::state;
use yd_core::wire::client::Link;
use yd_core::wire::event::Down;
use yd_ui::kit::button::{Button, button};
use yd_ui::theme::look::{BODY, META, TITLE, colour};
use yd_ui::win::{Field, Hub, Win};
use yi_types::pairing::{NoiseKey, PairHello, PairingCode};

use crate::link::{self, KeySource, Keys, NoiseLink, Refusal};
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
/// The smallest a finger hits reliably.
const HIT: f32 = 44.0;
const HELP: &str = "On the host, run `yi daemon pair` and type the code it shows.";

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
}

/// Where the list and the saved views live, the keys, and how a worker wakes the window.
struct Places {
    dir: PathBuf,
    cache: Option<PathBuf>,
    keys: KeySource,
    wake: Waker,
}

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
    pairing: Option<Receiver<Result<Host, String>>>,
    /// The joined link's standing refusal, if the host gave one.
    refused: Option<Refusal>,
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
    edit(win, |state| {
        state.hosts = hosts;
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
        win.hub = root::init().hub;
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
    if let Some(host) = found.cloned() {
        join(win, &host);
    }
}

/// Drops `name` from the list and its saved view; the host itself still holds this device's
/// key until `yi daemon unpair` there.
pub(crate) fn forget(win: &mut Win, name: &str) {
    let key = held(win).and_then(|state| state.hosts.iter().find(|host| host.name == name));
    if let Some(key) = key.map(|host| host.key) {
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
    if was_joined {
        win.hub = root::init().hub;
    }
}

pub(crate) fn show(win: &mut Win, screen: Screen) {
    edit(win, |state| {
        state.screen = screen;
        state.said = None;
    });
}

/// Pairs with the code and relay typed, on a worker: the dial and the exchange block.
fn submit(win: &mut Win) {
    let typed = |win: &Win, at: Field| win.edits.get(&at).map(|edit| edit.text.clone());
    let code = PairingCode::parse(&typed(win, CODE).unwrap_or_default());
    let relay = typed(win, RELAY_FIELD)
        .unwrap_or_default()
        .trim()
        .to_owned();
    edit(win, |state| {
        let Some(places) = state.places.as_ref().filter(|_| state.pairing.is_none()) else {
            return;
        };
        let code = match code {
            Ok(code) => code,
            Err(error) => return state.said = Some(error.to_string()),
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
            Ok(_) => (state.pairing, state.said) = (Some(pairing), None),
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

/// Lands a finished pairing: the host is saved and joined, or the refusal is kept to show.
/// True when one landed.
pub fn poll(win: &mut Win) -> bool {
    let landed = edit(win, |state| {
        let done = match state.pairing.as_ref()?.try_recv() {
            Ok(done) => done,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("pairing stopped before it ended".to_owned()),
        };
        state.pairing = None;
        let host = match done {
            Ok(host) => host,
            Err(why) => {
                state.said = Some(why);
                return Some(None);
            }
        };
        let host = admit(&mut state.hosts, host);
        if let Some(Err(error)) = state.places.as_ref().map(|at| save(&at.dir, &state.hosts)) {
            state.said = Some(format!("the host list was not saved: {error}"));
        }
        Some(Some(host))
    });
    let Some(Some(landed)) = landed else {
        return false;
    };
    if let Some(host) = landed {
        win.edits.remove(&CODE);
        push::forgot(win, &host.key);
        join(win, &host);
    }
    true
}

/// Whether a hosts screen covers the threads.
pub fn showing(win: &Win) -> bool {
    held(win).is_some_and(|state| state.screen != Screen::Off)
}

fn code_field(win: &mut Win) -> &mut TextEdit {
    win.edits.entry(CODE).or_default()
}

fn relay_field(win: &mut Win) -> &mut TextEdit {
    win.edits.entry(RELAY_FIELD).or_default()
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

fn host_row(hub: &Hub, host: &Host, joined: bool, refused: bool) -> El {
    let tokens = &hub.model.tokens;
    let under = match joined {
        true => format!("{} · {}", host.relay, standing(hub)),
        false => host.relay.clone(),
    };
    let (name, gone) = (host.name.clone(), host.name.clone());
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .py(6.0)
        .child(text(host.name.clone()).font(BODY).color(colour(tokens.fg)))
        .child(
            text(under)
                .font(META)
                .color(colour(tokens.dim))
                .wrap()
                .min_w(0.0),
        );
    let hint = (joined && refused).then(|| {
        text(again(&host.name))
            .key(format!("phone.hosts.again.{}", host.name))
            .font(META)
            .color(colour(tokens.fg))
            .wrap()
            .min_w(0.0)
    });
    let words = words.children(hint);
    let forget_key = format!("phone.hosts.forget.{}", host.name);
    let forget_it = button(tokens, Button::Ghost, "Forget", None)
        .key(forget_key)
        .min_h(HIT)
        .on_press(move |win: &mut Win| forget(win, &gone));
    press(format!("phone.hosts.row.{}", host.name), &host.name, words)
        .on_press(move |win: &mut Win| pick(win, &name))
        .child(forget_it)
}

fn field(win: &Win, hub: &Hub, at: Field, hint: &str) -> El {
    let tokens = &hub.model.tokens;
    let blank = TextEdit::default();
    let lens: fn(&mut Win) -> &mut TextEdit = match at == CODE {
        true => code_field,
        false => relay_field,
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
        .on_input_key(|win: &mut Win, event: &KeyEvent, _: &mut Tx| {
            let go = event.key == Key::Enter;
            if go {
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
    let rows = state.hosts.iter().map(|host| {
        let joined = state.joined.as_deref() == Some(host.name.as_str());
        host_row(hub, host, joined, refused)
    });
    let add = button(tokens, Button::Plain, "Add a host", None)
        .key("phone.hosts.add")
        .min_h(HIT)
        .px(24.0)
        .on_press(|win: &mut Win| show(win, Screen::Add));
    page.child(back(hub, "Threads", Screen::Off))
        .child(title("Hosts"))
        .children(rows)
        .children(refusal)
        .child(row().px(12.0).py(6.0).child(add))
}
