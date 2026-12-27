---
name: routing
description: >
  OpenRouter host choice: the `routing` config key, the hosts Yi skips or prefers on its own,
  and `yi stats --by upstream`. Use when a `[cache]` or `[route]` notice names a host, a model
  got slow, costly or failing on OpenRouter, or the user wants to pin, ban or compare hosts.
match_phrases: |
  ask: openrouter host | openrouter hosts | openrouter provider routing
  ask: pin openrouter host | ban host | ban provider openrouter | pin upstream
  ask: prefer host | skip host | which host served | compare hosts
  ask: stats by upstream | route notice | cache notice host
  ask: model slow on openrouter | openrouter provider slow | routing config
  ask: cache hits dropped openrouter | provider failing on openrouter
near_miss: |
  Add a route for the new page in the web app.
  My router keeps losing its wifi signal.
  Set the subagent model to openrouter deepseek.
  Ban this user from the forum.
---

# routing

`routing` in `~/.yi/config.json` is an object sent verbatim as OpenRouter's `provider` field on
every OpenRouter request. Absent (the default), OpenRouter ranks hosts itself and Yi steers only
by what it saw. It is read once per process: restart after an edit.

## What Yi does without being asked

Each session folds every reply into a host book per model. A fault that repeats skips the host
through `provider.ignore`; a measured better host goes first through `provider.order`:

| Seen on one host, one model | Verdict |
|---|---|
| a reply that wrote the whole prompt to the cache and read none back, twice in a row | skipped 60 min |
| a 429 or 5xx, twice within 10 min | skipped 30 min |
| a reply whose every tool call failed validation, three in a row, while another host served the model cleanly | skipped 60 min |
| a switch that lost the cached prompt | the host that last read it goes first, 60 min |
| at most 75% of the current host's price per prompt token, with 80%+ of its prompts read from cache over 3+ replies | goes first, 60 min |

A model skips at most two hosts. When a second host repeats the same fault, the prompt or model is
at fault, so the skip lifts and nothing more is skipped for that hour. Each verdict prints one
notice naming the host, the fault and the hold. A new session in the same project adopts its
siblings' live skips, prices and clean hosts from the last hour. A 4xx the request caused, such as
a context overflow, never counts against a host.

## The config wins

- `order` or `only` in `routing` means the owner chose: Yi adds no skip and no preference.
- `ignore` in `routing` is kept, and Yi's skips join it.
- A standing ban belongs in `ignore` only for one kind of model: Bedrock never reads its cache
  for open models such as Kimi, yet serves Claude well, so `"ignore": ["amazon-bedrock"]` in a
  shared config costs Claude a good host. Yi's own skip already covers the open-model case.

Useful keys (OpenRouter's names, slugs are lowercase with hyphens):

```json
"routing": {"data_collection": "deny", "quantizations": ["fp8", "bf16"],
            "preferred_max_latency": {"p90": 8}, "preferred_min_throughput": {"p50": 30}}
```

## Seeing it

`yi stats --since 1d --by upstream` gives one row per host and model: `reqs`, `errs`, `sw` (replies
OpenRouter moved onto this host from another), `billed`, `$/M` (dollars per million prompt tokens,
cache included), `hit` (share of prompt tokens read from cache), `write` (share written). A host
with `hit` near 0 and `write` near 100% bills a write on every request. `--json` adds `errors`,
`switches` and `perMillionPrompt` per row.

To see what a request asked OpenRouter for, run the tap from the yi repo,
`python3 scripts/or_tap.py OUT_DIR`, and give a provider the base URL it prints; each request's
`provider` object then lands in `OUT_DIR/NNN.json` beside its reply.
