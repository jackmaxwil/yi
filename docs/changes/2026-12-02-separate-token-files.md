---
issue: 2538
cut: none crates/oauth/src/store.rs
raise: crate oauth +204, crate types +2, tests +173
---
Two provider ids that differ only in punctuation, such as `gw.local` and `gw_local`, no longer share a stored key. Each saved file records its provider. Legacy filenames containing underscores are ambiguous, so Yi leaves those ownerless files on disk and refuses to read, overwrite or log them out. The refusal names the file and the command that removes it (`rm '<path>'`); after that removal the provider logs in and out again as usual. Legacy names that cannot have been folded from another id still load and log out normally.

Risk and rollback: an affected provider fails `yi login` and `yi logout` until its legacy file is removed with the command the error prints, and the old key is not migrated. Reverting restores the shared filename, so two punctuation twins would again read one key.
