---
name: login
description: >
  Sign in to a provider with `yi login`: Claude subscription, ChatGPT, Cursor, API keys.
  Use when a model call fails for want of a credential or the user asks to log in.
---

Usage: `yi login <provider> [--no-browser]`, `yi logout <provider>`.

- `yi login claude` is the Claude Pro/Max subscription. Open the printed URL, authorize, and paste the `code#state` the page shows. It is stored as `anthropic`, so `anthropic` models use it with no further setup. Needs a person at the terminal: never run it yourself, hand the user the one command.
- `yi login anthropic` stays the API-key path. A stored key and a stored subscription token share the `anthropic` slot, the last login wins.
- `yi login openai-codex` (ChatGPT) and `yi login cursor` are built in. Any other id (`lyber`, a `config.json` gateway) takes a pasted API key, no file. Other OAuth providers (`kimi`) need a profile at `~/.yi/oauth/<provider>.json`.
- `yi login antigravity` is a Google account on the Antigravity subscription quota, and the route to `antigravity/gemini-4-*` families such as `antigravity/gemini-4-neon`. It needs a person: it opens a Google consent page, then prints the plan, its tier id and the Cloud Code project every request names. `yi catalog usage antigravity` prints each model's remaining window and its reset. The host serves one wire id per thinking tier (`-low`, `-medium`, `-high`, `-xhigh`), which Yi collapses to the family id so the effort picker and `--thinking` select the tier. The host gates its list on the client User-Agent, so a Gemini 4 id missing from `yi catalog refresh antigravity` on a paid plan means the identity in `yi_oauth::antigravity::user_agent` is stale, not that the plan lacks it. "This credential carries no Cloud Code project" means the login did not finish, so run it again rather than editing the token file.
- Gemini 4 without a subscription is `yi login google` (an AI Studio key) on `google/gemini-4-*`, billed per token. Same models, different payer.
- `/quota [provider|all]` (or `yi catalog usage [provider|all]` outside a session) shows a subscription's windows: percent used, when each resets as a span and a local clock, plus plan and project. It covers `anthropic` (a Claude subscription login, not an API key), `antigravity` and `kimi`; any other provider answers that it has no quota and lists those that do. The status row shows the fullest window serving the selected model, such as `5h 6%`, where the cost would be. A provider that fails prints its own error row and never hides the others.
- "token expired; run: yi login <id>" means the refresh token is gone: log in again.
