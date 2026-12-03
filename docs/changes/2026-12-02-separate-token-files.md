---
issue: 2538
cut: none crates/oauth/src/store.rs
raise: crate oauth +186, crate types +2, tests +153
---
Two provider ids that differ only in punctuation, such as `gw.local` and `gw_local`, no longer share a stored key. Each saved file records its provider. Legacy filenames containing underscores are ambiguous, so Yi leaves those ownerless files on disk and refuses to overwrite or log them out until their ownership is resolved. Affected providers need to log in again. Legacy names that cannot have been folded from another id still load and log out normally.
