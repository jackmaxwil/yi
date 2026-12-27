//! Browser pane: a page, the running app's or any address typed, live under its bar.

mod sample;
pub mod scenes;
#[cfg(test)]
mod tests;

use rune::{Cx, El, col, el};
use yd_core::command::table::{Command, Route};
use yd_core::command::tools::web;
use yd_core::feed::{FeedStatus, SourceCmd, Table, page_row_id};
use yd_core::ids::{FeedId, PaneId};
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::row::Row;
use yd_ui::chrome::tabs::{Tab, Tabs};
use yd_ui::grid_view::view::narrow;
use yd_ui::overlay::pick::Finder;
use yd_ui::pane::{PaneCx, PaneDef};
use yd_ui::screen::input::Input;
use yd_ui::screen::surface::{Mark, Screen, marks, measured, surface};
use yd_ui::theme::look::{colour, white};
use yd_ui::theme::scale;
use yd_ui::win::{Win, dispatch};

use super::bar::{SWITCH_FROM, bar, note};
use crate::design::{handles, pane as design};
pub use sample::Sample;
use yd_ui::states::status::{Status, view as state_view};

use super::states::WORDS;

/// The feed this pane shows; the `browser` source fills it.
pub const FEED: FeedId = yd_core::feed::WEB;

pub const DEF: PaneDef = PaneDef {
    kind: PaneKind::Web,
    view,
    scenes: scenes::SCENES,
    commands: COMMANDS,
    settings: &[],
    tabs: Some(tabs),
    on_tab: None,
    finder: Some(Finder::Keyed(handles::thing_at)),
};

const fn source(id: yd_core::ids::CommandId, title: &'static str) -> Command {
    Command {
        id,
        title,
        key: None,
        menu: None,
        kinds: &[],
        route: Route::Source(FEED),
    }
}

/// The browser bar's buttons, as the command box and the menus list them.
pub const COMMANDS: &[Command] = &[
    source(web::OPEN, "Open Address"),
    source(web::BACK, "Back"),
    source(web::FORWARD, "Forward"),
    source(web::RELOAD, "Reload Page"),
    source(web::WIDTH, "Page Width"),
];

/// What the pane keeps: the screen its source draws to, and what the bar last refused.
#[derive(Debug, Default)]
pub struct State {
    pub screen: Screen,
    pub refused: Option<String>,
    /// Boxes over the page, in its pixels.
    pub marks: Vec<Mark>,
    /// The page's words over a blank screen: only a scene has one.
    pub sample: Option<Sample>,
    told: Option<(u16, u16)>,
}

/// Changes this pane's state from a handler.
pub fn change(win: &mut Win, pane: PaneId, edit: impl FnOnce(&mut State)) {
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(state) = hub.panes.get_mut::<State>(Some(pane))
    {
        edit(state);
    }
}

/// The page row of `feed`.
pub fn page_row(table: Option<&Table>, feed: FeedId) -> Option<&Row> {
    table?.find(&page_row_id(feed))
}

/// The page of `feed`, read from the pane's model.
pub fn page<'a>(pane: &PaneCx<'a>, feed: FeedId) -> Option<&'a Row> {
    page_row(pane.model().tables.get(feed), feed)
}

/// "200 · 38 ms": the page's last status and how long it took, either left out when unknown.
pub fn meta(page: Option<&Row>) -> String {
    let word = |cell: &str| page.and_then(|p| p.words(cell)).filter(|w| !w.is_empty());
    let ms = word("ms").map(|ms| format!("{ms} ms"));
    let parts: Vec<String> = [word("status").map(str::to_owned), ms]
        .into_iter()
        .flatten()
        .collect();
    parts.join(" · ")
}

/// The one tab: the page's host, its status and latency at the bar's right.
fn tabs(pane: &PaneCx<'_>) -> Tabs {
    let page = page(pane, FEED);
    let title = page
        .and_then(|p| p.words("title"))
        .filter(|t| !t.is_empty());
    let tab = Tab {
        title: title.unwrap_or(PaneKind::Web.title()).to_owned(),
        meta: meta(page),
        ..Tab::of(PaneKind::Web)
    };
    Tabs {
        tabs: vec![tab],
        ..Tabs::default()
    }
}

