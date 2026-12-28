//! Empty, loading, offline and error states of this pane: its words, as data.

use crate::copy::empty::said;
use yd_ui::states::status::Words;

/// What the pane says of its language servers when it has none to show.
pub const WORDS: Words = Words {
    loading: said("Starting the language servers", "", None),
    empty: said(
        "No language servers",
        "A server starts when a file of its language opens.",
        None,
    ),
    offline: said(
        "The language servers have stopped",
        "Restart all starts them again.",
        None,
    ),
    error: said(
        "A language server failed",
        "Restart all starts it again; its log says why.",
        None,
    ),
};

/// The problems list with no file in front whose help could say more. It knows only that no row
/// came, never that there is nothing wrong.
pub const NO_PROBLEMS: Words = Words {
    loading: said("Waiting for the servers' problems", "", None),
    empty: said("No problems reported", "", None),
    offline: said("No problems reported", "", None),
    error: said("No problems reported", "", None),
};
