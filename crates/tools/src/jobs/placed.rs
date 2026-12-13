use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Where a microVM box answers: the program the host resolved, its loopback `serve` port and the
/// key only the host holds.
#[derive(Debug, Clone)]
pub struct PlacedBox {
    pub program: String,
    pub port: u16,
    pub key: String,
}

fn placed_boxes() -> &'static Mutex<HashMap<String, PlacedBox>> {
    static BOXES: OnceLock<Mutex<HashMap<String, PlacedBox>>> = OnceLock::new();
    BOXES.get_or_init(Mutex::default)
}

/// Invariant: a name here is a microVM box, so [`super::in_container`] runs its commands through that
/// box's `serve` and never through docker.
pub fn register_placed_box(name: &str, placed: PlacedBox) {
    if let Ok(mut boxes) = placed_boxes().lock() {
        boxes.insert(name.to_owned(), placed);
    }
}

pub fn unregister_placed_box(name: &str) {
    if let Ok(mut boxes) = placed_boxes().lock() {
        boxes.remove(name);
    }
}

pub(super) fn placed_box(name: &str) -> Option<PlacedBox> {
    placed_boxes().lock().ok()?.get(name).cloned()
}
