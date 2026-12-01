---
version: 0.1177.0
issue: Closes #2491
raise: crate runtime +16, comments +1
cut: none crates/runtime/src/local/tests.rs
---
The llama.cpp engine tests build only where llama.cpp pins a release. It pins only macOS arm64, so on the Linux test runner `Plugin::program` has no path and the tests' fake llama-server had nowhere to sit: since the local engines landed, every test lane failed with `no pinned path`. The four tests that need that program, and their fake-server helpers, now live in one module compiled only on macOS arm64, so elsewhere they are absent rather than passing with nothing asserted. The Splash, unknown-engine and declared-provider checks stay outside it and run on every platform.
