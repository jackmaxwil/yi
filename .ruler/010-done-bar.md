# Declaring work ready

"Done" means all of the following, in order. A passing test suite is
necessary, not sufficient.

1. Build succeeds and the focused tests for the changed path pass.
2. `just check` is green — and every gate is judged by its exit code, never by
   piped output: `cargo test | grep ...` reports grep's exit, not the tests'.
   Chains that swallowed a failing gate have shipped broken commits in this
   repo before. `just check` runs fmt, clippy, the guardrails *and* the test
   suite, so `guardrails: all green` in a grep is not the gate: read `$?`.
   `just test` runs the suite with HOME at the worktree's `target/yi-home`, deleted with the
   worktree; a hand-run `cargo test` or `yi` drive goes through `scripts/wt_home.sh` the same way.
3. For behavior changes, run the real binary. Offline:
   `./target/debug/yi ask --model faux/faux-1 "<prompt>"` (add `--json` for
   the event stream). Size or startup claims use the dist profile
   (`cargo build --profile dist -p yi-cli`), never debug.
4. Name each failure exactly; never soften an error you have not fixed. Its exact text goes in
   saved work (a PR, commit, issue or report to another agent) and to a user who asks for it.

To learn whether a test fails without your change, run `just baseline '<nextest filterset>'`: it runs the fork point in a throwaway worktree, never a stash.

Misdiagnosis defaults: a gate that turns red after your change was broken by
your change — fix the code, never the baseline. The wall-clock gate is the
exception: `startup` prints an over-budget reading as a warning and does not
block, because on a loaded machine the base binary misses the same budget, so
the load decides it, not the change. A startup claim still needs an idle
dist-profile A/B against the fork point. If a
stale-cache explanation tempts you, `touch` the crate's lib.rs and rerun before
believing it. Ratchet growth is intentional only as a `raise:` line in the change file, or for
the stored baselines as `--update` in its own commit.

## Live binary

Rebuild only when a Rust change affects the binary and you need to run it; batch
edits and rebuild once. Docs, change files, and test-only edits need no build.

- `just dev` rebuilds the debug binary, swaps the running root worker to it, and
  starts it while the daemon and console stay up.
- To refresh the installed binary, run `scripts/build_dist.sh --bin yi`, write
  the new file beside the installed one and `mv` it into place, then `yi worker
  replace`. Never copy over a running `yi`.
- Validation is `just check` and `just test`; no install or daemon swap.
