---
version: 0.1445.0
raise: tests +8
shares: #2945 main's gate (test) is red from two causes and stops at its first failure, so this branch carries #2945's ACP fix to let the gate go green
---
The failed-save drive test no longer waits for a sandbox escalation prompt on Linux. Only the macOS sandbox refuses the session-file swap and asks to run it outside; elsewhere the swap just runs, so the drive now goes straight from the first approval to the row that says the save failed. The macOS script is unchanged.

This branch also carries the fix from #2945 (five ACP protocol tests that hold a turn open now spawn with `--yolo`), merged in so the gate can pass; see docs/changes/2026-12-12-acp-hold-tests-run-bash.md.

It also corrects two family tests and the shared levers fixtures (`evals/levers/default.json`, `levers.json`) that still said the 300 s stuck-idle notice after 27304355e raised `STUCK_IDLE_MS` to 960 s; they failed on main itself and held the gate (test) job red.
