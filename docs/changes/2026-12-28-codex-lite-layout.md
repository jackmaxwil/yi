---
version: 0.1647.0
decisions: D972, D973
issue: Refs #3065
decision: a Responses Lite model gets its tools and system prompt as the first two `input` items, not as top-level `tools` and `instructions` | with the top-level fields every warm `gpt-6.3-astra` request re-billed about 11.4k tokens of system prompt, and Codex 0.180.0 sends neither field | delete `responses_lite_prefix` and its two conditions
decision: `read` names the document formats from a constant checked against the pinned wheel, not from the venv's own record (revises D171) | the record is empty until the venv is built, so a fresh home sent one tool table on turn 1 and another on turn 2 | read the formats back from `.bootstrap-version`
cut: none crates/kernel/src/bootstrap.rs
cut: none crates/runtime/tests/prompt_drift.rs
cut: none crates/runtime/tests/request_budget.rs
ledger+: openai-codex login | a Responses Lite model gets its tools and system prompt as the first two input items
ledger~: docs conversion (anydoc) | its description names the formats the venv recorded | its description names the pinned wheel's formats, the same before and after the venv is built
---
A Codex conversation on a Responses Lite model now reads its system prompt from cache. `input` opens with an `additional_tools` item, holding the tools in a `functions` namespace, and a developer message. Other models keep top-level `instructions` and `tools`.

Live over WebSocket on `gpt-6.3-astra`, 2026-12-28, share of a warm prompt read from cache:

| Prompt | Before | After |
|---|---:|---:|
| 16k | 28.4 to 28.7% | 96.4 to 97.0% |
| 50k | 77.4 to 77.5% | 99.1 to 99.3% |
| 100k | 88.9 to 89.0% | 99.6% |

In a fresh home `read` now names the same formats before and after the kernel venv is built. A venv whose converter failed to install still names them, and `read` then says the converter is missing.
