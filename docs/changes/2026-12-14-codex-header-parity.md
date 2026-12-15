---
issue: #3065
decision: the built-in `openai-codex` provider adopts the pinned Codex CLI 0.177.4 application-header identity for ordinary Responses requests, WebSocket upgrades, and OAuth token requests, using the vendored ureq opt-out only where the Codex token path needs it | exact parity was requested and cannot be met by sending Yi's identity or by emitting placeholders for Codex request context | revert the Codex-only request serializer, WebSocket transport, and OAuth agent branch
growth: +1632 Codex request serializer, WebSocket Responses transport, OAuth wire headers and shared fixtures; deleting the provider-private context, WebSocket client, reference host formatter, or vendored ureq opt-out would leave a reported mismatch open
raise: crate ai +930, crate oauth +82, crate runtime +620, tests +626
ledger~: openai-codex login | keeps it across refresh | keeps it across refresh, uses the pinned Codex 0.177.4 application-header identity for ordinary Responses requests and WebSocket upgrades, and matches the Codex OAuth token-request headers and JSON refresh body
cut: none crates/ai/src/request.rs
cut: none crates/oauth/src/flow.rs
cut: none crates/runtime/src/provider.rs
---
Match the Codex 0.177.4 request header set exactly for the built-in provider across ordinary Responses requests, WebSocket upgrades, and OAuth token requests. The comparison covers names, values, duplicates, absence and construction order under shared inputs, with per-session fields checked by Codex’s generation rules and live captures from both binaries.

The required host-formatted user agent adds `os_info` 3.14.0 with default features disabled. This intentionally raises measured dependency budgets from 28 to 29 direct and 203 to 205 transitive. The baseline is a separate ratchet artifact and must land before the code commit under the repository’s landing order.

The vendored ureq copy adds only the opt-in `without_default_headers` builder flag, the raw upgrade stream, and `SSL_CERT_FILE` root handling used to capture and verify the Codex WebSocket and OAuth paths. No other provider selects those paths.

Verification: focused runtime Codex tests, AI request-header, WebSocket and stripping tests, and OAuth login and refresh tests pass. A local trusted TLS fixture ran the installed Codex 0.177.4 binary and the rebuilt Yi binary through the same WebSocket endpoint: both sent the same header names, cases and fixed values, with per-session IDs, timestamps and Sec-WebSocket-Key checked by format and Codex’s generation rules. The same fixture compared OAuth token POSTs: headers, casing, values, presence and JSON refresh body matched Codex. Shared deterministic fixtures pin the header vector, optional cookie overlay, payload tagging and permessage-deflate decoding.

Baseline measured with a clean `git archive HEAD` build at the fork point: dist binary 13,088,960 bytes -> 13,122,928 bytes (+33,968), and idle `--version` median 3.32 ms -> 4.43 ms, minimum 2.96 ms -> 3.88 ms over 40 runs on the same host, within host-load noise for a startup-budget claim.
