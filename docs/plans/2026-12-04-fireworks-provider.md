# Fireworks in Yi: a built-in API-key provider

```
status:  BUILT 2026-12-04, gate green but for one test that is red at the fork point too (§13).
tree:    lane yi/01a242be, off main 0.1298.0. Not committed, no pull request yet.
issue:   #2661, `Ship Fireworks as a built-in API-key provider`, size:S, area:runtime,
         milestone "Yi's next shape".
amends:  YI_DESIGN §5's dispatch line and its credential list, both of which named providers that
         exclude Fireworks.
owner:   one stop, §8: your FIREWORKS_API_KEY. The live half of §7 waits on it.
```

## 0. What lands

Fireworks becomes a provider Yi ships: `yi login fireworks` (a pasted key) or
`export FIREWORKS_API_KEY`, then `yi ask --model fireworks/accounts/fireworks/models/glm-5p3-flash`.

| step | before | after |
|---|---|---|
| credential | impossible | `yi login fireworks`, pasted, stored as `~/.yi/providers/tokens/fireworks.json` |
| model list | none | 44 entries bundled, `yi models` lists them, the picker shows them |
| wire | — | `openai-completions` on `https://api.fireworks.ai/inference/v1` |
| refresh | — | `yi catalog refresh fireworks` narrows models.dev by Fireworks' own `/models` |

No new wire, no new login kind, no config key. Route A of the Antigravity plan
(`docs/plans/2026-11-25-antigravity-login.md` §4) is the exact shape this reuses; that plan's route
B was needed because Antigravity speaks a wire Yi lacked. Fireworks speaks one Yi has.

## 1. The wire, as established

Fetched and run 2026-12-04; nothing here is from memory.

- **Endpoint**: `https://api.fireworks.ai/inference/v1`, chat completions at
  `/chat/completions`. `GET https://api.fireworks.ai/inference/v1/models` answers 401 with
  `{"error":{"message":"You must provide an API key. …","code":"UNAUTHORIZED"}}` unauthenticated,
  so the model-list endpoint exists and takes the same bearer.
- **Auth**: `Authorization: Bearer $FIREWORKS_API_KEY`. models.dev's `fireworks-ai` entry carries
  `env: ["FIREWORKS_API_KEY"]`, so the variable name is not a guess.
- **Model ids**: `accounts/fireworks/models/<name>` and `accounts/fireworks/routers/<name>`.
  Both are the id sent in the request body, so both are what Yi must carry. models.dev lists
  19 models and 25 routers.
- **Pricing and limits**: every one of the 44 carries `cost` and `limit` and a nonzero
  `cache_read`. `glm-5p3-flash` is $0.15 in / $0.50 out / $0.03 cached per 1M, context 1,048,573,
  output 131,072, `reasoning_options` effort `low|high|max`.
- **Request fields the API reference documents**: `max_completion_tokens` accepted as an alias of
  `max_tokens`; `reasoning_effort` taking `low|medium|high`, an integer 0-6, or `none`, defaulting
  to `medium`; `stream_options`; `prompt_cache_key`; a per-tool `strict`. Prompt caching is
  automatic with a discount (`cache_read` priced well under `input`).
- **`reasoning_effort: "none"` is not universal**: the API reference names MiniMax M2 refusing it
  with a 400. That is the one fact that shapes §4's off-switch decision.
