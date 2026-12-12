use ratatui::layout::Rect;

use crate::app::App;
use crate::keys;
use crate::layout::PaneId;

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
    /// An editor panel's tab, and its ✕: the panel and the tab's place in the strip.
    EditorTab(PaneId, usize),
    /// A scope chip or file row in a review pane's pinned header.
    Review(PaneId, crate::panes::ReviewPick),
    EditorClose(PaneId, usize),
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
    offer(
        app,
        runs.chain(improve)
            .chain(sessions)
            .chain(offers)
            .chain(children)
            .collect(),
    );
}
