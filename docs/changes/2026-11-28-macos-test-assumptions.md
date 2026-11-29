---
issue: Closes #2435
raise: crate tools +2, tests +19
cut: none crates/runtime/tests/tree_verbs.rs
cut: none crates/tools/tests/sandbox.rs
cut: none crates/runtime/tests/kernel_sandbox.rs
---
Eight tests assumed Linux or a short temp path and failed on a macOS dev machine at the fork point. None was a product bug. Each now states its premise: the two container-sweep tests are `cfg(target_os = "linux")` because the sweep reads `/proc`; the tree-fold test starts its detached job with perl's `setsid` since macOS has no `setsid` command; the console daemon helper binds its socket under `/tmp` so a long test name cannot pass the 104-byte `sun_path`; the sandbox network test does the same for its unix socket; the loopback ping test skips when the machine cannot ping loopback even unsandboxed; and the two kernel-sandbox tests accept the wall's real refusals (`rlm.put` words its denial, and a planted link makes the next boot refuse with "is a link or not a directory", which also grants nothing).
