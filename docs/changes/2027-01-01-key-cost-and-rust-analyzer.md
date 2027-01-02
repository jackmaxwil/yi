---
version: 0.1664.0
issue: Refs #2507
raise: tests +14
cut: crates/cli/tests/console_editor.rs | assert!(*least < Duration::from_millis(16), "{before:?}: {spent:?}"); | a limit on the clock fails on a busy machine; the key is now held to 8 times a short file's
---
**Two checks on main that failed for the machine's sake.** The test that holds a key in the largest
file to a cost now types the same key in a short file in turn, counts the thread's own time, and
allows the long one 8 times the short. It was held to 16 ms on the clock, and a busy forge took 17
to 27. The thread's own time against the same 16 ms was tried first and read 20 to 29 ms on a loaded
machine. The slowness the test was written for costs 70 times a short file's key.

The postmerge job installs rust-analyzer for its toolchain before the journeys. The image has only
rustup's stand-in for it, which two journeys took for the server.
