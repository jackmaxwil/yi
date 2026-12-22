//! The phone's own pictures: New chat over the mockup's waiting threads, in a few themes.

use std::borrow::Cow;

use yd_core::ids::SettingKey;
use yd_core::msg::{Msg, step};
use yd_core::settings::schema::SettingValue;
use yd_core::settings::store::SettingsMsg;
use yd_panes::settings::pane::bind;
use yd_panes::themes::pane::THEME;
use yd_ui::grid_view::view::narrow;
use yd_ui::shown;
use yd_ui::win::Win;

use crate::root::MAIN;

/// An iPhone's notch and home bar, in points, as a scene poses them.
const INSETS: [f32; 4] = [59.0, 0.0, 34.0, 0.0];

/// A scene as Rune takes it: its name and what puts the window in it.
type Scene = (&'static str, fn(&mut Win));

pub const SCENES: &[Scene] = &[
    ("start/mockup", mockup),
    ("start/ink", ink),
    ("start/ember-sun", |win| themed(win, "ember-sun")),
    ("start/aurora-curtain", |win| themed(win, "aurora-curtain")),
    ("start/green-sun", |win| themed(win, "green-sun")),
    ("start/ocean-swirl", |win| themed(win, "ocean-swirl")),
    ("start/coral-swirl", |win| themed(win, "coral-swirl")),
];

/// New chat on the mockup's project, three threads waiting.
fn mockup(win: &mut Win) {
    crate::root::lock::scene(win);
    shown::choose(win, "/work/atlas-api".to_owned());
    if let Ok(mut hub) = win.hub.try_borrow_mut() {
        for scene in yd_panes::new_chat::view::SCENES {
            (scene.setup)(&mut hub);
        }
        narrow::set(&mut hub, MAIN, true);
        narrow::edit(&mut hub, MAIN, |one| one.insets = Some((INSETS, 0.0)));
    }
}

/// The mockup in Ink, a built-in theme of Desktop's, picked as Settings picks it.
fn ink(win: &mut Win) {
    themed(win, "ink");
}

/// The mockup in the built-in theme `id`, picked as Settings picks it once it lists them all.
fn themed(win: &mut Win, id: &'static str) {
    mockup(win);
    if let Ok(mut hub) = win.hub.try_borrow_mut() {
        bind::list_themes(&mut hub);
        let picked = SettingValue::Text(Cow::Borrowed(id));
        let set = SettingsMsg::Set(SettingKey::new(THEME), Some(picked));
        step(&mut hub.model, Msg::Settings(set));
        bind::theme(&mut hub);
    }
}
