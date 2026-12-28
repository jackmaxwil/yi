# `yi login claude` and Claude Code: parity plan

```
status:  IMPLEMENTED AND LIVE-VERIFIED, 2026-12-25 (eval-ledger run 0090 PASS).
target:  Claude Code 2.1.336, the installed binary on this machine
         (~/.bun/install/global/node_modules/@anthropic-ai/claude-code-darwin-arm64/claude).
basis:   the paste-code fix in this working tree, plus the parity verification of 2026-12-24.
bar:     no remaining observable difference in the login and refresh wire exchange, URL, headers,
         body, or interactive paste flow, except the explicit deliberate differences in section 6.
```

## 0. What lands

`yi login claude` and Anthropic token refresh match Claude Code 2.1.336's manual OAuth flow:
the same authorize URL and query string ordering, the same token and redirect endpoints, the same
scope list, the same refresh body, the same JSON field order and HTTP transport headers, the same
reprompt loop and paste messages, and the same optional authorize parameters. The plan is held to
recorded Claude Code fixtures, not to yi-authored expectations.

## 1. Ground truth from Claude Code 2.1.336

Read from the installed binary:

- `CLAUDE_AI_AUTHORIZE_URL = "https://claude.com/cai/oauth/authorize"`.
- `CONSOLE_AUTHORIZE_URL = "https://platform.claude.com/oauth/authorize"`.
- `MANUAL_REDIRECT_URL = "https://platform.claude.com/oauth/code/callback"`.
- `TOKEN_URL = "https://platform.claude.com/v1/oauth/token"`.
- Default subscription login has `loginWithClaudeAi: true` and uses `CLAUDE_AI_AUTHORIZE_URL`.
  `tengu_valiant_quilt` selects `CLAUDE_AI_ORIGIN + "/oauth/authorize"` when its payload is true.
- `JDi()` returns `org:create_api_key`, `user:profile`, `user:inference`,
  `user:sessions:claude_code`, `user:mcp_servers`, `user:file_upload`, `user:plugins`,
  `user:privacy_consents:write`. The last two are gated by `PLUGINS_SCOPE_REGISTERED` and
  `PRIVACY_CONSENTS_SCOPE_REGISTERED`, both true in the default built-in config.
- The authorization request (`Dki`) appends in this order: `code=true`, `client_id`,
  `response_type=code`, `redirect_uri`, `scope`, `code_challenge`, `code_challenge_method=S256`,
  `state`, then optional `orgUUID`, `login_hint`, `login_method`, via `URLSearchParams` encoding.
- The token exchange (`q7a`) sends JSON fields in this order: `grant_type`, `code`, `redirect_uri`,
  `client_id`, `code_verifier`, `state`, plus `expires_in` when present.
- The refresh request (`Ube`) sends JSON fields in this order: `grant_type`, `refresh_token`,
  `client_id`, `scope`, plus `expires_in` when present. The default scope is `CKn().join(" ")`,
  which covers the registered scopes without the extra `org:create_api_key` prefix.
- The explicit token request header is `Content-Type: application/json`. The axios 1.15.2
  transport supplies `User-Agent: axios/1.15.2`, `Accept: application/json, text/plain, */*`, and
  `Accept-Encoding: gzip, compress, deflate, br` when brotli is available.
- The manual-code parser (`fje`) rejects loopback URLs, web URLs and magic links, 4 to 10 digit
  numeric verification codes after stripping whitespace and hyphens, incomplete `code#state`
  (including an empty line), and returns the exact refusal strings recorded in the fixture.
- The main manual flow requires `code#state` syntactically, discards the pasted state value, and
  passes the generated PKCE state and the code portion to the token exchange.

## 2. The nine parity gaps

