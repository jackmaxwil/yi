---
version: 0.1149.0
issue: Closes #2435
cut: none crates/runtime/tests/tree_verbs.rs
cut: none crates/tools/tests/sandbox.rs
cut: none crates/runtime/tests/kernel_sandbox.rs
raise: crate tools +2, tests +8
---
Eight tests assumed Linux or a short temp path and failed on a macOS dev machine at the fork point. None was a product bug. Each now states its premise: the two container-sweep tests are `cfg(target_os = "linux")` because the sweep reads `/proc`; the tree-fold test starts its detached job with perl's `setsid` since macOS has no `setsid` command; the sandbox network test binds its unix socket under `/tmp` so a long test name cannot pass the 104-byte `sun_path`; the console daemon helper keeps `yi.sock` in its scratch directory, and its long-named callers still need shorter directories to stay under that limit; the loopback ping test has no skip and runs its sandboxed ping; the planted-link kernel test keeps its original stdout assertion; and the `rlm.put` test accepts the wall's own wording for its denial.
