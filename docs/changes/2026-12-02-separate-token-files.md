---
issue: 2538
cut: none crates/oauth/src/store.rs
raise: crate oauth +71, tests +48, comments +2
---
Two provider ids that differ only in punctuation, such as `gw.local` and `gw_local`, no longer share a stored key. A token file is now named by the id, kept as written, and each saved file records which provider it belongs to. A key saved earlier under the old rewritten name still loads and still logs out, as long as that file names no owner.
