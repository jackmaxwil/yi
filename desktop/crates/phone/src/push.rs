//! Pushes: the token the system gives this app, its registration with each host, and the link a
//! tapped alert carries to the session it names.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use rune::Tx;
use rune_notify::Notification;
use serde_json::json;
use yd_core::ids::{Millis, ThreadId};
use yd_core::msg::Notice;
use yd_core::reduce::state::Link;
use yd_core::wire::client::Answer;
use yd_core::wire::frame::Refusal;
use yd_ui::shown;
use yd_ui::win::Win;
use yi_types::pairing::NoiseKey;

use crate::link::words;
use crate::{hosts, start};

#[cfg(test)]
mod tests;

/// Where a host posts: none until #2846 names a gateway, since a host accepts any `https://` one
/// and a guessed name would give every push to its owner. With none, nothing is asked or sent.
pub const GATEWAY: Option<&str> = None;
/// The user-info key a tapped alert carries its link under: the gateway sets it, as a top-level
/// string, because the notification delegate keeps no nested value.
pub const LINK_KEY: &str = "link";
/// The user-info key of this app's own finished-turn notice: the session it is about.
pub const THREAD_KEY: &str = "thread";
const SCHEME: &str = "yi://session/";
/// How long a registration waits for the host's answer.
const ANSWER: Duration = Duration::from_secs(10);
const ID_MAX: usize = 64;
/// What a refusal shows of text a link or a host wrote.
const SHOWN: usize = 200;

/// A session on a host this device is paired with.
#[derive(Debug, PartialEq, Eq)]
pub struct Target {
    pub host: NoiseKey,
    /// The host's row in the list, which is what joining picks by.
    pub name: String,
    pub session: ThreadId,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    NotALink,
    UnknownHost(String),
    SharedName(String),
    BadId,
}

impl std::error::Error for Refused {}

/// `text` as a person reads it: nothing that hides ink or turns the line, cut at [`SHOWN`].
fn shown_text(text: &str) -> String {
    let said = words(text.as_bytes(), SHOWN);
    match said.ends_with('…') {
        true => format!("{said} (cut at {SHOWN} characters)"),
        false => said,
    }
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotALink => f.write_str("that is not a session link: yi://session/<host>/<id>"),
            Self::UnknownHost(host) => {
                write!(f, "this device is not paired with {}", shown_text(host))
            }
            Self::SharedName(host) => write!(
                f,
                "two or more paired hosts are called {}: open the session from that host's row",
                shown_text(host)
            ),
            Self::BadId => f.write_str("the link's session id is not one"),
        }
    }
}

/// `yi://session/<host>/<id>` against the hosts this device holds, the host by the name it gave
/// itself. ponytail: no percent-decoding; a name with a slash or a space cannot be linked.
pub fn parse(link: &str, hosts: &[hosts::Host]) -> Result<Target, Refused> {
    let rest = link.strip_prefix(SCHEME).ok_or(Refused::NotALink)?;
    let (host, id) = rest.split_once('/').ok_or(Refused::NotALink)?;
    if host.is_empty() {
        return Err(Refused::NotALink);
    }
    let mut named = hosts.iter().filter(|known| known.hello == host);
    let found = named
        .next()
        .ok_or_else(|| Refused::UnknownHost(host.to_owned()))?;
    if named.next().is_some() {
        return Err(Refused::SharedName(host.to_owned()));
    }
    let word = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if id.is_empty() || id.chars().count() > ID_MAX || !id.chars().all(word) {
        return Err(Refused::BadId);
    }
    Ok(Target {
        host: found.key,
        name: found.name.clone(),
        session: ThreadId::new(id),
    })
}

/// A tap that is waiting for its host's link: its host's key, and whether the app has joined it.
struct Wanted {
    host: NoiseKey,
    session: ThreadId,
    joined: bool,
}

/// What the app holds about its pushes, beside the hub.
#[derive(Default)]
pub struct State {
    asked: bool,
    /// The system was asked for leave to sound the finished-turn notice.
    sounded: bool,
    token: Option<String>,
    /// A test's gateway in place of [`GATEWAY`], which names none until #2846.
    #[cfg(test)]
    gateway: Option<String>,
    /// A tapped alert's link, until the app is open to it.
    tapped: Option<String>,
    /// The session of a tapped finished-turn notice, until then too.
    finished: Option<ThreadId>,
    wanted: Option<Wanted>,
    /// The token each host last said yes to, by its key: a host that is joined next is given the
    /// token it has not had.
    given: HashMap<NoiseKey, String>,
    /// The registration sent and not yet answered, and where its answer will arrive.
    flying: Option<(NoiseKey, String, Receiver<Answer>)>,
    /// The registration a host refused, and the link-up it refused it on: tried again on the next.
    refused: Option<(NoiseKey, String, Millis)>,
}

fn edit<T>(win: &mut Win, change: impl FnOnce(&mut State) -> T) -> Option<T> {
    win.local.get_mut::<State>(None).map(change)
}

