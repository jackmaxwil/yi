//! What this pane says while it knows of no debugger, as data.

use crate::copy::empty::{SERVER, said};
use yd_ui::states::status::Words;

/// What the pane says while it knows of no debugger.
pub const WORDS: Words = Words {
    loading: said("Asking how the debugger stands", "", None),
    empty: said(
        "No chat is open",
        "A program is debugged in the folder of a chat.",
        None,
    ),
    ..SERVER
};
