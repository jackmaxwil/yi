---
version: 0.1317.0
decisions: D806
issue: Closes #2681
cut: scripts/guardrails/check_startup.py | errs.append(f"{args}: {min_ms:.2f} ms > {max_ms} ms") | an over-budget startup reading blocked the gate, but under load the unchanged base binary misses the same budget, so it now warns
decision: the startup gate prints a reading over its budget as `warn startup (…) (warning only, not blocking)` and passes; a missing hyperfine, a hyperfine error and a missing or unknown budget entry still fail it, and its selfcheck refutes a mutant that makes an over-budget reading block (revises the done-bar rule that a red startup gate is a red startup gate) | on this Mac under load averages of 80 to 130 an interleaved hyperfine A/B read the base binary at 150, 273 and 238 ms and the head at 311, 279 and 169 ms against a 178 ms budget, so the base fails the same gate under the same load and the machine's load, not the change, decides the verdict; the owner ruled on 2026-12-06 that it warns | send the `over` list back into `errs` in `check_startup.py`'s `errors` and restore the done-bar sentence
shares: #2668 both edit docs/YI_DESIGN.md: this branch changes one paragraph under §18.6, #2668 edits the daemon ledger paragraph near line 1433; whichever lands second merges main
shares: #2666 both edit docs/YI_DESIGN.md: this branch changes one paragraph under §18.6, #2666 edits the session-format and provider paragraphs near lines 267 and 297; whichever lands second merges main
shares: #2660 both edit docs/YI_DESIGN.md: this branch changes one paragraph under §18.6, #2660 edits the extension, gc and advisor paragraphs near lines 395, 533 and 1323; whichever lands second merges main
shares: #2635 both edit scripts/guardrails/check_guardrails.sh: this branch changes one comment line beside the startup selfcheck, #2635 edits a line near line 215; whichever lands second merges main
shares: #2363 both edit scripts/guardrails/check_guardrails.sh: this branch changes one comment line beside the startup selfcheck, #2363 edits a line near line 191; whichever lands second merges main
---

The startup speed gate now reports a reading over its budget as a warning and no longer fails `just check`, because on a loaded machine the unchanged base binary misses the same budget. The measurement, the budget file and the report line stay; a missing hyperfine, a hyperfine error and a broken budget file still fail the gate.

The selfcheck's stand-in binary now sleeps 200 ms on its slow entry against a 100 ms budget, where it slept 20 ms against 10 ms: under a load average of 80 its fast entry, a shell script that only echoes, read 10.27 ms and the selfcheck saw two over-budget lines where it wanted one.
