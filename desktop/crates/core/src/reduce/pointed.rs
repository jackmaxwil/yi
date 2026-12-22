//! The model's `show`: a file, a page, the notebook or a background job put where the person
//! can see it, and the answer that says how.

pub mod handoff;

use serde_json::Value;
use yi_types::acp::{AcpShowOutcome, AcpShowParams, AcpShowResult, AcpShowStrength};

use crate::address::in_folder;
use crate::address::thing::lines;
use crate::address::uri::Address;
use crate::command::table::Run;
use crate::command::tools::web;
use crate::feed::{SourceCmd, WEB};
use crate::grid::step::{GridMsg, step};
use crate::ids::{Millis, PaneId, ThreadId};
use crate::kind::Kind;
use crate::model::Model;
use crate::msg::Effect;
use crate::pane::PaneKind;
use crate::reduce::jobs::watch;
use crate::wire::request::Request;

/// How long the app must have been left alone before the model's `front` comes forward.
// ponytail: the whole app's stillness, not one place's; per place if that holds shows back.
pub const IDLE: Millis = Millis(10_000);

/// Files the web pane draws rather than the code pane: the ones the page origin serves typed.
const PAGE_FILES: [&str; 6] = ["html", "htm", "svg", "png", "jpg", "jpeg"];

const REFUSED_KIND: &str = "The app shows files, pages (an http or https address, or an html, \
    svg, png or jpg file), the notebook (a kernel:// address) and a background command (a \
    job:// address); this address is none.";

/// What a show names other than a file for the code pane.
#[derive(Debug, PartialEq, Eq)]
pub enum Other {
    /// An address for the web pane: as written, or a page file as `file://`.
    Page(String),
    Notebook,
    /// A background job of the session, for a watch pane.
    Job(u64),
}

/// A web address, a page or picture file, a kernel address or a job; None for a file to read.
pub fn other(address: &str, cwd: &str) -> Option<Other> {
    let lower = address.to_ascii_lowercase();
    if ["http://", "https://"]
        .iter()
        .any(|web| lower.starts_with(web))
    {
        return Some(Other::Page(address.to_owned()));
    }
    if lower.starts_with("kernel://") {
        return Some(Other::Notebook);
    }
    if let Some(job) = lower.strip_prefix("job://") {
        return job.trim_matches('/').parse().ok().map(Other::Job);
    }
    let (path, line) = target(address, cwd)?;
    let name = path.rsplit('/').next().unwrap_or(&path);
    let extension = name
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    extension.filter(|ext| PAGE_FILES.contains(&ext.as_str()) && line.is_none())?;
    let whole = match path.starts_with('/') {
        true => path,
        false => format!("{}/{path}", cwd.trim_end_matches('/')),
    };
    Some(Other::Page(file_url(&whole)))
}

fn file_url(path: &str) -> String {
    let mut url = String::from("file://");
    for &byte in path.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'.' | b'_' | b'-' | b'~' => {
                url.push(char::from(byte))
            }
            other => url.push_str(&format!("%{other:02X}")),
        }
    }
    url
}

/// The file an address names and its line: `yi://file/<path>#L<n>`, `<path>:<n>`, or a path.
/// One under `cwd` is named by its place in it, as the files source names a file.
pub fn target(address: &str, cwd: &str) -> Option<(String, Option<u32>)> {
    if address.to_ascii_lowercase().starts_with("job://") {
        return None;
    }
    let (path, line) = match address.strip_prefix("yi://") {
        Some(_) => {
            let named: Address = address.parse().ok()?;
            let file = matches!(named.kind(), Kind::File | Kind::Lines);
            let line = named.part_text().and_then(lines).map(|(first, _)| first);
            (file.then(|| named.id().to_owned())?, line)
        }
        None => match address.rsplit_once(':') {
            Some((path, line)) if !path.is_empty() && line.parse::<u32>().is_ok() => {
                (path.to_owned(), line.parse().ok())
            }
            _ => (address.to_owned(), None),
        },
    };
    let inside = in_folder(&path, cwd);
    if std::path::Path::new(&path).is_absolute() && inside == path && !cwd.is_empty() {
        return None;
    }
    let path = inside;
    (!path.is_empty()).then(|| (path.to_owned(), line))
}

fn refused(note: &str) -> AcpShowResult {
    AcpShowResult {
        outcome: AcpShowOutcome::Refused,
        note: Some(note.to_owned()),
    }
}

/// Whether `pane` is drawn in `window`: docked there with no other pane filling the window.
fn drawn(model: &Model, pane: PaneId) -> bool {
    let grid = &model.grid;
    let Some(window) = grid.window_of(pane) else {
        return false;
    };
    grid.fills(window).is_none_or(|filled| filled == pane)
}

