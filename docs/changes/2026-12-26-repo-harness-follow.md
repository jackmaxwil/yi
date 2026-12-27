---
version: 0.1612.0
issue: Closes #3249
growth: +617 nested instruction walk, clear-rule refuse, discovered gate bind, and stop until that gate exits 0; weighed keeping load-only prompt text and leaving nested files and skips to the model, which the before drive showed misses nested rules, lands a forbidden write, and accepts done with the repo check unrun
raise: tests +290, crate runtime +617
ledger+: extension system + yard + native voice/method | nested instruction files load on first touch, a clear repo rule refuses the matching call, and done waits for the discovered gate (`harness::nested_instruction`, `harness::clear_skip`, `harness::repo_gate_stop`)
cut: none crates/runtime/src/ext/project.rs
shares: #3218 both change session.rs and wiring.rs; this branch adds harness stop wrapping, #3218 keeps the final answer after a late job
shares: #3141 both change cli main, runtime lib session tools wiring and integration tests; this branch follows the repo harness, #3141 imports shared language intelligence
---

Yi now follows the attached repository's harness. It loads nested `AGENTS.md` and `CLAUDE.md` when a file in that directory is touched, refuses a clear skip, binds the repo's own check when `check.gate` is unset, and refuses done until that check has exited 0 since the last edit. A silent repo follows the existing code, then portable core practice. Yi writes a harness only after the user asks and accepts.
