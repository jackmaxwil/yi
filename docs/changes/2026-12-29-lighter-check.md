---
version: 0.1662.0
decisions: D991
issue: Closes #3328
raise: crate runtime +42
shares: #3314 both change docs/FORGE.md, in different sections
shares: #3284 both change docs/YI_DESIGN.md, in different sections
cut: scripts/test_tmp.sh | trap 'rm -rf "$tmp"' EXIT | scripts/test_tmp.pl does the same for a quarter of the CPU
cut: none crates/runtime/tests/lanes.rs
cut: none crates/permission/tests/decide.rs
cut: none crates/permission/tests/streamline.rs
cut: none crates/runtime/tests/commit.rs
cut: none crates/runtime/tests/wall_trees.rs
cut: none justfile
cut: none scripts/guardrails/check_guardrails.sh
cut: none crates/runtime/tests/plan_journal.rs
cut: crates/runtime/tests/tree_verbs.rs | async fn a_fold_discards_a_tree_whose_job_the_kill_reaches() -> TestResult { | the fold's 250 ms is shorter than a loaded Mac's process list, so it failed 22 of 24 times in parallel; the discard under it is tested in handback.rs with a minute, and no test folds through tree.merge with a live job
cut: none crates/cli/tests/launch_wall.rs
cut: none crates/tools/tests/sandbox.rs
decision: Off the forge, `just check` runs what the branch's changes can turn red, and the forge runs everything: done is a green local check, then a green forge | One check was two CPU-hours from cold, most of it work the change could not reach and the forge does again; four at once put this Mac at load 300 | `GATE_ALL=1 just check`, or return True from `local_scope.everything`
---

**A check runs what the branch can turn red.** Off the forge, `just check` lints the crates the branch
changed, runs the tests that name what changed, and runs a tool's own tests when that tool changed. It says
what it left out. The forge still runs everything, and `just check-all` does so here. `just nightly` runs it
over `main` on a Mac, which no forge runner is.

A commit checks format and reads the sources; it compiles nothing.

**Compilers over the whole machine are bounded** at one a core, however many checks run at once. A
worktree's first check starts from a copy-on-write clone of the nearest worktree's build.

**Each test's private temp folder costs 8 ms of CPU, not 30**, over 7,711 tests. Git's background upkeep is
off in the suite's home. The permission tests' made-up home left `/home`, which macOS hands to its
automounter: the slowest went from 37 seconds to under one.

**The heaviest tests cost less.** The lane, commit, sandbox and launch-wall tests share one repository or one
sandboxed run where each built its own: 263 lane, commit, sandbox and launch tests where there were 310, with every
folded test's assertions moved and seen red. Eight tests that waited on real time or wrote thousands of
records reach the same limits in a fraction of it.