fn shown(model: &mut Model, params: &AcpShowParams, effects: &mut Vec<Effect>) -> AcpShowResult {
    let thread = ThreadId::new(params.session_id.as_str());
    let mut shows = model.grid.shows.iter();
    let Some(window) = shows
        .find(|(_, shown)| **shown == thread)
        .map(|(id, _)| *id)
    else {
        return refused("That session is not on screen.");
    };
    // Whatever the person did has been dated by now: the step that hands this over does it.
    let idle = model.now.0.saturating_sub(model.touched.0) >= IDLE.0;
    let front = params.strength == AcpShowStrength::Front && idle;
    if let Some(other) = other(params.address.trim(), &params.cwd) {
        return elsewhere(model, window, &thread, other, idle, params, effects);
    }
    let file = target(params.address.trim(), &params.cwd);
    let file = file.and_then(|(path, line)| Some((Address::new(Kind::File, path).ok()?, line)));
    let Some((thing, line)) = file else {
        return refused(REFUSED_KIND);
    };
    let kind = PaneKind::Code;
    model.grid.rules = model.settings.opens();
    let point = GridMsg::Point {
        window,
        kind,
        thing: thing.clone(),
        front,
    };
    effects.extend(step(&mut model.grid, point));
    let Some(pane) = model.grid.about_in(window, kind, &thing) else {
        return refused("There is no room for another pane.");
    };
    if let Some(line) = line {
        model.reveal(pane, line);
    }
    told(model, pane, params, idle)
}

/// A page sent to the one browser the web panes draw, or the notebook: the window's pane of
/// that kind if it has one, else a quiet tab about the session. A job's watch is its own pane.
fn elsewhere(
    model: &mut Model,
    window: crate::ids::WindowId,
    thread: &ThreadId,
    other: Other,
    idle: bool,
    params: &AcpShowParams,
    effects: &mut Vec<Effect>,
) -> AcpShowResult {
    let front = params.strength == AcpShowStrength::Front && idle;
    let kind = match &other {
        Other::Page(url) => {
            if web::address(url).is_none() {
                return refused(&format!("The web pane cannot open {url}."));
            }
            let mut open = Run::new(web::OPEN);
            open.text = Some(url.clone());
            effects.push(Effect::Source(WEB, SourceCmd::Run(open)));
            PaneKind::Web
        }
        Other::Notebook => PaneKind::IPython,
        Other::Job(job) => {
            let (opened, pane) = watch::open(model, window, (thread.clone(), *job), front);
            effects.extend(opened);
            let Some(pane) = pane else {
                return refused("There is no room for another pane.");
            };
            return told(model, pane, params, idle);
        }
    };
    let grid = &model.grid;
    let mut panes = grid.panes.iter();
    let open = panes.find(|pane| pane.kind == kind && grid.home_of(pane.id) == Some(window));
    let pane = match open.map(|pane| pane.id) {
        Some(pane) => {
            if front {
                effects.extend(step(&mut model.grid, GridMsg::Front(pane)));
            }
            pane
        }
        None => {
            let Ok(thing) = Address::new(Kind::Thread, thread.as_str()) else {
                return refused("The session's name is no address.");
            };
            model.grid.rules = model.settings.opens();
            let point = GridMsg::Point {
                window,
                kind,
                thing: thing.clone(),
                front,
            };
            effects.extend(step(&mut model.grid, point));
            let Some(pane) = model.grid.about_in(window, kind, &thing) else {
                return refused("There is no room for another pane.");
            };
            pane
        }
    };
    told(model, pane, params, idle)
}

/// What the model reads: in front when drawn, else a tab, and why a `front` waits.
fn told(model: &Model, pane: PaneId, params: &AcpShowParams, idle: bool) -> AcpShowResult {
    let seen = drawn(model, pane);
    let waits = params.strength == AcpShowStrength::Front && !seen;
    let note = match (waits, idle) {
        (true, false) => Some("The user is busy; it waits as a tab."),
        (true, true) => Some("Another pane fills the window; it waits as a tab."),
        (false, _) => None,
    };
    AcpShowResult {
        outcome: if seen {
            AcpShowOutcome::Front
        } else {
            AcpShowOutcome::Tab
        },
        note: note.map(str::to_owned),
    }
}

/// Carries out one ask and answers it under the id the server gave.
pub(crate) fn answer(model: &mut Model, id: &Value, params: &AcpShowParams) -> Vec<Effect> {
    let mut effects = Vec::new();
    let result = shown(model, params, &mut effects);
    let result = serde_json::to_value(result).unwrap_or_default();
    effects.push(Effect::Wire(Request::answer(id, result)));
    effects
}
