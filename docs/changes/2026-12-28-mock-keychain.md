---
raise: comments +1, crate browser +6, tests +23, crate cli +3
---
Chrome started under a `HOME` with no keychain, as a test's scratch home, now gets `--use-mock-keychain`, so macOS no longer raises "A keychain cannot be found to store Chrome". A real home keeps its saved sign-ins.
