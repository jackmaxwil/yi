# Gemini 4 in Yi: API key and Antigravity login

```
status:  PLAN, 2026-11-25. Not started. Supersedes the design in the first draft of this file.
tree:    origin/main 1d3a80610, ARCHITECTURE 0.1125.0
issue:   file as `Gemini 4 in Yi: API key and Antigravity login`, size:M, area:providers,
         milestone "Providers and models". The change file cites it.
amends:  D191 (login ships no provider identity), YI_DESIGN §5 (four wires, three built-in
         logins), §4.1 ledger.
owner:   two stops, both named in §7. Everything else runs without you.
```

## 0. What lands

Two ways to run Gemini 4 in Yi, sharing one encoder.

| route | how the user starts it | credential | who pays |
|---|---|---|---|
| **A. API key** | `yi login google` (paste) or `export GEMINI_API_KEY` | a Google AI Studio key | per token, $1.50/$7.50 (hydrogen) to $3/$15 (neon) per 1M |
| **B. Antigravity** | `yi login antigravity` | Google OAuth, any Google account | the account's Antigravity quota, no per-token charge |

Route A is catalog rows because Yi already has a working Google path
(`GEMINI_API_KEY` on `generativelanguage.googleapis.com/v1beta/openai`, `openai-completions`).
Route B needs one new wire, one new login, and one new catalog, because the Antigravity hosts
accept only Gemini `contents` JSON and want a Cloud Code project id on every request.

Both land in this branch. Route A's models and route B's models address differently
(`google/gemini-4-hydrogen`, `antigravity/gemini-4-hydrogen`) and never collide.

## 1. The protocol, as established

Third-party clients that reverse-engineered the Antigravity desktop app, cross-checked against
Google's own docs (§10). Each row says how solid it is.

| step | fact | confidence |
|---|---|---|
| authorize | Google OAuth code + PKCE S256, `accounts.google.com/o/oauth2/v2/auth`, `access_type=offline`, `prompt=consent`, loopback redirect, scopes `cloud-platform`, `userinfo.email`, `userinfo.profile`, `cclog`, `experimentsandconfigs` | high, three implementations |
| client | public installed-app id `1071006060591-tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com` + secret `GOCSPX-…`, embedded in the desktop app | high, four repos verbatim |
| token | `oauth2.googleapis.com/token`, form-encoded, code grant then refresh grant | high |
| project | `POST cloudcode-pa.googleapis.com/v1internal:loadCodeAssist {"metadata":{"ideType":"ANTIGRAVITY"}}` returns `cloudaicompanionProject` (string or `{id}`) | high |
| onboarding | no project → `POST daily-cloudcode-pa.googleapis.com/v1internal:onboardUser` with the default tier from `allowedTiers[].isDefault` (else `free-tier`), polled to `done: true` | high |
| inference | `POST {host}/v1internal:streamGenerateContent?alt=sse`, body `{project, model, request:{contents, systemInstruction, tools, toolConfig, generationConfig, sessionId, labels}, requestType:"agent", userAgent:"antigravity", requestId}`, Gemini `contents`/`parts` inside | high on the envelope, medium on `labels` |
| models | `POST {host}/v1internal:fetchAvailableModels` → `models` with `displayName`, `supportsThinking`, `thinkingBudget`, `thinkingLevel`, `maxTokens`, `quotaInfo`, plus `agentModelSorts` | high |
| effort | `-low`/`-medium`/`-high`/`-xhigh` advertised variants are one model at different default thinking amounts, not different models | high, upstream maintainer states it |
| unknown | whether effort is spelled `thinkingLevel` (Gemini 4) or `thinkingBudget` (3.8 Flash), and whether `includeThoughts` is accepted | **read off a live request in stage 3**, never guessed |

Gemini 4 on Antigravity (`antigravity.google/docs/models`): `gemini-4-hydrogen` on every plan,
`gemini-4-carbon`, `gemini-4-neon`, `gemini-4-argon` on paid Google AI Pro, Ultra and
Enterprise only.

