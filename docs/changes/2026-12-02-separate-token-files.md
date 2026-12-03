---
version: 0.1242.0
issue: 2538
raise: crate oauth +23, tests +26
cut: none crates/oauth/src/store.rs
---
Two provider ids that differ only in punctuation, such as `gw.local` and `gw_local`, no longer share a stored key. A token file is now named by the id as written, with `%` and `/` escaped. A key saved earlier under a rewritten name is no longer read for the dotted id, because the file cannot say which of the two ids saved it: log in again, and `yi logout` with the old file's name removes it.
