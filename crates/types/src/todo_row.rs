//! The `[todo: …]` row a work call's result ends with: what that call moved in the list. The
//! runtime writes it and every client that draws plan steps reads it, so both live here.

use std::fmt;

/// How the row opens; a result's last line that starts so is this row.
pub const OPEN: &str = "[todo: ";
const LIST: &str = "Todos ";
const PROOF: &str = " · proof: ";
const TICKED: &str = " done by this call";
const CLOSED: &str = " done";
const RUNNING: &str = "now running: ";
const NEXT: &str = "next: ";

/// A todo and where it stands: `t2 "Commit the note" (2 of 3)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    /// The item's id, or its label where an old list minted none.
    pub id: String,
    pub label: String,
    /// Counted from one.
    pub at: usize,
    pub of: usize,
}

impl fmt::Display for Placed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { id, label, at, of } = self;
        write!(f, "{id} {label:?} ({at} of {of})")
    }
}

impl Placed {
    fn read(text: &str) -> Option<Self> {
        let (id, rest) = text.trim().split_once(" \"")?;
        let (label, place) = rest.rsplit_once("\" (")?;
        let (at, of) = place.strip_suffix(')')?.split_once(" of ")?;
        Some(Self {
            id: id.to_owned(),
            label: label.replace("\\\"", "\"").replace("\\\\", "\\"),
            at: at.parse().ok()?,
            of: of.parse().ok()?,
        })
    }
}

/// What one call moved. A row that only refuses (`t1 still running: …`) moves nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Moved {
    /// Closed as this call began, on an earlier call's output.
    pub closed: Option<String>,
    /// The line of output `closed` was closed on.
    pub proof: Option<String>,
    /// Closed by this call's own result.
    pub ticked: Option<String>,
    /// The item now running.
    pub open: Option<Placed>,
}

impl Moved {
    /// Reads a `todo` result's own rows (`Todos 1/5 · …`, `- [x] t1 …`, `- [>] t2 …`): `under`,
    /// the item the reader last saw in hand, is closed once the list shows another, or none.
    pub fn listed(text: &str, under: Option<&str>) -> Self {
        let mut moved = Self::default();
        let mut lines = text.lines();
        let Some(counts) = lines.next().and_then(|head| head.strip_prefix(LIST)) else {
            return moved;
        };
        let total = counts.split_once('/').map_or("", |(_, rest)| rest);
        let total = total.split(|c: char| !c.is_ascii_digit()).next();
        let total: usize = total.and_then(|total| total.parse().ok()).unwrap_or(0);
        let rows = lines.filter_map(|row| row.trim_start().strip_prefix("- ["));
        let mut seen = 0_usize;
        for row in rows {
            seen = seen.saturating_add(1);
            if let Some((id, label)) = row.strip_prefix(">] ").and_then(|it| it.split_once(' ')) {
                moved.open = Some(Placed {
                    id: id.to_owned(),
                    label: label.to_owned(),
                    at: seen,
                    of: total,
                });
            }
        }
        if let Some(open) = &mut moved.open {
            open.of = open.of.max(seen);
        }
        let stays = |under: &&str| moved.open.as_ref().is_some_and(|open| open.id == *under);
        moved.closed = under.filter(|under| !stays(under)).map(str::to_owned);
        moved
    }

    /// Reads a result's last line; any other line moves nothing.
    pub fn read(row: &str) -> Self {
        let mut moved = Self::default();
        let body = row.trim().strip_prefix(OPEN);
        let Some(body) = body.and_then(|rest| rest.strip_suffix(']')) else {
            return moved;
        };
        // Invariant: the proof is the row's last part, since a line of output may hold any text.
        let (body, proof) = match body.split_once(PROOF) {
            Some((body, proof)) => (body, Some(proof.to_owned())),
            None => (body, None),
        };
        moved.proof = proof;
        for part in body.split(" · ") {
            if let Some(id) = part.strip_suffix(TICKED) {
                moved.ticked = Some(id.to_owned());
            } else if let Some(id) = part.strip_suffix(CLOSED) {
                moved.closed = Some(id.to_owned());
            } else if let Some(rest) = part.strip_prefix(RUNNING).or(part.strip_prefix(NEXT)) {
                moved.open = Placed::read(rest);
            }
        }
        moved
    }
}