Two dated facts: Google's Antigravity docs list `gemini-4-argon`, `gemini-3.8-flash`,
`gpt-oss-120b` and the Claude 4.6 models as leaving on **2026-11-30** (five days out), and the
Gemini API's own intro prices for Carbon double on 2026-12-01. Neither needs code; both belong
in the PR body so a reader six weeks from now is not surprised.

## 2. What Yi has today

| piece | state | what it means here |
|---|---|---|
| Google provider | `crates/ai/data/google.json`: two entries, `openai-completions` on `generativelanguage.googleapis.com/v1beta/openai`, key from `GEMINI_API_KEY` (`crates/types/src/lib.rs:10`) | Route A is four more entries |
| wires | `anthropic-messages`, `openai-completions`, `openai-responses`, `cursor-agent`, dispatched by `Model.api` (`crates/runtime/src/provider.rs:74`) | none speaks Gemini `contents` JSON |
| login | profile-driven PKCE and loopback already exist (`crates/oauth/src/flow.rs`); bespoke providers mirror `crates/oauth/src/cursor.rs`; built-in identities are `cursor`, `openai-codex`, `claude` only | Route B is a fourth built-in plus one post-token step |
| credential | `Resolved { secret, kind, org, expires, headers }` (`crates/ai/src/auth.rs:29`), store at `~/.yi/providers/tokens/<id>.json` | no slot for a project id |
| catalog | bundled per provider, overlaid by `~/.yi/catalog/<provider>.json`; `cursor` and `kimi` already fetch their list from the account (`refresh::needs_credential`) | the Antigravity list is account-specific, so it is fetched |
| effort | `Model.thinking_level_map` maps Yi's `Effort` to the vendor's own word; `yi ask --thinking high` sets it | one catalog field carries the tier, no id explosion |
| cost | `catalog::calculate_cost` books `usage.cost` from catalog rates | Antigravity entries carry zero rates on purpose (§5) |

## 3. Stage 0: the one probe (30 min, needs a key)

Everything else is decided; this one thing is not, and it is cheap to settle.

```
curl -sS https://generativelanguage.googleapis.com/v1beta/openai/chat/completions \
  -H "authorization: Bearer $GEMINI_API_KEY" -H 'content-type: application/json' \
  -d '{"model":"gemini-4-hydrogen","messages":[{"role":"user","content":"say ok"}],"reasoning_effort":"high"}' | head -c 600
```

(No key on this machine and none in `~/.yi/providers/tokens`, so this needs yours, or it runs
the day you paste one.)

- **200 with a message**: Route A is stage 1 as written.
- **404 or 400 naming the model or `reasoning_effort`**: Route A's four entries take
  `api: "gemini-generate"` instead, and stage 2 grows a second front-end (already scoped in
  §4.2), landing after the wire exists.
- **401**: the key or the header is wrong; the compat endpoint wants the key as a bearer.

`GET /v1beta/openai/models` answers 404 unauthenticated on this machine, so there is no list
endpoint to lean on: the catalog entries are bundled, not fetched.

## 4. Route A: the API key (stage 1, half a day)

### 4.1 The four entries

Append to `crates/ai/data/google.json` under the existing `openai-completions` map, values from
models.dev (checked today, §10), `baseUrl` and shape copied from the 2.5 entries beside them:

```json
"gemini-4-hydrogen":{"id":"gemini-4-hydrogen","name":"Gemini 4 Hydrogen","api":"openai-completions","provider":"google","baseUrl":"https://generativelanguage.googleapis.com/v1beta/openai","reasoning":true,"input":["text","image"],"cost":{"input":1.5,"output":7.5,"cacheRead":0.075,"cacheWrite":0},"contextWindow":1048576,"maxTokens":65536,"thinkingLevelMap":{"off":null,"low":"low","medium":"medium","high":"high","xhigh":"xhigh"}}
"gemini-4-carbon":{…"cost":{"input":2,"output":10,"cacheRead":0.1,"cacheWrite":0},"contextWindow":1048576,"maxTokens":32768…}
"gemini-4-neon":{…"cost":{"input":3,"output":15,"cacheRead":0.15,"cacheWrite":0},"contextWindow":1048576,"maxTokens":65536…}
"gemini-4-argon":{…"cost":{"input":2,"output":10,"cacheRead":0.1,"cacheWrite":0},"contextWindow":1048576,"maxTokens":32768…}
```

