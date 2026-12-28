---
version: 0.1634.0
issue: Closes #3217
raise: tests +671, crate oauth +370, crate types +13
growth: +383 Claude Code OAuth parity: profile endpoints and scopes, PKCE shape, wire body and header bytes, paste loop and optional authorize parameters, fixture-backed tests; weighed deleting the claude config section and the dedicated gzip waiver, kept both for parity and decoder safety
cut: none crates/oauth/src/cli.rs
cut: none crates/oauth/src/flow.rs
cut: none crates/oauth/tests/claude_login.rs
cut: none crates/types/tests/settings.rs
shares: #3141 Independent vendor-intake PR touching the same oauth and config files; this branch carries the full Claude Code 2.1.336 parity implementation
shares: #3212 Independent providers-tab PR overlapping the codex_login test LoginOptions update
---
`yi login claude` and Anthropic token refresh now match Claude Code 2.1.336's manual OAuth flow: platform.claude.com token and callback hosts, the claude.com/cai authorize URL with exact query order and encoding, the full scope list, the refresh body scope, Claude Code's transport headers with the gzip-only accept-encoding waiver, the reprompting paste loop with exact messages, the generated-state token body, and optional orgUUID, login_hint, and login_method parameters from flags or the claude config section. A versioned 2.1.336 fixture, an extraction check, and loopback byte comparisons pin the parity; a paid T3 live check script exercises the real endpoints.