| # | Gap | Final plan |
|---|---|---|
| 1 | Token endpoint host | Change `crates/oauth/src/claude.rs` to `https://platform.claude.com/v1/oauth/token`. Both login exchange and refresh use it. A fixture assertion pins the exact URL. |
| 2 | Redirect URI | Change `PasteLogin.redirect_uri` to `https://platform.claude.com/oauth/code/callback`. Login and exchange use the same value. A fixture assertion pins it. |
| 3 | Authorize URL host and query | Set the default to `https://claude.com/cai/oauth/authorize`. Build the query in Claude Code's exact order with `URLSearchParams` encoding (`+` for spaces), `code=true` first, then the fixed parameters, then optional parameters in `orgUUID`, `login_hint`, `login_method` order. A fixture assertion compares the complete URL byte for byte. The `tengu_valiant_quilt` branch and console mode are explicit deliberate differences in section 6. |
| 4 | Missing scopes | Set the default list to the exact `JDi()` order: `org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins user:privacy_consents:write`. Model the two gated scopes in code behind constants that default to true so the built-in profile matches 2.1.336's default config and the fixture pins the condition. |
| 5 | Refresh body `scope` | In `refresh`, for the `anthropic` profile send JSON fields in Claude Code `Ube` order: `grant_type`, `refresh_token`, `client_id`, `scope`, plus `expires_in` only when supplied. `scope` is the Claude Code refresh list (`CKn().join(" ")`), not the login list with `org:create_api_key`. A fixture compares the refresh body byte for byte. |
| 6 | Transport headers | For `anthropic` token requests, send `user-agent: axios/1.15.2`, `accept: application/json, text/plain, */*`, `content-type: application/json`, and the fixture's full header set and order. `accept-encoding` stays `gzip` as the explicit deliberate difference in section 6. A raw loopback capture compares request line and headers against the fixture. |
| 7 | Reprompt on invalid paste | Replace the single read in `login_paste_with_pkce` with a loop. Every parser refusal (including an empty line) prints Claude Code's exact refusal string and reprompts without sending a token request. EOF returns `no code pasted`. A test feeds invalid lines including an empty line and a verification code, then a valid `code#state`, and asserts one request. |
| 8 | Stricter pasted-state check | Remove the pasted-state equality check. Keep the syntactic `code#state` requirement, discard the pasted state, and send the generated PKCE state in the body. Update the old refusal test to assert the foreign state is accepted and the generated state is sent. |
| 9 | Optional `orgUUID`, `login_hint`, `login_method` | Add `org_uuid`, `login_hint`, and `login_method` to `LoginOptions` and append them to the authorize URL as `orgUUID`, `login_hint`, `login_method` in Claude Code's order and encoding. Add `yi login claude --org-uuid <uuid>`, `--email <email>` (maps to `login_hint`), and `--sso` (maps to `login_method=sso`) and reject them for other providers. Read the same values from a new `claude` config section so non-CLI callers match Claude Code's settings sources. Tests compare the resulting URLs to fixtures. |

## 3. Additional observable parity differences resolved

- **URL query order and encoding**: builder produces Claude Code's `URLSearchParams` order and
  encoding, not yi's current `response_type`-first, `%20` string.
- **Token body field order**: exchange fields are ordered `grant_type`, `code`, `redirect_uri`,
  `client_id`, `code_verifier`, `state`. Refresh fields are ordered as in gap 5. JSON fits on one
  line in the fixture's exact bytes.
- **PKCE format**: read Claude Code's verifier and state generators, embed their exact
  length/encoding rules in the parity fixture, and align `pkce.rs` for the `anthropic` profile.
  A fixture test asserts verifier length, alphabet, challenge derivation, and state format.
- **Exact paste strings**: copy Claude Code's exact prompt and refusal sentences into the
  fixture and assert them in tests. Use the `fje` checks, including the URL and magic-link cases
  and the stripping of whitespace and hyphens before the numeric check.
- **Token and refresh responses**: assert parsing of fixture responses covering access token,
  refresh token rotation, `expires_in`, `account.uuid`, and `organization.uuid`, and compare
  error-shape handling.
- **Header set and order**: record the complete raw request head from Claude Code. For yi, use a
  dedicated agent without default headers for Anthropic token requests and set the headers in
  fixture order. The explicit, documented exception is `accept-encoding`.

## 4. Testing that proves parity

Every test is against a fixture produced from Claude Code 2.1.336, not against a value yi chose.

### Fixtures

1. `crates/oauth/tests/fixtures/claude_oauth_2.1.336.json` with a provenance header naming the
   installed binary, version, extraction date, and the extraction script command. It holds:
   - authorize URL strings for the default flow, each optional parameter, all optional parameters
     together, and registered-scope variants,
   - token endpoint and redirect URI,
   - scope lists for default config and gated-scope configs,
   - raw token exchange request head, method, URL, header order and values, and body bytes,
   - raw refresh request head, headers, and body bytes,
   - prompt and exact refusal strings,
   - PKCE rules (verifier length/alphabet, challenge method, state length/alphabet),
   - sample token response and error response bodies.