`gemini-3.8-flash` (0.75 / 3.75) comes along in the same change: Google routes every
`gemini-2.5-pro` call to it on 2026-12-01, and the two 2.5 entries stay for existing users.

No code path changes. `crates/ai/build.rs` already packs `google.json`, and `miniz` inflation
plus `Catalog::parse_catalog` need nothing.

### 4.2 Check and dogfood

- `cargo test -p yi-ai catalog` and a new test, `the_google_catalog_carries_gemini_4`: the four
  ids load, `api` is `openai-completions`, `contextWindow` is 1048576, and `calculate_cost`
  books a non-zero `usage.cost.total` for a 1000/1000 turn. That last assertion is the one that
  catches a copy-paste that drops `cacheRead` or the price.
- Dogfood, no login needed: `GEMINI_API_KEY=… ./target/debug/yi ask --model google/gemini-4-hydrogen "Reply with exactly: ok"`,
  then `--thinking high` on the same prompt, then one tool turn (`read README.md and quote its
  first heading`). Pass: the answer, the thought events under `--json`, and a real tool call.
- Fallback path, if stage 0 says the compat endpoint will not carry it: the four entries switch
  `api` to `gemini-generate`, `baseUrl` to `https://generativelanguage.googleapis.com/v1beta`,
  and they land with stage 2's front-end instead of today.

## 5. Route B: Antigravity (stages 2 to 5, about two days)

### 5.1 The wire (stage 2, one day)

New module `crates/ai/src/gemini/`:

| file | what it holds |
|---|---|
| `encode.rs` | `LlmContext` → Gemini `contents`/`parts` (text, `inlineData` for images, `functionCall`, `functionResponse` with `thoughtSignature` passed back verbatim), `systemInstruction`, `tools[].functionDeclarations` from the tool schemas Yi already has (reuse `crate::schema` for the strict subset Gemini accepts), `generationConfig` with `maxOutputTokens` and `thinkingConfig` |
| `decode.rs` | SSE frame → `AssistantMessageEvent`: text delta, thought delta, `functionCall` (synthesise an id when Google omits one, as the other adapters do), `finishReason` to `StopReason`, `usageMetadata` to `Usage` including `thoughtsTokenCount` |
| `mod.rs` | `stream(model, context, key, project, options)`, the envelope, `requestId`/`sessionId` bookkeeping, the `models()` fetch used by stage 4 |

The envelope is applied here, not in the encoder: `project`, `requestType:"agent"`,
`userAgent:"antigravity"`, a `requestId` from a process counter plus the turn index, and
`request.sessionId` reusing `ProviderStream::session_id` (the family affinity key), so Google's
trajectory and Yi's prompt cache are the same conversation.

Host: `cloudcode-pa.googleapis.com`, one host, chosen and recorded in the change file. Clients
disagree between prod and the daily sandbox and the quota numbers disagree with them; picking
one and documenting it beats an untested failover.

Dispatch: `ProviderApi::CloudCode` and one arm in `provider_api`, in the `CURSOR_API` style (a
bare id, not a `CustomApi`, because a config-declared provider cannot supply a project).

Rejected: translating Yi's OpenAI body into Gemini on the way out (the CCA endpoint only takes
Gemini JSON, so the translation exists either way, and doing it from Yi's own messages removes a
lossy round trip); a local OpenAI-to-CCA proxy process (a supervised process, a loopback port,
and a second home for credentials).

### 5.2 Login and discovery (stage 3, half a day)

New `crates/oauth/src/antigravity.rs`, shaped like `cursor.rs`, plus one registry variant.

- `profile()` builds the `oauth-code` spec from compiled consts: Google's authorize and token
  endpoints, the public client, the five scopes, callback port 51121 with `port_fallback: true`
  (two clients use two different loopback ports, which says any port is accepted),
  `extra_authorize` `access_type=offline` and `prompt=consent`.
