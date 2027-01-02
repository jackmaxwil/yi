---
name: login
description: >
  Sign in to a provider with `yi login`: Claude subscription, ChatGPT, Cursor, API keys.
  Use when a model call fails for want of a credential or the user asks to log in.
match_phrases: |
  ask: yi login | log in to provider | sign in to provider | login with claude
  ask: login with codex | login chatgpt | login cursor | set api key
  ask: paste api key | enter api key | api key ready | api key missing
  ask: missing credential | provider has no credentials | log out of provider
  ask: subscription login | yi token expired | provider says 401
  ask: add provider api key
near_miss: |
  Design the login page for the web app.
  Fix the login bug in our signup flow.
  Which key opens the picker?
  Write the log to a file.
  The endpoint returns 401 for guests.
---

Usage: `yi login <provider> [--no-browser] [--on <host>]`, `yi logout <provider>`. Console and desktop Settings → Providers lists the same store: paste a key there, or run `yi login`. The tab never shows the key.

- `yi login claude` is the Claude Pro/Max subscription. Open the printed URL, authorize, and paste the `code#state` the page shows. It is stored as `anthropic`, so `anthropic` models use it with no further setup. Needs a person at the terminal: never run it yourself, hand the user the one command.
- `yi login anthropic` stays the API-key path. A stored key and a stored subscription token share the `anthropic` slot, the last login wins.
- `yi login openai-codex` (ChatGPT) and `yi login cursor` are built in. Any other id (`lyber`, a `config.json` gateway) takes a pasted API key, no file. Other OAuth providers (`kimi`) need a profile at `~/.yi/oauth/<provider>.json`.
- Lyber models come from Lyber's own model list, so output cap, image input, efforts and prices are what Lyber publishes per model. A model that lists no effort beyond `none` has no thinking control; `off` sends `none` where the list offers it. A request still asks for at most 32768 output tokens.
- `yi login antigravity` is a Google account on the Antigravity subscription quota, and the route to `antigravity/gemini-4-*` families such as `antigravity/gemini-4-neon`. It needs a person: it opens a Google consent page, then prints the plan, its tier id and the Cloud Code project every request names. `yi catalog usage antigravity` prints each model's remaining window and its reset. The host serves one wire id per thinking tier (`-low`, `-medium`, `-high`, `-xhigh`), which Yi collapses to the family id so the effort picker and `--thinking` select the tier. The host gates its list on the client User-Agent, so a Gemini 4 id missing from `yi catalog refresh antigravity` on a paid plan means the identity in `yi_oauth::antigravity::user_agent` is stale, not that the plan lacks it. "This credential carries no Cloud Code project" means the login did not finish, so run it again rather than editing the token file.
- Gemini 4 without a subscription is `yi login google` (an AI Studio key) on `google/gemini-4-*`, billed per token. Same models, different payer.
- `/quota [provider|all]` (or `yi catalog usage [provider|all]` outside a session) shows a subscription's windows: percent used, when each resets as a span and a local clock, plus plan and project. It covers `anthropic` (a Claude subscription login, not an API key), `antigravity` and `kimi`; any other provider answers that it has no quota and lists those that do. The status row shows the fullest window serving the selected model, such as `5h 6%`, where the cost would be. A provider that fails prints its own error row and never hides the others.
- `yi login <provider> --on <host>` logs another machine in over the user's own ssh (`<host>` is an ssh destination; `local` means here): the login runs there and the credential is stored only there. The browser opens on this machine; for a loopback provider (`openai-codex`, `antigravity`) this machine listens on the provider's fixed port for the one callback and passes it over the ssh channel, so no port is forwarded. A pasted code or API key is typed here and read by the host's prompt. `--key` with `--on` is refused, since it would put the key on the host's command line. "address already in use" means something here holds the callback port (a local `yi login` or the Codex CLI). Exit 127 names a host with no `yi` on a non-interactive ssh PATH. A host daemon that reads a key from `apiKeyEnv` sees no shell environment; a key stored this way is found instead.
- "token expired; run: yi login <id>" means the refresh token is gone: log in again.
- Settings → Providers is the client front for the same `~/.yi/providers/tokens` store. Use the tab to see `missing` or `already set` and to paste a key; use `yi login` when the tab cannot run an OAuth flow (phone or a far host: `yi login <id> --on <host>`). If paste is refused, the row names the env var in force: unset it, then paste or log in again. A missing key after login means the store write did not land: `yi login --list` and the Providers row must agree.
