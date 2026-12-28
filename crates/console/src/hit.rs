use ratatui::layout::Rect;
use ratatui::text::Line;

use crate::app::App;
use crate::keys;
use crate::layout::PaneId;
use crate::model::{ConsoleState, PaneContent};

/// The one control table hover and press both walk; press maps it to an action, hover to a rect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    Tab(usize),
    Settings(PaneId, crate::settings::Target),
    Button(keys::Action),
    Gear,
    Title(PaneId),
    New(Option<String>),
    Search,
    Improve(PaneId, Option<yi_types::config::RewriteLength>),
    FilesRefresh,
    FilesCollapse,
    FilesClose,
    Fold(String),
    Session(usize),
    /// A tool card's session action row: the pane and the session to open.
    SessionOpen(PaneId, yi_tui::hits::SessionAction),
    Offer(PaneId, yi_tui::hits::OfferAction),
    /// A chat pane's run chip: the answer cell and the ordinal of the shell block it stands for.
    Run(PaneId, usize, usize),
    /// A chat pane's roster row: the pane it is drawn in and the subagent it opens.
    Child(PaneId, String),
    ChildClose(PaneId),
    /// An editor panel's tab, and its ✕: the panel and the tab's place in the strip.
    EditorTab(PaneId, usize),
    /// A scope chip or file row in a review pane's pinned header.
    Review(PaneId, crate::panes::ReviewPick),
    /// A change listed in an open timeline.
    Past(PaneId, usize),
    /// A list's name or a row in a lists pane.
    Record(PaneId, crate::records::Pick),
    EditorClose(PaneId, usize),
    /// A search pane's field, switch, tick or line.
    Finder(PaneId, crate::search_view::Spot),
    /// A Tests pane's button, row or sign.
    Tests(PaneId, crate::tests_view::Spot),
    /// The sign before a test in an open file, by the test's place among them.
    Sign(PaneId, usize),
    /// A notebook row that says the view was cut: the pane whose press shows every row.
    Cut(PaneId),
    /// A debugger's control or row.
    Debug(PaneId, crate::debugger::Press),
    /// A chat pane's completion row. A press inserts that row.
    Assist(PaneId, usize),
}
/// Every pane the last frame drew, in draw order: the ids the offer passes and the snap zone walk.
pub(crate) fn drawn(app: &App) -> Vec<PaneId> {
    app.hits
        .as_ref()
        .map(|hits| hits.panes.iter().map(|(id, _)| *id).collect())
        .unwrap_or_default()
}

/// Each control an offer pass found is a control the press and the hover walk.
pub(crate) fn offer(app: &mut App, found: Vec<(Rect, Hit)>) {
    if let Some(hits) = app.hits.as_mut() {
        hits.controls.extend(found);
    }
}

/// Each run chip a chat pane drew this frame is a control the press and the hover walk.
pub(crate) fn offer_chat(app: &mut App, pane: PaneId, found: yi_tui::hits::ChatHits) {
    let runs = found
        .runs
        .into_iter()
        .map(|(rect, cell, ordinal)| (rect, Hit::Run(pane, cell, ordinal)));
    let improve = found
        .improve
        .into_iter()
        .map(|(rect, position)| (rect, Hit::Improve(pane, position)));
    let sessions = found
        .sessions
        .into_iter()
        .map(|(rect, action)| (rect, Hit::SessionOpen(pane, action)));
    let offers = found
        .offers
        .into_iter()
        .map(|(rect, action)| (rect, Hit::Offer(pane, action)));
    let children = found
        .children
        .into_iter()
        .map(|(rect, child)| (rect, Hit::Child(pane, child)));
    let close = found.close.map(|rect| (rect, Hit::ChildClose(pane)));
    offer(
        app,
        runs.chain(improve)
            .chain(sessions)
            .chain(offers)
            .chain(children)
            .chain(close)
            .collect(),
    );
}
/// Each row of a notebook's drawn lines that says the view was cut, and where it stands.
pub(crate) fn notebook_cuts(
    state: &ConsoleState,
    pane: PaneId,
    inner: Rect,
    lines: &[Line<'static>],
) -> Vec<(Rect, Hit)> {
    let drawn = matches!(
        state.panes.get(&pane).map(|pane| &pane.content),
        Some(PaneContent::Notebook { .. })
    );
    lines
        .iter()
        .enumerate()
        .filter(|(_, row)| drawn && crate::panes::is_cut(row))
        .map(|(at, _)| {
            let y = inner
                .top()
                .saturating_add(u16::try_from(at).unwrap_or(u16::MAX));
            (Rect::new(inner.x, y, inner.width, 1), Hit::Cut(pane))
        })
        .collect()
}