fn gateway(win: &mut Win) -> Option<String> {
    #[cfg(test)]
    if let Some(set) = edit(win, |state| state.gateway.clone()).flatten() {
        return Some(set);
    }
    let _ = win;
    GATEWAY.map(str::to_owned)
}

/// Whether the app is open to what a push asks of it: a tapped alert and a registration wait
/// while the lock is shut, so a push tapped at launch is acted on only after the face check.
fn ready(win: &mut Win) -> bool {
    crate::root::lock::open(win)
}

/// The system's answer to `register_remote_notifications`: the token, or why there is none.
/// A refusal is not shown: the simulator and an unsigned build always get one.
pub fn token(win: &mut Win, result: Result<Vec<u8>, String>) {
    let Ok(raw) = result else {
        return;
    };
    edit(win, |state| {
        state.token = Some(yi_types::pairing::hex(&raw))
    });
}

/// What a test reads and writes of the record `forgot` clears: a token given to `key`.
#[cfg(test)]
pub(crate) fn given(win: &mut Win, key: &NoiseKey, token: Option<&str>) -> bool {
    edit(win, |state| match token {
        Some(token) => state.given.insert(*key, token.to_owned()).is_some(),
        None => state.given.contains_key(key),
    }) == Some(true)
}

/// Records a tapped push's link. The app acts on it in [`poll`], once it is open to it.
pub fn open(win: &mut Win, link: &str) {
    edit(win, |state| state.tapped = Some(link.to_owned()));
}

/// Tells a host about to be forgotten to send this phone nothing more, while its link is up.
pub fn leave(win: &mut Win, key: &NoiseKey) {
    let here = joined(win).is_some_and(|(joined, _)| joined == *key) && up(win).is_some();
    if here && gateway(win).is_some() {
        start::last_word(win, "_yi/push_forget", ANSWER);
    }
}

/// A host was forgotten: what it was given and any tap waiting on it go.
pub fn forgot(win: &mut Win, key: &NoiseKey) {
    edit(win, |state| {
        state.given.remove(key);
        if state
            .wanted
            .as_ref()
            .is_some_and(|wanted| wanted.host == *key)
        {
            state.wanted = None;
        }
    });
}

/// The time the joined host's link came up, when it is up.
fn up(win: &Win) -> Option<Millis> {
    let hub = win.hub.try_borrow().ok()?;
    match hub.model.wire.link {
        Link::Up { since, .. } => Some(since),
        _ => None,
    }
}

fn joined(win: &Win) -> Option<(NoiseKey, String)> {
    let name = hosts::joined(win)?;
    let found = hosts::paired(win)
        .into_iter()
        .find(|host| host.name == name);
    found.map(|host| (host.key, host.name))
}

/// Each frame: asks for a token once a gateway is known; once the app is open to it, turns a
/// tapped link into a session to show and gives the joined host the token it lacks.
pub fn poll(win: &mut Win, tx: &mut Tx) -> bool {
    if gateway(win).is_some()
        && edit(win, |state| !std::mem::replace(&mut state.asked, true)) == Some(true)
    {
        tx.register_remote_notifications();
        rune_notify::request_permission(|_| {});
    }
    sound(win);
    if !ready(win) {
        return false;
    }
    let tapped = edit(win, |state| state.tapped.take()).flatten();
    let tapped = tapped.is_some_and(|link| want(win, &link));
    let followed = follow(win);
    let opened = back(win);
    register(win) || tapped || followed || opened
}

/// Asks the system once for a notice with a sound, when the person has sent words whose end is to
/// chime: a phone plays one only with a notice.
fn sound(win: &mut Win) {
    let due = win
        .hub
        .try_borrow()
        .is_ok_and(|hub| hub.model.wire.chimes());
    if due && edit(win, |state| !std::mem::replace(&mut state.sounded, true)) == Some(true) {
        let with = rune_notify::PermissionOptions::new().sound(true);
        rune_notify::request_permission_with_options(with, |_| {});
    }
}

/// The notice, with the system's sound, that a turn sent from here is over. One stands at a time.
fn told(notice: &Notice) -> Notification {
    let note = Notification::new("yi-finished", &notice.title).body(&notice.body);
    let note = note.sound(true);
    match &notice.thread {
        Some(thread) => note.info(THREAD_KEY, thread.as_str()),
        None => note,
    }
}

/// Posts it where the person let this app: posting would ask them again.
pub fn finished(notice: &Notice) {
    let note = told(notice);
    rune_notify::permission(move |permission| {
        if permission.is_allowed() {
            let _ = rune_notify::post(&note);
        }
    });
}

/// Records a tap on that notice, which [`poll`] acts on as it does a push's.
pub fn opened(win: &mut Win, thread: &str) {
    edit(win, |state| state.finished = Some(ThreadId::new(thread)));
}

