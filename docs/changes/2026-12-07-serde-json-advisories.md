---
version: 0.1328.0
issue: Closes #2720
---
serde_json moves from 1.0.151 to 1.0.157, past two advisories that failed the dependency check on every pull request: a `RawValue` read from a map skipped JSON validation, and a nested `RawValue` could bypass the parser's depth limit. Under `preserve_order` the new serde_json hashes with foldhash 0.2, beside the foldhash 0.1 that ratatui's pinned hashbrown 0.15 carries, so foldhash joins hashbrown in the duplicate allowance until ratatui moves. pin-project-lite moves from the yanked 0.2.17 to 0.2.19.
