---
version: 0.1648.0
decisions: D974, D975
issue: Refs #3065
decision: on a Responses Lite model the trailing environment block is a `developer` item | behind a trailing `user` item a short tool loop's cached prefix stopped at 15,616 tokens while the prompt grew | delete `environment_as_developer`
decision: a Codex WebSocket is reused while idle under 45 seconds, with the whole history still sent | a new socket cost about 0.5 s a request; sending only new items was no faster at 16k and left every old environment block in the server's history | delete `take_idle` and `keep_idle`
ledger+: openai-codex login | a tool loop reuses its WebSocket, and a Responses Lite request carries the official item ids and content attribution
growth: +449 codex lite layout and parity artifacts; weighed deleting duplicated request-capture helpers and old cache diagnostics, kept the minimal new code
raise: comments +13
raise: crate ai +386
raise: crate oauth +10
raise: crate runtime +83
raise: crate types +3
raise: tests +523
cut: none crates/oauth/src/flow.rs
cut: none crates/runtime/src/provider.rs
cut: none crates/runtime/src/provider/codex.rs
cut: none scripts/client_compat.py
shares: #3308 docs/YI_DESIGN.md: other rows of it, and the two merge clean
shares: #3305 overlapping docs/YI_DESIGN.md update
shares: #3304 overlapping credential cache work
shares: #3303 overlapping docs/YI_DESIGN.md update
shares: #3298 overlapping auth and request budget tests
shares: #3292 overlapping provider and runtime tests
shares: #3284 overlapping types and design docs
shares: #3141 overlapping Codex and Claude request and provider work
---
Codex tool loops on a Responses Lite model keep advancing their cached prefix. The live 16k read and edit loop went from 82.5 to 97.6% warm to 97.4 to 98.3%.

Requests in one turn share a WebSocket, which saved about 0.5 s each in a direct comparison. The backend closed a socket left idle for 120 seconds and kept one idle for 60. A socket the server closed is replaced and the request sent again, unless the read timed out.

Items now carry ids, the `functions` namespace and content attribution, as Codex 0.180.0 sends them. Cached counts were the same with and without them.

A Claude subscription turn now asks the server to keep its earlier thinking while thinking is on, and the
shared cache mark sits on the first prompt block and no longer on the billing line, which differs per turn.
