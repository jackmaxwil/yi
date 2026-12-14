//! Until a face or the passcode opens it, the window shows only the lock, so nothing can be
//! typed, pressed or sent. It shuts as the app opens and stops being active (the switcher too).

use rune::{El, Tx, UserPresenceError, UserPresenceOptions, col, row, text};
use yd_ui::theme::look::{BODY, colour};
use yd_ui::win::{Hub, Win};

/// What the system prompt says under the app's name (Face ID shows its own words instead).
const REASON: &str = "Unlock Yi";

#[derive(Debug, Default, PartialEq, Eq)]
enum Lock {
    /// Ask once the app is shown and active: it just opened, or came back.
    #[default]
    Due,
    /// The system's check for this attempt is up; only its answer moves the lock.
    Asking(u64),
    /// The check did not pass, for this reason; Unlock asks again.
    Shut(UserPresenceError),
    Open,
}

#[derive(Debug, Default)]
struct Gate {
    lock: Lock,
    asked: u64,
    /// Invariant: at most one attempt the toolkit has not answered yet, since it refuses a
    /// second request while one is up, in its own words.
    up: Option<u64>,
    /// The app is inactive (Rune's window focus): the system cancels a check asked before it.
    inactive: bool,
}

/// Whether the window may show the app. A window that never set its lock is shut.
pub fn open(win: &Win) -> bool {
    win.local
        .get::<Gate>(None)
        .is_some_and(|gate| gate.lock == Lock::Open)
}

/// Opens the lock with no check, for a scene's picture. Invariant: a scene runs headless, where
/// the app joins no host (`setup` is the native app's alone), so only the scene's rows show.
pub fn scene(win: &mut Win) {
    if let Some(gate) = win.local.get_mut::<Gate>(None) {
        gate.lock = Lock::Open;
    }
}

/// Asks once the app is shown and active while the lock is due; true when it asked.
pub fn poll(win: &mut Win, tx: &mut Tx) -> bool {
    let due = win
        .local
        .get_mut::<Gate>(None)
        .is_some_and(|gate| gate.lock == Lock::Due && !gate.inactive && gate.up.is_none());
    let asks = due && tx.window_visible();
    if asks {
        ask(win, tx);
    }
    asks
}

/// `App::on_visibility`: going away shuts the lock, and an answer still to come counts for
/// nothing, so coming back asks again.
pub fn away(win: &mut Win, visible: bool, _: &mut Tx) {
    if let (false, Some(gate)) = (visible, win.local.get_mut::<Gate>(None)) {
        gate.lock = Lock::Due;
    }
}

/// `App::on_focus`, which Rune calls as iOS makes the app inactive or active: an open app
/// shuts. A check that is up stays, since its own sheet makes the app inactive.
pub fn active(win: &mut Win, active: bool, _: &mut Tx) {
    let Some(gate) = win.local.get_mut::<Gate>(None) else {
        return;
    };
    gate.inactive = !active;
    if !active && gate.lock == Lock::Open {
        gate.lock = Lock::Due;
    }
}

fn ask(win: &mut Win, tx: &mut Tx) {
    let Some(gate) = win.local.get_mut::<Gate>(None) else {
        return;
    };
    if gate.up.is_some() {
        return;
    }
    gate.asked = gate.asked.wrapping_add(1);
    let attempt = gate.asked;
    gate.lock = Lock::Asking(attempt);
    gate.up = Some(attempt);
    tx.request_user_presence(
        UserPresenceOptions::new(REASON),
        move |win: &mut Win, said, _| {
            let Some(gate) = win.local.get_mut::<Gate>(None) else {
                return;
            };
            if gate.up == Some(attempt) {
                gate.up = None;
            }
            if gate.lock == Lock::Asking(attempt) {
                // Invariant: only a passed check opens; unavailable and not enrolled stay shut.
                gate.lock = said.map_or_else(Lock::Shut, |()| Lock::Open);
            }
        },
    );
}

/// What a person can do about a check that did not pass.
fn why(error: &UserPresenceError) -> String {
    match error {
        UserPresenceError::Cancelled => "Unlock to go on.".to_owned(),
        UserPresenceError::Unavailable => "This build of Yi cannot ask for Face ID.".to_owned(),
        UserPresenceError::NotEnrolled => "Set a passcode on this phone to use Yi.".to_owned(),
        UserPresenceError::LockedOut => {
            "Face ID is locked. Unlock the phone with its passcode, then come back to Yi."
                .to_owned()
        }
        other => other.to_string(),
    }
}

/// The window's whole body while the lock is shut: why, and the way to ask again.
pub fn view(win: &Win, hub: &Hub) -> El {
    let tokens = &hub.model.tokens;
    let shut = win
        .local
        .get::<Gate>(None)
        .and_then(|gate| match &gate.lock {
            Lock::Shut(error) => Some(error),
            Lock::Due | Lock::Asking(_) | Lock::Open => None,
        });
    let unlock = row()
        .key("phone.unlock")
        .label("Unlock")
        .h(44.0)
        .px(16.0)
        .center_y()
        .on_press_tx(ask)
        .child(text("Unlock").font(BODY).color(colour(tokens.fg)));
    let words = col()
        .items_center()
        .gap(12.0)
        .child(text("Yi is locked").font(BODY).color(colour(tokens.fg)));
    let words = match shut {
        Some(error) => words
            .child(text(why(error)).font(BODY).color(colour(tokens.dim)))
            .child(unlock),
        None => words,
    };
    col()
        .key("phone.lock")
        .w_full()
        .h_full()
        .center()
        .child(words)
}