/// Shows the tapped notice's session, where the joined host still has it: known at the latest
/// once it has listed its sessions.
fn back(win: &mut Win) -> bool {
    let Some(thread) = edit(win, |state| state.finished.clone()).flatten() else {
        return false;
    };
    let hub = win.hub.try_borrow();
    let (known, listed) = hub.map_or((false, false), |hub| {
        let wire = &hub.model.wire;
        (wire.threads.contains_key(&thread), wire.listed)
    });
    if known || listed {
        edit(win, |state| state.finished = None);
    }
    if known {
        hosts::show(win, hosts::Screen::Off);
        shown::show(win, thread);
    }
    known
}

/// Takes a tapped link as the session to open, or says why it cannot be.
fn want(win: &mut Win, link: &str) -> bool {
    match parse(link, &hosts::paired(win)) {
        Ok(target) => {
            let wanted = Wanted {
                host: target.host,
                session: target.session,
                joined: false,
            };
            edit(win, |state| state.wanted = Some(wanted));
        }
        Err(why) => hosts::refuse(win, why.to_string()),
    }
    true
}

/// Joins the wanted host once, and shows the session when its link is up. A person who joins
/// another host meanwhile drops the tap: its session is not on that host.
fn follow(win: &mut Win) -> bool {
    let Some(mut wanted) = edit(win, |state| state.wanted.take()).flatten() else {
        return false;
    };
    let now = joined(win);
    if wanted.joined && now.as_ref().map(|(key, _)| key) != Some(&wanted.host) {
        return true;
    }
    if !wanted.joined {
        hosts::show(win, hosts::Screen::Off);
        if now.as_ref().map(|(key, _)| key) != Some(&wanted.host) {
            let row = hosts::paired(win)
                .into_iter()
                .find(|host| host.key == wanted.host);
            let Some(row) = row else {
                return true;
            };
            hosts::pick(win, &row.name);
        }
        wanted.joined = true;
    }
    if up(win).is_none() {
        edit(win, |state| state.wanted = Some(wanted));
        return false;
    }
    shown::show(win, wanted.session);
    true
}

/// Takes the host's answer to the registration sent, and gives the joined host the token it has
/// not had. A refusal, or no answer, is shown and not tried again until the next link-up.
fn register(win: &mut Win) -> bool {
    let at = up(win);
    let mut changed = false;
    let answer = edit(win, |state| {
        let (_, _, waiting) = state.flying.as_ref()?;
        match waiting.try_recv() {
            Ok(answer) => Some(Some(answer)),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(_) => Some(None),
        }
    })
    .flatten();
    if let Some(answer) = answer {
        let taken = edit(win, |state| state.flying.take()).flatten();
        changed = true;
        if let Some((key, token, _)) = taken {
            match answer {
                Some(Ok(_)) => {
                    edit(win, |state| state.given.insert(key, token));
                }
                other => {
                    let why = other.and_then(Result::err).unwrap_or(Refusal::Lost);
                    let up = at.unwrap_or_default();
                    edit(win, |state| state.refused = Some((key, token, up)));
                    let line = failed(&why);
                    hosts::say(win, line);
                }
            }
        }
    }
    let Some(since) = at else {
        edit(win, |state| state.flying = None);
        return changed;
    };
    let (Some(gateway), Some((key, _)), Some((asker, wake))) =
        (gateway(win), joined(win), start::asker(win))
    else {
        return changed;
    };
    let due = edit(win, |state| {
        let token = state.token.clone()?;
        let given = state.given.get(&key) == Some(&token);
        let refused = state.refused == Some((key, token.clone(), since));
        (!given && !refused && state.flying.is_none()).then_some(token)
    })
    .flatten();
    let Some(token) = due else {
        return changed;
    };
    let params = json!({"gateway": gateway, "token": token, "environment": environment()});
    let Ok(pending) = asker.send("_yi/push_register", params) else {
        return changed;
    };
    let (done, waiting) = channel();
    let waits = std::thread::Builder::new()
        .name("push".to_owned())
        .spawn(move || {
            done.send(pending.wait(Instant::now() + ANSWER)).ok();
            wake();
        });
    if waits.is_ok() {
        edit(win, |state| state.flying = Some((key, token, waiting)));
    }
    changed
}

/// What the Hosts screen says of a registration that did not succeed: a refusal, a wait that ran
/// out, or a link that went.
fn failed(why: &Refusal) -> String {
    let said = words(why.to_string().as_bytes(), SHOWN);
    match why {
        Refusal::Server { .. } => format!("a host refused the push registration: {said}"),
        Refusal::TimedOut => "the host did not answer the push registration in time".to_owned(),
        _ => format!("the push registration got no answer: {said}"),
    }
}

/// The Apple push environment this build's token belongs to: a debug build is signed for the
/// sandbox, a release one for production.
fn environment() -> &'static str {
    if cfg!(debug_assertions) {
        "sandbox"
    } else {
        "production"
    }
}
