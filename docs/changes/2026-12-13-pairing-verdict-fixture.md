---
version: 0.1471.0
issue: Closes #2978
shares: #2866 both edit crates/acp/src/pair/replay.rs: this branch points FIXTURE at the verdict fixture so main is green, #2866 points it at its SPAKE2 v4 fixture, which it re-records with the verdict frame when it merges main
shares: #2943 both edit crates/acp/src/pair/replay.rs: this branch points FIXTURE at the verdict fixture, #2943 is stacked on #2866 and takes #2866's line when it merges
---
`crates/types/tests/fixtures/pairing-channel-v1-verdict.json` records the pairing and connect of `pairing-channel-v1.json` with the host's final verdict frame, the empty Noise transport message the host sends after it saves the client's pin, as the last pairing frame. `pair::replay` checks the channel against it; v1, recorded before the verdict frame existed, is kept as written.
