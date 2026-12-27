//! Empty, loading, offline and error states of this pane: its words, as data.

use crate::copy::empty::said;
use yd_ui::states::status::Words;

/// What the pane says of its hosts when it has none to show.
pub const WORDS: Words = Words {
    loading: said("Reading the hosts", "", None),
    empty: said(
        "No boxes yet",
        "A box a Yi session starts shows here, under the machine it runs on.",
        None,
    ),
    offline: said(
        "No place directory",
        "Start a box from a Yi session and this list fills.",
        None,
    ),
    error: said(
        "The hosts did not answer",
        "Check that HOME is set; the list fills when the files can be read.",
        None,
    ),
};