/// Hands the surface's input to the source: its size as a resize, the rest as it is typed.
pub fn send(win: &mut Win, pane: PaneId, feed: FeedId, input: Input) {
    let ask = match input {
        Input::Resized { width, height } => {
            let side = |v: u32| u16::try_from(v).unwrap_or(u16::MAX).max(1);
            let size = (side(width), side(height));
            let mut fresh = false;
            change(win, pane, |state| {
                fresh = state.told != Some(size);
                state.told = Some(size);
            });
            if !fresh {
                return;
            }
            SourceCmd::Resize {
                cols: size.0,
                rows: size.1,
            }
        }
        other => match other.ask() {
            Some(input) => SourceCmd::Screen(input),
            None => return,
        },
    };
    dispatch(win, Msg::Source(feed, ask));
}

fn view(pane: &PaneCx<'_>, cx: &mut Cx<Win>) -> El {
    let key = pane.key(PaneKind::Web);
    let tokens = pane.tokens();
    let fallback = State::default();
    let state = pane.state::<State>().unwrap_or(&fallback);
    // Invariant: both layout reads are made on every run, whatever the body turns out to be.
    let wide = cx
        .layout_size(&key)
        .is_some_and(|size| size[0] >= SWITCH_FROM);
    let over = handles::layer(pane, cx, &key, &state.screen);
    let window = pane.model().grid.home_of(pane.pane);
    let small = window.is_some_and(|window| narrow::of(pane.hub, window).is_some());
    let zoom = if small { scale::zoom(tokens) } else { 1.0 };
    let designing = design::mode(pane.hub).is_some_and(|mode| mode.on);
    let row = page(pane, FEED);
    let status = pane.model().tables.get(FEED).map(|t| t.status());
    let id = pane.pane;
    let typing = scale::HIT.of(tokens) > 0.0
        && !designing
        && row.and_then(|row| row.words("typing")) == Some("yes");
    let on = move |win: &mut Win, input: Input| {
        // The page is as wide as it is on the glass, not as the zoomed view counts it.
        let input = match input {
            Input::Resized { width, height } => Input::Resized {
                width: (width as f32 * zoom).round() as u32,
                height: (height as f32 * zoom).round() as u32,
            },
            input => input,
        };
        if let Some(input) = handles::took(win, input) {
            send(win, id, FEED, input);
        }
    };
    let none = |status: Status| {
        // Measured with no page yet, so the first one opens at the pane's size and not at a guess.
        let at = col()
            .key(format!("{key}.none"))
            .w_full()
            .grow(1.0)
            .min_h(0.0);
        measured(at, &state.screen, on).child(state_view(pane, &key, &status, &WORDS))
    };
    let body = match (status, row, &state.sample) {
        (Some(FeedStatus::Error(why)), _, None) => none(Status::Error(why.clone())),
        (Some(FeedStatus::Offline), None, None) => none(Status::Offline(None)),
        (_, None, None) => none(Status::Empty),
        _ => {
            let words = state.sample.as_ref().map(|s| sample::page(s, &key));
            el().w_full()
                .grow(1.0)
                .min_h(0.0)
                .clip_rounded(0.0)
                .child(surface(&format!("{key}.page"), &state.screen, on))
                .children(words.map(|w| w.absolute(0.0, 0.0)))
                .child(marks(tokens, &state.screen, &state.marks).absolute(0.0, 0.0))
                .children(over)
                // Invariant: iOS raises its keyboard only for an input-method caret, unseen here.
                .children(typing.then(|| {
                    let caret = el().key(format!("{key}.typing")).absolute(0.0, 0.0);
                    caret.size(1.0, 1.0).ime_cursor()
                }))
        }
    };
    let said_line = state
        .refused
        .as_deref()
        .or(row.and_then(|r| r.words("note")));
    col()
        .key(key.clone())
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(bar(pane, &key, row, wide, small))
        .children(note(tokens, &key, said_line))
        .child(body)
        .children((small && designing).then(|| {
            let line = colour(white(tokens.inner_lines));
            let under = col().key(format!("{key}.design-under")).w_full();
            let under = under.grow(1.0).min_h(0.0);
            under
                .border_sides([1.0, 0.0, 0.0, 0.0], line)
                .child(design::values(pane))
        }))
}
