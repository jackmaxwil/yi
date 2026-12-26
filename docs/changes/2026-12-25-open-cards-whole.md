---
version: 0.1605.0
issue: Closes #3234
shares: #3218 both edit crates/tui/src/transcript.rs: #3218 changes the answer's tracking near line 510, this branch the result rows above line 180, so git merges them unaided
shares: #3141 both edit crates/tui/src/waitcard.rs: #3141 moves the plural helper, this branch changes two calls that keep a job's output, so git merges them unaided
cut: none crates/tui/src/app/steps.rs
cut: none crates/tui/src/cell.rs
cut: none crates/tui/src/transcript.rs
cut: none crates/tui/tests/cards.rs
cut: crates/tui/src/citations.rs | const EXPLORED_CAP: usize = 32; | an opened run of reads lists every call: a press that opens it must not leave a second count nothing opens
raise: tests +62, comments +3, crate tui +22
ledger~: TUI | opens that one cell whole where it stands | opens that one cell, or a run of reads, whole where it stands
---
Opening a tool card now shows everything it hid. A shell card kept only the few lines the tool had picked for it, so a press on "… 36 more lines" opened the card onto the same lines and the same count. Any other result over 120 lines lost its middle the same way. A card now keeps the result's own lines, up to 6,000, and picks the folded few from them when it draws.

An opened card also drew its first line twice: once as the call's summary and once as the output's first row. It is drawn once.

A press on the one-line run of reads and searches opens it into its list of calls, and that list is no longer cut at 32.
