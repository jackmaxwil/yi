---
version: 0.1649.0
decisions: D976
issue: Refs #3065
raise: tests +32
decision: a Codex request carries the whole history, and previous_response_id is sent only when a caller supplies it | the backend resolves the id only on the WebSocket that made the response and yi opens one per request, so every second request failed | deriving the id again once a socket is kept across requests
cut: crates/ai/src/openai_responses/encode.rs | && let Some(continuation) = options.continuation.as_ref() | the id it derived from history is refused on a new socket
cut: crates/ai/src/openai_responses.rs | previous_properties: Option<Value>, | the state only served the derived previous_response_id
ledger~: openai-codex login | and when the cached list is stale | and when the cached list is stale; each request sends the whole history, since Codex takes previous_response_id only on the socket that made the response
---
Codex tool loops failed on their second model request with ``Invalid `previous_response_id`.``. Yi no longer derives that field from history, so each request sends the whole history under the same `prompt_cache_key`.

Live matrix, `gpt-6.3-astra`, 2026-12-28:

| Transport | `store` | Follow-up request | Result |
|---|---|---|---|
| HTTP | false | whole history | accepted |
| HTTP | false | `previous_response_id`, tail or whole input | 400 `Unsupported parameter: previous_response_id` |
| HTTP | true | first request | 400 `Store must be set to false` |
| WebSocket, same socket | false | `previous_response_id` and tail | accepted |
| WebSocket, new socket | false | `previous_response_id` and tail | 400 ``Invalid `previous_response_id`.`` |
| WebSocket, same or new socket | false | whole history | accepted |
| WebSocket | true | first request | 400 `Store must be set to false` |

Codex CLI 0.180.0 keeps one socket for a turn, and its second and third responses name a previous response with `store` false. Matching it needs a socket that outlives one request. That is not built here.
