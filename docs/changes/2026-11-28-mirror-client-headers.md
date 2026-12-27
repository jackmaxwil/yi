---
version: 0.1393.0
decisions: D839
issue: Refs #2407
cut: none crates/ai/src/request.rs
cut: none crates/oauth/src/cursor.rs
growth: +622 mirrors the official Claude Code and Antigravity request shapes from one recorded data file and writes Cloud Code requests in agy's exact header order through a small TLS-stream rewriter (oauth +620, ai +68); the rewriter exists because ureq always adds Accept and appends Content-Length last, and replaces the Antigravity version sync, which could not form a valid version and build pair; weighed a raw HTTP client and a header patch to ureq and rejected both as larger
raise: crate ai +73, crate oauth +625, crate runtime +1, tests +332
decision: the Claude subscription and Antigravity requests present as the official client, Claude Code's user agent, beta flags, x-app and stainless headers, billing block and metadata, and agy's user agent with its build number, all read from crates/oauth/data/clients.json; every other provider keeps User-Agent yi/<version> | owner, 2026-11-28: "yi should present as claude code"; Google gates the Antigravity model list on the client name and a subscription session is judged as the client that holds it | delete crates/oauth/src/clients.rs and restore the yi/<version> agent at its callers
shares: #2438 this branch only drops the Antigravity version sync and swaps its header list in refresh.rs
shares: #2424 catalog.rs is changed by the base branch for usage --json, not by this change
shares: #2688 the overlap is the module lists: this branch swaps one line in crates/ai/src/lib.rs and adds three in crates/oauth/src/lib.rs, and the secret store adds its own lines to the same two lists
ledger+: claude login | a subscription turn presents as Claude Code, carrying its user agent, beta flags, x-app and stainless headers, the first system block's billing header with the version fingerprint and the cch placeholder, and its metadata, all read from crates/oauth/data/clients.json
ledger+: antigravity login | a Cloud Code request writes agy's headers in agy's own order through a TLS-stream rewriter, and the version sync is gone because Google's public pointer carries no build number to pair with the version
cut: crates/oauth/src/antigravity.rs | pub const FLOOR_VERSION: &str = "1.5.17"; | the version sync is gone, because Google's public pointer carries no build number, so a version taken from it formed a user agent no real agy sent
cut: crates/oauth/src/antigravity.rs | const CLI_LATEST_URL: &str = | the sync's own source, removed with the sync
cut: crates/ai/src/anthropic.rs | fn first_user_text(messages: &[AgentMessage]) -> String { | moved to crates/ai/src/transform.rs beside the other message helpers, not deleted, so the file stays under its thousand-line cap
---

Present as Claude Code on a Claude subscription and as agy on Antigravity. Each client's recorded
facts (version, entrypoint, build, beta flags, header order) live in one data file that the header
builders read. The first system block's billing header carries the version fingerprint, the cch
placeholder, and the prompt id, turn origin and turn counters a live capture showed on every
request, and the request carries the first-party dispatch header that the mock-recorded fixture
cannot see. Replay tests compare Yi's requests with fixtures captured from the official binaries run
against a local mock, and the dispatch header is pinned by that capture with its reason beside it.
`scripts/client_compat.py` reruns those clients weekly and re-records a moved version, build or beta
list, and fails on a header, a position or a call that is new. After sign-in Yi also makes the two
follow-up calls agy makes. The Antigravity version sync is removed: a version
taken from Google's public pointer carries no build number, so it produced a user agent no real agy
sent.

Two things the capture shows and Yi does not reproduce. The billing block's `cch` field: the
client's own JavaScript writes the literal `cch=00000`, and no module in the extracted bundle
computes anything else, while the captured wire values are five hex digits (`9afbd`, `28081`), so
the shipped binary fills that field outside its JavaScript and the value cannot be derived here. Yi
writes the placeholder the client's own code writes. The TLS ClientHello: Yi sends ten cipher
suites and eleven extensions in rustls's fixed order where the Go and BoringSSL clients send
thirteen and seventeen, and rustls 0.23 exposes suites, key-exchange groups, protocol versions and
ALPN but no extension order, no GREASE and no record padding, so that fingerprint needs a patched
rustls rather than a configuration.