- **Thinking is replayed**: models.dev's entries declare `interleaved: {"field":
  "reasoning_content"}`, and the API reference says history must carry that field back for
  multi-turn tool use.

## 2. What Yi has today

All ✓ — the plan is composition, not new nouns.

| piece | where | note |
|---|---|---|
| the completions wire | `crates/ai/src/openai.rs` `build_params` | sends `stream_options.include_usage`, sets `prompt_cache_key` for OpenAI and Moonshot only |
| wire selection | `crates/runtime/src/provider.rs:70` `provider_api` | `openai-completions` already dispatches; ✚ nothing |
| model resolution | `crates/cli/src/main.rs:50` | `spec.split_once('/')`, so a multi-slash id works: `fireworks/accounts/fireworks/models/x` |
| catalog | `crates/ai/src/catalog.rs:9` | 8 blobs, deflated by `crates/ai/build.rs` |
| provider list | `crates/types/src/lib.rs:36` `CATALOG_PROVIDERS: [&str; 8]` | gated by `crates/cli/src/catalog.rs:31` |
| key variables | `crates/types/src/lib.rs:10` `PROVIDER_KEY_VARS: [(&str, &str); 5]` | read by `crates/ai/src/auth.rs:79` |
| pasted-key login | `crates/oauth/src/registry.rs:62` `API_KEY_IDS: [&str; 5]` | "no endpoints, no identity, nothing to supply" |
| refresh | `crates/ai/src/refresh.rs:20` `adapter`, `:37` `list_url`, `:133` `catalog_from` | three providers; reads models.dev **by provider id** |
| request facts | `crates/ai/src/compat.rs` | `max_tokens_field`, `strict_tools`, `replays_reasoning_content`, `developer_role` |

## 3. The change, file by file

Nine files, one of them data.

1. `crates/types/src/lib.rs` — `CATALOG_PROVIDERS` 8→9 with `"fireworks"`;
   `PROVIDER_KEY_VARS` 5→6 with `("fireworks", "FIREWORKS_API_KEY")`.
2. `crates/oauth/src/registry.rs:62` — `API_KEY_IDS` 5→6 with `"fireworks"`. Three words of code;
   #2538 (open: a pasted key for any id) deletes this list later and Fireworks needs no second edit.
3. `crates/ai/data/fireworks.json` — generated, never hand-typed (§5). Deflates to 1,397 bytes, so
   the bundle grows by 1.4 KB against `openrouter.json`'s 125,522.
4. `crates/ai/src/catalog.rs:16` — `FIREWORKS_DATA` after `ANTIGRAVITY_DATA`, and the ninth entry
   in the zip array at `:98`. `[&str; 8]` → `[&str; 9]` in both crates.
5. `crates/ai/src/refresh.rs` — `adapter("fireworks")` = `("openai-completions",
   "https://api.fireworks.ai/inference/v1", <ladder>)`; `list_url("fireworks")` =
   `https://api.fireworks.ai/inference/v1/models`; and `models_dev_key`, because this is the first
   Yi provider id that models.dev spells differently (`fireworks` vs `fireworks-ai`):

   ```rust
   /// Invariant: models.dev keys Fireworks as `fireworks-ai`, so a lookup by Yi's id misses it.
   fn models_dev_key(provider: &str) -> &str {
       match provider {
           "fireworks" => "fireworks-ai",
           other => other,
       }
   }
   ```

   `catalog_from` and its two callers use it in place of the raw provider id.
