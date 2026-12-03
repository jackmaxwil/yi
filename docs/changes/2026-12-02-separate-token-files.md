---
issue: 2538
raise: crate oauth +59, tests +36, comments +2
cut: none crates/oauth/src/store.rs
---
Two provider ids that differ only in punctuation, such as `gw.local` and `gw_local`, no longer share a stored key. A token file is now named by the id, kept as written, and each saved file records which provider it belongs to. A key saved earlier under the old rewritten name still loads and still logs out, as long as that file names no owner.
