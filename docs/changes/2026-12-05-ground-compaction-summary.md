---
version: 0.1319.0
issue: Closes #2679
raise: tests +20, crate context +18
ledger+: context P1–P19; prefix-aligned P7 | the summary prompt asks for errors and fixes, precise in-flight work, next steps tied to the latest user request, security-relevant instructions verbatim, and code and user-message pointers with a short explanation (`primitives::both_summary_prompts_ask_for_grounding_and_references`, T0)
cut: none crates/context/src/prompts.rs
---
A compaction summary now asks for the errors met and their fixes, what was in flight immediately before the summary, and next steps tied to the latest user request. Constraints include security-relevant instructions and prohibitions. Critical Context points to code by `path:line` or `path#TAG` and to user messages by `user://` address, each with why it matters, instead of copying whole files or messages. Both the first and update prompts carry the instructions, and the update prompt preserves earlier entries (`primitives::both_summary_prompts_ask_for_grounding_and_references`).

Seen red: `primitives::both_summary_prompts_ask_for_grounding_and_references` failed on the old prompt with `missing "Errors encountered and how they were fixed"`; the fixture is the prompt built by `build_summarization_prompt(None, previous)` for both the first and update forms.