6. `crates/ai/src/compat.rs` — two route facts, both host-derived, both tested:
   `replays_reasoning_content` gains `|| fireworks_url(model)` beside `moonshot(model)` (§1: history
   must carry `reasoning_content` back), and `fireworks_url` mirrors `moonshot_url` for
   `api.fireworks.ai`. Nothing else: `developer_role` stays `system`, `nested_reasoning` stays off
   (that nesting is OpenRouter's), `plainMaxTokens` is unnecessary because the alias is accepted.
7. `crates/ai/src/openai.rs:354` — the `prompt_cache_key` condition gains `|| fireworks_url(model)`.
   Fireworks documents the field and its cache discount is most of the cost case, so the session id
   riding it is the difference between a cold and a warm prefix.
8. `scripts/catalog_drift.py` — `PROVIDERS` gains `"fireworks"` and `MODELS_DEV_ID` gains the same
   `fireworks → fireworks-ai` mapping, so the weekly job reports a model Fireworks serves that the
   floor lacks. Without it the floor silently ages.
9. `docs/YI_DESIGN.md:269` — the dispatch line's example list gains `fireworks` beside
   `openrouter` and `google`.

## 4. Three decisions, taken here

**One effort ladder for the provider, not one per entry.** `adapter()` returns a single
`thinkingLevelMap` that every renewed id inherits, so the bundled file and a refresh agree by
construction: `{"off": null, "minimal": "low", "xhigh": "max", "max": "max"}`, which is
`glm-5p3-flash`'s `reasoning_options` (`low|high|max`) with Yi's extra rungs clamped. models.dev
carries per-model `reasoning_options` and a per-entry map could read them; that buys nothing until
a 400 names a model whose values differ, and it would make the bundled file a thing only a second
script can regenerate. The evidence source for that follow-up is named in §11.

**Off is "send nothing", not `reasoning_effort: "none"`.** Yi's plain-completions path sends the
effort only when the turn has one, and Off reaches it as no field at all — which is OpenRouter's
behaviour today. Sending `"none"` would 400 the models that refuse it (MiniMax M2 does, §1) and
needs the per-entry data the decision above just declined. The ceiling is recorded in the change
file: on Fireworks a `thinking: off` turn streams the model's default effort, `medium`.

**Bundle all 44, routers included.** Routers are what `…-fast`, `…-us`, `…-spot` and `…-flex`
resolve through, they cost the same as the model they front, and dropping them would make an id
Fireworks documents a 404 in Yi. OpenRouter's row already carries vendor-prefixed ids, so the long
form `fireworks/accounts/fireworks/models/glm-5p3-flash` is consistent with the address scheme, not
a new one.

## 5. Generating the catalog

`yi catalog refresh` writes `~/.yi/catalog/`, never a data file, so the floor is generated once by a
script kept out of the tree, run on the day, whose field mapping is `model_from`'s
(`crates/ai/src/refresh.rs:76`):

| yi `Model` field | models.dev `fireworks-ai.models[id]` |
|---|---|
| `id`, `name` | the key, and `name` (falling back to the key) |
| `api`, `baseUrl` | constant: `openai-completions`, `https://api.fireworks.ai/inference/v1` |
| `provider` | constant: `fireworks` |
| `reasoning` | `reasoning` |
| `input` | `modalities.input`, else `["text"]` |
| `cost.{input,output,cacheRead,cacheWrite}` | `cost.{input,output,cache_read,cache_write}` |
| `contextWindow`, `maxTokens` | `limit.context`, `limit.output` |
| `thinkingLevelMap` | constant, §4's ladder |

Written as `{"schema": 3, "openai-completions": {…}}` under `crates/ai/data/fireworks.json`, the
shape `catalog.rs::parse_catalog` reads and `build.rs` deflates. The rule: the file is whatever that
mapping produces on the day, nothing added by hand. The §6 test asserts the bundled ids equal
`catalog_from`'s on the same fixture, so a hand-edit or a stale file fails the gate rather than
shipping.

## 6. Tests

Every one runs offline in `just check`.

| test | contract a consumer would see broken |
|---|---|
| `crates/ai/tests/fireworks_catalog.rs` — the bundled entry for `accounts/fireworks/models/glm-5p3-flash` | a Fireworks model resolves: api, base URL, context 1,048,573, and `calculate_cost` at $0.65 for 1M in + 1M out; a wrong base URL is a 404 on every turn |
| the same file — `bundled_ids` equals `catalog_from` on a models.dev fixture | a hand-edited or stale data file ships a model the refresh would not |
| `crates/ai/tests/build_params_conformance.rs` — a Fireworks model with a session id and `XHigh` | `max_completion_tokens` present, `reasoning_effort: "max"`, `prompt_cache_key` present, no `provider` routing key, `system` not `developer` |
| `crates/ai/tests/compat.rs` — `replays_reasoning_content` for a Fireworks id | a tool-using turn drops the model's thinking and Fireworks answers wrongly or 400s; and an `api.fireworks.ai` custom provider takes the same path |
| `crates/ai/tests/refresh.rs` — `catalog_from` with `"fireworks"` over a fixture keyed `fireworks-ai` | the mapping missing means a refresh writes an empty file and the provider looks offline |
| `crates/cli/tests/fireworks_login.rs`, beside `kimi_login.rs` — `yi login --list`, then `yi login fireworks` with a piped key | `fireworks` absent from the list is the one command in §0 not existing; a key that does not reach the store means every turn says "no credential" |
| `crates/types` — `PROVIDER_KEY_VARS` contains `("fireworks", "FIREWORKS_API_KEY")` | `lyber_request.rs:75` is the precedent; without it every turn refuses with `no credential for provider fireworks` while the variable is set |

Each new test is run against the unfixed tree first and its failure written into the PR's
`Seen red`. The models.dev fixture is a recorded slice of the published `api.json` (2026-12-04),
not Yi's own output; the login test drives the real binary offline, as `kimi_login.rs` does.

## 7. The one live check

`yi ask --model fireworks/accounts/fireworks/models/glm-5p3-flash "Reply with exactly: Paris."`,
then `yi catalog refresh fireworks`. `yi doctor` names a provider only when something is wrong with
it, so a clean doctors run there is silence, not proof. Offline the gate proves the
the entries that enforce schemas, is decided from what those three requests show — not before.

## 8. Work order, and your one stop

| stage | work | check | time |
|---|---|---|---|
| 0 | the issue, then files 1–4 and the generated data file | `cargo test -p yi-ai catalog`; `yi models \| grep fireworks/` | 2 h |
| 1 | files 6–7: reasoning replay and cache key | `cargo test -p yi-ai compat` | 1 h |
| 2 | file 5: adapter, list URL, mapping | `cargo test -p yi-ai refresh` | 1 h |
| 3 | **your key**: §7's three commands | the answer is Paris, and the doctor row names the key's source | 10 min, **needs you** |
| 4 | files 8–9, the skill line, the change file, `just check`, draft PR | exit code 0 | 2 h |

Stop 1 is yours and nobody else's: one Fireworks API key, in `FIREWORKS_API_KEY` or pasted at
`yi login fireworks` when I ask. Without it stages 0–2 and 4 still land; stage 3 and the live half
of the PR's evidence wait for it. The plan's default if you never paste it is that the provider
ships offline-proven, with every turn naming the missing credential.

## 9. Risks

- **The bundle's cost is measured**: 16,560 bytes raw, 1,397 deflated, and `yi ask`'s startup budget
  is a minimum-of-50 at 178.0 ms, so the added inflate is inside the noise. Re-measure anyway; if
  the gate goes red, the fix is a lazy per-provider inflate in `Catalog::bundled`, not a bigger
  budget.
- **A wrong ladder sends a 400 nothing retries**: Yi refuses the same bytes again after a 400. The
  ladder is §4's one map, so a model outside `low|high|max` is the case that breaks it, and stage 3
  is the only proof.
- **`prompt_cache_key` is documented, not observed**: if Fireworks ignores it the cost model still
  holds (automatic caching) and the field is inert. A probe that shows a 400 removes the line.
- **`catalog_drift.py` now reads a second models.dev key**: a mapping table that drifts from
  `refresh.rs` makes the weekly job report nobody's models. One dict each, same string, and the
  refresh test reads the same mapping.

## 10. Deliberately not built

- **A `fireworks` config profile or skill of its own.** The `baseten` skill exists because Baseten
  is a URL recipe per deployment with nothing built in. Fireworks is built in: `yi login` and the
  catalog are the whole surface, so `skills/yi/login`'s pasted-key line gains `fireworks` and
  nothing else is written.
- **A per-entry `thinkingLevelMap` from models.dev's `reasoning_options`.** §4; the data is there
  and the loader supports it, and no 400 has named a model that needs it.
- **`yi setup`'s first-run menu.** It is four providers with billing links; a fifth there is a
  product decision, not this change.
- **A short model alias** (`fireworks/glm-5p3-flash`). It needs a wire-id field on `Model`, which
  is a schema change bought to save typing.

## 11. Open questions

- Does Fireworks enforce `strict` on tools? If it does, a per-entry `strictTools: true` buys the
  same guarantee OpenAI's route has. Stage 3 answers it.
- Does Fireworks enforce `strict` on tools? If it does, a per-entry `strictTools: true` buys the
  same guarantee OpenAI's route has. Stage 3 answers it.
- Does `reasoning_effort: "none"` work on the flash tier? §4's ceiling moves to a per-entry
  `thinkingLevelMap` the day a 400 shows a model needing it, which is also the day per-entry
  ladders earn their script.

## 12. Sources

- `https://docs.fireworks.ai/getting-started/quickstart` — endpoint, bearer, model id shape,
  `max_tokens`, `reasoning_effort`, `reasoning_content`.
- `https://docs.fireworks.ai/api-reference/post-chatcompletions` — field table, the alias, the
  `none` refusal on MiniMax M2, `prompt_cache_key`, `stream_options`, tool `strict`.
- `https://models.dev/api.json` — the `fireworks-ai` entry: 44 models, `FIREWORKS_API_KEY`, cost,
  limit, `reasoning_options`, `interleaved.field`.
- Yi: `crates/ai/src/{catalog,refresh,compat,openai}.rs`, `crates/types/src/lib.rs`,
  `crates/oauth/src/registry.rs`, `crates/runtime/src/provider.rs`, `crates/cli/src/main.rs`.

## 13. As built, 2026-12-04

The change landed as §3 listed it, with three differences worth recording:

- `crates/ai/build.rs` adds `fireworks` to its own list, which §3 missed: the deflate step names
  every catalog, so a data file with no entry there is a build error, not a silent omission.
- `crates/ai/tests/fireworks.rs` carries the four route and floor tests, and
  `crates/cli/tests/fireworks_login.rs` the pasted-key one. Each was seen red against its own fix
  removed: an edited cost, the cache-key condition, the replay condition, the models.dev mapping,
  and the login id.
- The measured ceilings: `crate ai +26`, `crate oauth +7` (rustfmt splits the six-id array),
  `crate types +2`, `tests +153`, `comments +3`, and net src growth +29 inside the free band.

Gate, 2026-12-04: fmt, clippy, `check_guardrails.sh` (its own `guardrails: all green`, scan
included) and every ratchet pass. One test is red, and it is red on the fork point too:
`kernel_sandbox::a_link_planted_at_the_kernels_own_directory_grants_nothing` fails with
`Error: "…/target/yi-home/.yi/kernel-connections/<pid>-0 is a link or not a directory"`, and
`just baseline` reports `baseline exit 100, head exit 100` for it. It touches no file this change
does.

Live, 2026-12-04, with the owner's key stored. `yi ask --model
fireworks/accounts/fireworks/models/glm-5p3-flash "Reply with exactly: Paris."` answered `Paris.`,
and a tool turn read `README.md` and replied with its first line, which is a second request with
`reasoning_content` replayed and no refusal. `yi catalog refresh fireworks` narrowed the floor to
`fireworks    29 models`. Nothing those turns showed needs a per-entry `read_timeout_secs` or
`strictTools`, so §11's two questions stay open with no evidence against them, not closed.