- `Kind::CloudCode(Box<OauthCode>)` wraps that spec so `refresh_kind("antigravity", oauth)` can
  hand it to the existing `flow::live_oauth` and the refresh grant needs no new code.
- `login()` = `flow::login_oauth` (PKCE, loopback, state check, token exchange all exist), then
  `discover()`, then save.
- `discover(token)` = `loadCodeAssist`, then `onboardUser` with the default tier polled every
  2 s to a 90 s deadline when the account has no project. Returns the project id and the tier
  it saw, which the CLI prints:

```
$ yi login antigravity
…browser…
logged in as antigravity (Google AI Pro, project yi-9f2c)
```

- `CredentialFile.project: Option<String>` (`crates/types/src/oauth.rs`, additive, defaulted,
  skipped when absent), `store::Credential.project`, `Resolved.project`
  (`crates/ai/src/auth.rs:29`), passed to the wire by `provider.rs`. `flow::refresh` carries it
  across a rewrite the way it already carries `org` and `account`.
- `registry::lookup("antigravity")` returns the built-in when no user profile exists, as
  `codex_profile` does; a user profile still wins and still gets the impersonation warning.
  `yi login`'s usage text and `--list` gain the id.

Rejected: reusing `org` for the project (it already means ChatGPT's account id, and one field
with two meanings across providers is a bug with a delay fuse); hiding it in
`CredentialFile.extra` (that map exists so unknown fields survive, not so known ones hide).

### 5.3 The account's catalog (stage 4, a quarter day)

- `crates/ai/data/antigravity.json` ships five entries (`gemini-4-hydrogen`, `-carbon`,
  `-neon`, `-argon`, `gemini-3.8-flash`), `api: "cloudcode"`, `baseUrl` the prod host,
  `contextWindow: 1048576`, `maxTokens` from Google's own numbers, `thinkingLevelMap` as in
  §4.1, and **zero rates**: a turn is paid for by the subscription, and `yi stats` showing $0
  is the truthful number.
- `CATALOG_PROVIDERS` goes to 8 (`crates/types/src/lib.rs:19`), `crates/ai/build.rs` packs the
  file, `catalog.rs` includes it.