2. A capture script under `scripts/` that extracts the constants and request serialization
   behavior from the installed Claude Code binary and writes the JSON fixture. The fixture stays
   checked in beside the existing `clients/claude_code_2.1.337.json` and records the Claude Code
   version it was taken from.

### Unit tests

- `authorize_url` tests compare the complete URL string to fixture entries for default, optional
  parameters, empty optional values, and scope variants. They assert order and encoding exactly.
- Request builder tests compare the serialized login and refresh JSON bodies byte for byte to the
  fixture, including field order and conditional `expires_in`.
- PKCE tests assert the anthropic verifier and state shape against the fixture rules, and that
  the challenge is S256 of the verifier.
- Paste parser tests cover every `fje` branch and assert the exact fixture refusal strings,
  including the empty-line case.
- Token response tests parse fixture success and error bodies and assert every stored credential
  field plus the error message shape.

### Loopback integration tests

- Extend the existing loopback harness to capture the raw request head and body for the exchange
  and refresh. Compare method, URL path, header presence/order/values (except the sanctioned
  `accept-encoding` waiver), and body bytes against the fixture. The test fails on any extra or
  missing header.
- Test the paste loop with a scripted stdin sequence: invalid code, empty line, verification
  code, URL, incomplete `code#state`, then a valid foreign-state `code#state`. Assert each refusal
  string, one exchange request with the code portion and generated state, and no request before
  the valid paste.
- Test optional parameters through `yi login claude` CLI invocation and through `LoginOptions`.

### Live tests and dogfooding

- A T3 opt-in live test, not in `just check`, that runs `yi login claude` against the real
  `platform.claude.com` endpoints with a real account and manual browser paste, verifies the
  stored credential, forces expiry, and exercises refresh against the real endpoint. It records
  a `docs/eval-ledger.md` entry with config fingerprint and outcome, never tokens.
- A dogfooding run beside Claude Code 2.1.336 on the same machine and account: perform the
  authorize step in each, capture the browser-shown code shape and the authorize URL, complete
  yi's paste and refresh, and record the command log. Any field the live servers accept from
  Claude Code but reject from yi is a parity bug.
- A cheap offline binary-extraction test runs in `just check` and proves the checked-in fixture
  matches the installed Claude Code binary's constants and parser strings, so the fixture cannot
  silently drift from the reference.

## 5. Implementation tasks

1. **Fixture and capture script**: create the extraction script and
   `claude_oauth_2.1.336.json`, and the fixture-shape loader in the oauth tests.
2. **Profile and endpoints**: `claude.rs` constants, scopes with gated constants, PKCE rules for
   Anthropic, and the exact URL builder.
3. **Token and refresh transport**: `flow.rs` field order, refresh scope, Anthropic transport
   headers, response parsing, and raw request comparison support.
4. **Paste flow**: reprompt loop, exact strings, state discard, generated state body, and CLI/options
   plumbing for optional parameters and config.
5. **Live verification and change record**: the T3 test, dogfooding procedure, `docs/eval-ledger.md`
   entry, `docs/changes/` record with measured guardrail raises, and a CLI drive of `--no-browser`.
6. **Gate**: `scripts/wt_home.sh cargo test -p yi-oauth` for every task, the fixture extraction
   check, and `just check` for the branch.

## 6. Deliberate differences

| Difference | Why it remains |
|---|---|
| `accept-encoding` | Claude Code advertises `gzip, compress, deflate, br`. yi's `read_body` decodes gzip only and adding brotli needs a dependency not in YI_DESIGN 18.3. yi sends `gzip`; the fixture records the waiver and the test asserts every other header matches. |
| `tengu_valiant_quilt` direct-consent branch | Claude Code chooses `claude.ai/oauth/authorize` from a server experiment payload. yi does not fetch Claude Code feature flags and pins the default `claude.com/cai/oauth/authorize`. |
| Console billing login mode | Claude Code `--console` uses a different OAuth client and scope set. This plan covers the Claude subscription login only and does not add a console login mode. |
| Managed-settings precedence | Claude Code reads login org and method from managed settings as well as CLI flags. yi reads its own config section plus CLI flags, with the same wire parameter names and order. |

No other gap from the verification is left open. The implementation must not land with an
unlisted difference in URL, headers, body bytes, prompt text, or stored credential behavior.
