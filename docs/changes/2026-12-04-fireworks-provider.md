---
version: 0.1305.0
issue: Closes #2661
shares: #2660 this branch's two YI_DESIGN lines name Fireworks among the `openai-completions` providers and in the credential list, while #2660's design-doc edit is the skill router's
raise: crate ai +27, crate oauth +7, crate types +2, tests +124, comments +3
ledger=: fireworks provider | 5 | core | M | M | `fireworks` is a shipped provider: 44 bundled entries generated from models.dev (19 models and 25 routers, cost and limits included), `yi login fireworks` storing a pasted key or `FIREWORKS_API_KEY`, `openai-completions` on `https://api.fireworks.ai/inference/v1`, `reasoning_content` replayed in history, the session id on `prompt_cache_key`, an effort ladder of low/high/max, and a refresh that maps Yi's `fireworks` id to models.dev's `fireworks-ai`; a thinking-off turn sends no effort, so Fireworks runs its own default
---
Fireworks speaks the OpenAI chat-completions API, so it needs no new wire: `yi ask --model
fireworks/accounts/fireworks/models/glm-5p3-flash` reaches it once a key is stored.

The catalog is generated, not hand-written. `crates/ai/data/fireworks.json` is what
`refresh.rs::model_from` makes of models.dev's `fireworks-ai` entry on 2026-12-04, and a test
asserts the bundled floor still matches a fresh generation over a recorded slice of that payload,
so an edit by hand or a stale file fails the gate. This is the first Yi provider id that models.dev
spells differently, so `models_dev_key` maps `fireworks` to `fireworks-ai` in the binary and in
`catalog_drift.py`.

Two route facts ride the host, not the provider id: an assistant turn carries its
`reasoning_content` back (models.dev's `interleaved` field says Fireworks needs it for multi-turn
tool use) and the session id rides `prompt_cache_key`, which Fireworks documents and prices its
prefix cache against.

One ceiling: a thinking-off turn sends no `reasoning_effort`, so the model runs its documented
default, `medium`. Sending `none` would 400 the models that refuse that value (the API reference
names MiniMax M2), and the per-model data that would settle it per entry buys nothing until a 400
names one.
