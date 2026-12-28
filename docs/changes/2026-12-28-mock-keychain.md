---
version: 0.1641.0
raise: comments +2, crate browser +14, tests +20, crate cli +3
---
Chrome started under a `HOME` with no keychain, as a test's scratch home, now gets `--use-mock-keychain`, so macOS no longer raises "A keychain cannot be found to store Chrome". A real home keeps its saved sign-ins.
