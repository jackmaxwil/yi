//! The approved picture: LIMIT found in four files, the README left out, and what follows it.
//! A recorded server answers what the app really asks, so the state is the reducer's.

use yd_core::ids::{Millis, ThreadId};
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::searches::{Query, SearchAct, SearchMsg, stand_in};
use yd_ui::pane::{SCENE_PANE, Scene, Stage};
use yd_ui::theme::scale::phone;
use yd_ui::win::Hub;

use super::State;
use crate::code_view::edit::scenes::{THREAD, listed};

pub const SCENES: &[Scene] = &[
    scene("search/chosen", chosen),
    scene("search/blank", listed),
    scene("search/replaced", |hub| {
        chosen(hub);
        told(hub, SearchAct::Replace);
    }),
    scene("search/changed", changed),
    scene("search/pattern", |hub| {
        listed(hub);
        told(
            hub,
            SearchAct::Want(Query {
                query: "(LIMIT".to_owned(),
                regex: true,
                ..Query::default()
            }),
        );
    }),
    scene("search/chosen-phone", |hub| {
        chosen(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
    scene("search/replaced-phone", |hub| {
        chosen(hub);
        told(hub, SearchAct::Replace);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
    scene("search/changed-phone", |hub| {
        changed(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    }),
];

const fn scene(name: &'static str, setup: fn(&mut Hub)) -> Scene {
    Scene {
        name,
        stage: Stage::Pane(PaneKind::Search),
        setup,
    }
}

/// Does `act`, waits as a person does and answers what was asked.
pub(super) fn told(hub: &mut Hub, act: SearchAct) {
    let act = SearchMsg::Act(ThreadId::new(THREAD), act);
    let mut effects = step(&mut hub.model, Msg::Search(act));
    let began = hub.model.now.0;
    for later in [1_000, 2_000] {
        let now = Msg::Search(SearchMsg::Now(Millis(began.saturating_add(later))));
        effects.extend(step(&mut hub.model, now));
        stand_in::answer(&mut hub.model, std::mem::take(&mut effects));
    }
}

pub(super) fn asked() -> Query {
    Query {
        query: "LIMIT".to_owned(),
        replace: Some("UPLOAD_LIMIT".to_owned()),
        exclude: "target, *.lock".to_owned(),
        case: true,
        word: true,
        ..Query::default()
    }
}

/// A line of a file was left out, and another program then wrote the file.
pub(super) fn changed(hub: &mut Hub) {
    chosen(hub);
    let again = |hub: &mut Hub, act| {
        let act = SearchMsg::Act(ThreadId::new(THREAD), act);
        let asked = step(&mut hub.model, Msg::Search(act));
        let due = Msg::Search(SearchMsg::Now(hub.model.now));
        let asked = [asked, step(&mut hub.model, due)].concat();
        stand_in::answer_moved(&mut hub.model, asked, "src/middleware/rate_limit.rs");
    };
    let line = SearchAct::Toggle("src/middleware/rate_limit.rs".to_owned(), Some(15));
    told(hub, line);
    again(hub, SearchAct::Again);
}

pub(super) fn chosen(hub: &mut Hub) {
    listed(hub);
    told(hub, SearchAct::Want(asked()));
    told(hub, SearchAct::Toggle("README.md".to_owned(), None));
    if let Some(state) = hub.panes.get_mut::<State>(Some(SCENE_PANE)) {
        state.picked = Some(("src/routes/upload.rs".to_owned(), 24));
    }
}
