//! What a question to a language server is called, and what its answer leaves unsaid.

use super::text::shifted;
use super::{Ask, Found};
use crate::draft::Splice;

pub(super) const UNCHANGED: &str = "Not connected, so nothing was changed.";

impl Ask {
    pub(super) fn operation(&self) -> &'static str {
        match self {
            Self::Problems => "diagnostics",
            Self::Complete(_) => "completion",
            Self::Rest(_) | Self::Fix(_) => "resolve",
            Self::Signature(_) => "signature",
            Self::Hints => "hints",
            Self::Hover | Self::Point => "hover",
            Self::Definition => "definition",
            Self::References => "references",
            Self::Rename(_) => "rename",
            Self::Fixes => "codeActions",
            Self::Format(_) => "format",
            Self::Outline => "outline",
            Self::Symbols(_) => "symbols",
            Self::Trust(_) => "trust",
            Self::Restart => "restart",
        }
    }

    /// Whether a person waits for it; the rest is asked as they type and look.
    pub(super) fn by_hand(&self) -> bool {
        !matches!(
            self,
            Self::Problems
                | Self::Complete(_)
                | Self::Rest(..)
                | Self::Signature(_)
                | Self::Hints
                | Self::Point
        )
    }

    /// Whether its answer moves the caret, takes the keys or opens over the text.
    pub(super) fn interrupts(&self) -> bool {
        matches!(
            self,
            Self::Hover | Self::Definition | Self::References | Self::Outline | Self::Fixes
        )
    }

    /// What is said of it where it cannot be sent.
    pub(super) fn unsent(&self) -> &'static str {
        match self {
            Self::Trust(_) | Self::Restart => UNCHANGED,
            ask if ask.changes() => UNCHANGED,
            _ => "Not connected, so nothing was asked.",
        }
    }

    /// This question about the byte `at` once `splice` was made: one about a selection ends where
    /// its words do now. No place is left where the change went through it.
    pub(super) fn after(self, at: usize, splice: &Splice) -> (Self, Option<usize>) {
        let end = match self {
            Self::Format(Some(end)) => end.max(at),
            _ => at,
        };
        match (self, shifted(&(at..end), splice)) {
            (Self::Format(Some(_)), Some(now)) => (Self::Format(Some(now.end)), Some(now.start)),
            (ask, now) => (ask, now.map(|now| now.start)),
        }
    }

    /// Whether its answer goes into the text.
    pub(super) fn changes(&self) -> bool {
        matches!(
            self,
            Self::Complete(_) | Self::Rename(_) | Self::Fixes | Self::Fix(_) | Self::Format(_)
        )
    }

    /// What an empty answer means.
    pub fn none(&self) -> &'static str {
        match self {
            Self::Hover => "Nothing is known about this.",
            Self::Definition => "No definition found.",
            Self::References => "No references found.",
            Self::Rename(_) => "This cannot be renamed.",
            Self::Fixes | Self::Fix(_) => "No quick fix here.",
            Self::Format(_) => "Already formatted.",
            Self::Outline | Self::Symbols(_) => "No symbols found.",
            Self::Problems => "No problems in this file.",
            _ => "",
        }
    }
}

impl Found {
    /// What the host or an app that draws `most` rows leaves out of the list, in words.
    pub fn cut(&self, most: usize) -> Option<String> {
        let kept = self.items.len().min(most);
        let all = self
            .total
            .or_else(|| u64::try_from(self.items.len()).ok())?;
        if u64::try_from(kept).ok()? >= all {
            return None;
        }
        let (what, rest) = match self.ask {
            Ask::Symbols(_) => ("symbols", "type more of the name for the others"),
            Ask::Outline => ("symbols", "Go to Symbol finds the others by name"),
            Ask::References => ("references", "Search finds the others as text"),
            Ask::Problems => ("problems", "the others come as these are fixed"),
            _ => ("places", "Search finds the others as text"),
        };
        Some(format!(
            "[…] {kept} of {all} {what} shown (limit {kept}); {rest}"
        ))
    }
}
