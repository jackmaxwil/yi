---
version: 0.1577.0
decisions: D919
issue: Refs #1719
decision: The working tab mark is `○ ◎ ◉ ◎`, one step per 250 ms, in place of the four circles `◌ ◍ ◉ ◍` | at tab size the mark is a few pixels of one grey, where a hollow ring reads as dust and a disc that fills and opens still carries weight, and the fill is the language the orb's own depth shading uses | the revert is one table in `crates/tui/src/motion.rs`, four characters either way
ledger~: terminal tab title | ◌ ◍ ◉ ◍ | ○ ◎ ◉ ◎
raise: crate tui +10, tests +22
---
The tab mark fills and opens instead of breathing hollow. `○ ◎ ◉ ◎`, one frame per 250 ms, so the turn is the same second as before and the rest of the title is untouched: the same `TabMark` table, the same `!` for attention and `>` for ready, the same label, and no change to when the title is written or how often the loop wakes.
The four frames now live in one table, `TAB_MARK_FRAMES`, read by `tab_title_pulse` the way `PULSE_FRAMES` is read by `pulse_frame`, so the frames are a value rather than four arms of a match, and a width invariant test holds every frame to one cell so the centred label can never shift. Seen at real size in Ghostty 1.4, the hollow set read as faint specks against the near-black bar, and the concentric set reads as a disc.
