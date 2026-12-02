---
issue: 2538
raise: crate types +7, tests +20, comments +1
cut: crates/cli/tests/cli_surfaces.rs | assert!(complaint.contains(".yi/oauth/bogus.json"), "{complaint}"); | an unknown provider id now stores a pasted key instead of naming a profile path; the test asserts that, and that a malformed id is refused
ledger~: lyber provider | or from `yi login lyber` | or from `yi login lyber`, which takes a pasted key with no profile file
---
`yi login <provider>` no longer refuses a provider that has no profile file. Any provider id with no built-in or profile-file OAuth login now takes a pasted API key, stored under that id, so `yi login lyber` or a gateway declared in `config.json` is one step with no file to write. The command says it is storing a key, and an id `config.json` would refuse (empty, or holding `/`) is refused by the same rule. Token and profile files are now named by the id itself, so a dotted gateway such as `gw.local` no longer shares a file with `gw_local`. Kimi, which logs in through OAuth and for which Yi ships no client id, still asks for its profile at `~/.yi/oauth/kimi.json` instead of storing a pasted key that could never work.
