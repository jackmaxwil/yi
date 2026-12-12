---
version: 0.1433.0
issue: Refs #1768
raise: comments +4, tests +36, crate tui +27
shares: #2891 both touch the TUI's app loop: this one the frame timer, that one the row drop clock
ledger+: TUI | a compaction a person asked for with no turn running draws its own working row until it ends, naming the tokens and the seconds, and that row offers no interrupt hint, which no key can act on there
cut: crates/tui/src/app/working.rs | the second wait-to-state match inside orb_state | one wait_state() now feeds both the in-turn state and the off-turn condensing check, so the two can never disagree
cut: crates/tui/tests/waits.rs | the idle() builder the new tests copied beside running() | common::app() builds that same app, so the wait tests name the one helper the rest of the suite uses
---
`/compact` in an idle session drew nothing until it finished: the session reports its wait from the first moment, but the display gated the working row on a turn running, so a slow compaction read as a command that was dropped. The row a compaction inside a turn already used (`Condensing · N tokens · s`) now appears for the manual one too, with the frame timer that makes its seconds tick and the window title timing that work rather than the turn before it.

The hint is the row's other half: `[esc] interrupt` is printed only while a turn runs, since Esc arms a stop for a turn and does nothing to a compaction outside one.
