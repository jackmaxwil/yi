//! A file's timeline, wide and on a phone, for a deleted file, from an older server, and who
//! wrote a line: the server's recorded answers through the app's own asks.

use yd_core::ids::Millis;
use yd_core::msg::{Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::past::{Against, PastAct, stand_in};
use yd_ui::pane::{SCENE_PANE, Scene, Stage};
use yd_ui::theme::scale::phone;
use yd_ui::win::Hub;

use super::super::edit::Editor;
use super::super::edit::scenes::{opened, shown_file};

/// Four minutes after the last change recorded.
const NOW: Millis = Millis(1_798_136_114_469);

pub(in crate::code_view) const SCENES: &[Scene; 8] = &[
    scene("code/timeline", |hub| told(hub, &[PastAct::Open])),
    scene("code/timeline-now", |hub| {
        let now = PastAct::Compare(Against::Now);
        told(hub, &[PastAct::Open, PastAct::Pick(3), now]);
    }),
    scene("code/timeline-phone", |hub| {
        told(hub, &[PastAct::Open]);
        small(hub, false);
    }),
    scene("code/timeline-change-phone", |hub| {
        told(hub, &[PastAct::Open, PastAct::Pick(1)]);
        small(hub, true);
    }),
    scene("code/timeline-renamed", renamed),
    scene("code/timeline-renamed-phone", |hub| {
        renamed(hub);
        small(hub, true);
    }),
    scene("code/who-wrote", |hub| told(hub, &[PastAct::Who(1)])),
    scene("code/who-wrote-phone", |hub| {
        told(hub, &[PastAct::Who(1)]);
        small(hub, false);
    }),
];

const fn scene(name: &'static str, setup: fn(&mut Hub)) -> Scene {
    Scene {
        name,
        stage: Stage::Pane(PaneKind::Code),
        setup,
    }
}

fn told(hub: &mut Hub, acts: &[PastAct]) {
    opened(hub, stand_in::TEXT);
    hub.model.now = NOW;
    for act in acts {
        let asks = step(&mut hub.model, Msg::Past(shown_file(), act.clone()));
        stand_in::answers(&mut hub.model, asks);
    }
}

fn renamed(hub: &mut Hub) {
    opened(hub, stand_in::TEXT);
    let asks = step(&mut hub.model, Msg::Past(shown_file(), PastAct::Open));
    stand_in::answers_from(stand_in::RENAMED, &mut hub.model, asks);
    let past = hub.model.wire.pasts.get(&shown_file());
    let newest = past
        .and_then(|open| open.past.rows().first())
        .map(|row| row.at);
    hub.model.now = Millis(newest.unwrap_or_default().saturating_add(240_000));
}

fn small(hub: &mut Hub, change: bool) {
    hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    if let Some(editor) = hub.panes.get_mut::<Editor>(Some(SCENE_PANE)) {
        editor.look = change;
    }
}
