//! Empty, loading, offline and error states of this pane: its words, as data.

use crate::copy::empty::said;
use yd_ui::states::status::Words;

/// What the pane says of its agents when it has none to show.
pub const WORDS: Words = Words {
    loading: said("Loading the agents", "", None),
    empty: said(
        "This chat hasn't started any agents",
        "Ask Yi to start one for a task, and it shows here.",
        Some(crate::starts::START_AGENT),
    ),
    offline: said(
        "The agents cannot be reached",
        "They show again once Yi is back.",
        None,
    ),
    error: said(
        "The agents could not load",
        "Open the thread again once Yi answers.",
        None,
    ),
};
