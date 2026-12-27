---
version: 0.1486.0
issue: Refs #2951
shares: #2986 scripts/lane_scope.py: this branch narrows desktop_inputs and decide's desktop branch, #2986 the pass reuse after scope()
shares: #2989 scripts/lane_scope.py: this branch narrows desktop_inputs and decide's desktop branch, #2989 adds the crate narrowing before CASES; #2989's desktop crate set reads desktop_inputs, which this narrows
shares: #2990 scripts/lane_scope.py: this branch narrows desktop_inputs and adds refutes before selfcheck(), #2990 adds the draft hold before scope() and its refute at the same spot; whichever lands second keeps both statements
---
The desktop lane no longer runs for a change to another crate's tests. The app builds the library of each crate it reaches outside desktop/ (today crates/types and crates/browser), never that crate's tests, benches or examples. Before this change, `scripts/lane_scope.py` counted the whole crate directory as a desktop input, and it also scanned those test files for paths they name. So a change to crates/types/tests/, or to a file that only those tests read, ran the desktop lane. Two such paths were in the set, crates/runtime/src/todo/mod.rs and evals/fixtures/graph/structural.json, so a yi-runtime change to the todo module built and tested the whole app.

Now `desktop_inputs` scans an outside crate's Rust without its `tests/`, `benches/` and `examples/` directories, and `decide` ignores a changed path under those directories. desktop/ itself is still scanned whole, because the desktop lane runs desktop's own tests. Today the set is desktop, crates/types, crates/browser, Cargo.toml, .cargo, docs/ARCHITECTURE.md, scripts/architecture_version.rs, and the one TUI fixture that desktop's own scenes read.

As before, a PR runs the desktop lane only if it touches desktop/ or something the app builds from. That means the crates its manifests reach by path, followed transitively, the workspace manifest those crates inherit from, and the cargo config. A change to any other crate, such as yi-cli, yi-tui or yi-runtime, skips it. postmerge still runs `just desktop always` on every main commit.

Proofs: `lane_scope.py --selfcheck` gained three desktop cases. A desktop/ change runs the lane. An outside crate's own test file skips it, and so does a file only those tests name. There are also three refutes. Each one disables a rule in turn, and the selfcheck must then fail for that rule's reason. Without desktop/ as its own input, the desktop cases read skip. With no test directories excluded, both test cases read run. With every crate counted as an input, the unreached crate reads run.
