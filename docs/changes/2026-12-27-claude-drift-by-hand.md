---
version: 0.1635.0
issue: Closes #3289
shares: #3141 it adds language help and touches the same login tests; this takes one test out of them and adds two lines beside the fixture's loader
cut: crates/oauth/tests/claude_login.rs | fn fixture_matches_installed_claude_binary() -> Res { | it only started scripts/claude_oauth_fixture.py --check, which stays and is run by hand: no test lane has the Claude Code binary it reads
---
The comparison of the Claude login fixture with an installed Claude Code runs by hand now, not with the default tests: `CLAUDE_CODE_BINARY=<path of the claude program> python3 scripts/claude_oauth_fixture.py --check`. The default tests failed wherever that path was not given.
