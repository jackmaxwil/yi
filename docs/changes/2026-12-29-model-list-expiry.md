---
version: 0.1661.0
issue: 3326
cut: none crates/runtime/src/discover.rs
raise: crate runtime +145, tests +108, comments +1
ledger+: lyber provider | a fetched list is asked for again after ten minutes, and a failed re-fetch keeps it
---
A fetched model list (Lyber's, or a custom provider's with no `models`) was kept until the process
exited, so a daemon or an open TUI never showed a model the provider added. It is now asked for
again once it is ten minutes old, on the next use; the old list is served meanwhile and kept when
the re-fetch fails.