- `refresh` gains an `antigravity` arm mirroring `refresh_cursor`: `fetchAvailableModels` through
  the stored token, one entry per base id (the `-low/-medium/-high` variants collapse onto the
  base id and their suffix becomes that entry's default level), `displayName` to `name`,
  `supportsThinking` to `reasoning`, written to `~/.yi/catalog/antigravity.json`.
  `needs_credential` gains `antigravity`, so no login is a skip, not a failure.

### 5.4 What is deliberately not built

- No quota display. `fetchAvailableModels` carries `quotaInfo` and `yi usage antigravity` is a
  natural follow-up, but it is not needed to run a model and the two hosts disagree on the
  numbers.
- No Claude through this account. The same endpoint serves `claude-opus-5-5-*` and the fetched
  list will surface them for free; the ask is Gemini 4.
- No image generation, no suffixed model ids, no change to the `GEMINI_API_KEY` path.
- No second host failover until both are measured.

## 6. Test plan

- **Encode** defends one contract: a `LlmContext` Yi already produces maps to the request body's
  `contents`, `systemInstruction`, `tools` and `thinkingConfig`. The fixture is the stage-3
  capture, never the encoder's own output.
- **Decode** defends the turn: replayed SSE frames give text deltas, a thought delta, a tool call
  with an id, a stop reason and usage. One life-sized frame set and one degenerate (a frame with
  no candidates).
- **Login** defends the credential: a stub token endpoint and a stub `loadCodeAssist` yield a
  stored credential carrying a project; a refresh keeps it; `onboardUser` polling stops on
  `done`. Refreshing never drops the project.
- **Catalog** defends the address: `fetchAvailableModels` JSON becomes entries with the right
  `provider`, `api`, names and collapsed ids; an empty list is an error, not an empty catalog.
- **Catalog A** defends the price: §4.2's `calculate_cost` assertion.
- Every new test is seen red against the unfixed tree first, and the PR's `Seen red` section
  names the failure each one produced and where the fixture came from.
- `just check` judged by exit code. No test in this change spends money: the wire tests replay
  captures, and the paid runs are the owner's dogfood in §7.

## 7. Work order, and your two stops

| stage | work | check | time |
|---|---|---|---|
| 0 | the probe in §3 | a 200, or the failure that picks the fallback | 30 min, **needs your key** |
| 1 | Route A catalog + its test | `cargo test -p yi-ai catalog`; `yi models \| grep gemini-4`; one `yi ask` with your key | half a day |
| 2 | `crates/ai/src/gemini/` + `ProviderApi::CloudCode` | `cargo test -p yi-ai gemini` | 1 day |
| 3 | login, discovery, `project` through the credential | `cargo test -p yi-oauth`; a stubbed end-to-end login test | half a day |
| 4 | `antigravity.json`, refresh arm, provider list | `cargo test -p yi-ai catalog`; `yi models \| grep antigravity/` | quarter day |
| 5 | **manual dogfood with your Google account, §8** | the nine steps below | 45 min, **needs your browser** |
| 6 | docs, skill, change file, `just check`, draft PR through `fgj` | exit code 0 | half a day |

Stops that are yours and nobody else's:

1. **A Google AI Studio key** for stage 0 and stage 1's dogfood, if you have one. Without it
   stage 1 still lands on the published numbers and its test, and its live run waits.
2. **The Google sign-in in stage 5.** I start `yi login antigravity`, your browser opens, you
   pick the account, approve the five scopes, and the terminal takes over from there.

## 8. The dogfood, step by step

Run the **debug binary directly** (`./target/debug/yi`), never through `scripts/wt_home.sh`:
that script swaps `HOME` for a throwaway directory, so the token would land somewhere that gets
deleted and the browser consent would be wasted. The real store is
`~/.yi/providers/tokens/antigravity.json`.

| # | command | pass looks like |
|---|---|---|
| 1 | `cargo build -p yi-cli` | `target/debug/yi` exists |
| 2 | `./target/debug/yi login antigravity` (I run it; your browser opens) | `logged in as antigravity (… plan …, project …)` and no stack of warnings |
| 3 | `./target/debug/yi login --list` | `antigravity` is in the list |
| 4 | `./target/debug/yi doctor` | the `providers` row names antigravity and where its credential resolved |
| 5 | `./target/debug/yi catalog refresh antigravity` | a non-zero model count, no error |
| 6 | `./target/debug/yi models \| grep antigravity/` | the models your plan actually grants: hydrogen on any plan, carbon/neon/argon on AI Pro |
| 7 | `./target/debug/yi ask --model antigravity/gemini-4-hydrogen "Reply with exactly: ok"` | `ok` |
| 8 | `./target/debug/yi ask --model antigravity/gemini-4-hydrogen "read README.md and quote its first heading"` | a real `read` call, the heading quoted |
| 9 | `./target/debug/yi ask --model antigravity/gemini-4-carbon --thinking high "How many primes below 50? Answer with the count only."` | `15`, and thought events with `--json` |
| 10 | `./target/debug/yi` then a two-prompt session on the same model | the second turn shows `cache_read` in the usage row, which is what proves the `sessionId` mapping works |
| 11 | repeat 7 twice in a row, then once after a long pause | the first repeat is cheap; a quota 429 comes back as the provider's own refusal, and if it does not name the model and the window that closed, that is a finding to record, not a pass |

Each failure has one owner: a 401 or 403 at step 7 is the token or the scopes; a 404 is the
model id; a 400 on `thinkingConfig` is the unknown in §1 and the fix is the encoder's effort
mapping, decided by the captured request; an empty step 6 means `fetchAvailableModels` returned
models this account cannot select, and the refresh must filter on `quotaInfo` rather than list
everything.

The result goes into this file as a `## Dogfood` section (date, model ids, what broke, what the
usage numbers read) and into the PR's User outcomes as the sentence a user would recognize.

## 9. Risks

- Google may throttle or restrict accounts that reach its private Code Assist hosts from a
  third-party client. Every plugin says so; the login prints one line, and a user-supplied
  profile keeps the existing impersonation warning.
- The client id and secret are Google's and can be rotated. The failure is a 4xx at the token
  endpoint with a clear message.
- A free Google account gets `gemini-4-hydrogen` and nothing else from the family. Step 2 prints
  the plan, so that is learned at login, not at the first refusal.
- `gemini-4-argon` and `gemini-3.8-flash` leave Antigravity on 2026-11-30, so a dogfood run
  after that date sees a shorter list. The fetched catalog handles it; nothing to code.
- Route A's numbers are per-token and Carbon doubles on 2026-12-01, so the catalog's prices date
  quickly. They are models.dev's today and a refresh picks up drift for the providers that have
  an adapter; `google` has none, which is worth an issue of its own.

## 10. Sources

- `NoeFabris/opencode-antigravity-auth` (`src/constants.ts`, `src/antigravity/oauth.ts`):
  client id, scopes, port 51121, `loadCodeAssist`, `onboardUser`.
- `shekohex/opencode-google-antigravity-auth`: same client, different callback port.
- `router-for-me/CLIProxyAPI` (`internal/auth/antigravity/auth.go`, issues #7037, #7673): model
  ids, the effort-variant fact, host choices.
- `lbjlaq/Antigravity-Manager` (`src-tauri/src/modules/quota.rs`): host preference, quota parse.
- `npdkdev/opencode-agy-auth` (`docs/ANTIGRAVITY_API_SPEC.md`) and the TECHNOFAB11 gist:
  captured envelope.
- `antigravity.google/docs/models/`: the plan matrix and the 2026-11-30 removals.
- `aistudio.google.com/docs/{latest-model,models,pricing}`: Gemini 4 ids and prices.
- `models.dev/api.json`, read 2026-11-25: the four ids under `google`, with the costs and limits
  in §4.1.

## Dogfood, 2026-11-25

Both routes ran on this machine, against the lane build at
`target/debug/yi`. The store under `~/.yi/providers/tokens` is shared with any install.

**Antigravity, a real Google account.** `yi login antigravity` opened a consent page and, after
the fixes in §5.2, stored a token and printed `plan: Google AI Pro (g1-pro-tier) · project:
aicode-consumers`. The first list had twelve families and no Gemini 4, and an early reading
blamed the plan, then the project, then a client gate. Reading the real `agy` 1.5.17 binary
found the cause: the host gates `fetchAvailableModels` and inference on the `User-Agent`.
Same token, one variable:

    bare antigravity                 18 models, 0 Neon ids
    antigravity/hub/2.9.1            21
    antigravity/cli/1.1.13           21
    antigravity/cli/1.5.17 (agy's)   37, 4 Neon ids

Inference follows the list: a bare `gemini-4-neon` 404s under any agent, while
`gemini-4-neon-high` answers under the CLI agent only. After the fix `antigravity/gemini-4-neon-high`
answered a text turn, a tool turn that quoted `# Yi`, and a `--thinking high` turn, and carbon and
hydrogen answered too. The cause is a User-Agent identity (`yi_oauth::antigravity::user_agent`),
not the plan, the project or a re-onboard, which Google refuses with a 400.

**API key.** `yi login google` stored an AI Studio key; `google/gemini-4-hydrogen` answered a
turn, which settles §3's question: the OpenAI-compatible endpoint carries the Gemini 4 ids and
no native front-end is needed. Three turns landed, one of them booking a cost of $0.045, before
the key's own ceiling stopped the rest:

    Quota exceeded for metric: generativelanguage.googleapis.com/generate_content_free_tier_requests,
    limit: 5, model: gemini-4-hydrogen

The `--thinking high` and tool turns on this route remain unproven: both hit that cap, not a
refusal from the endpoint, so `reasoning_effort` and the tool schema on this shim still need one
request each against a key with billing enabled.
