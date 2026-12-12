---
issue: Closes #2900
cut: crates/runtime/src/prompts/doctrine.md | offer two to four real options with a default, and proceed on the default | an unanswered options request no longer authorizes execution
cut: crates/runtime/src/prompts/identity.md | Do the work, then report it. Never hand the user steps you could take yourself, unless they | action is now scoped to a change the user requested, so answer-only requests stop before implementation
raise: tests +15
ledger~: identity + doctrine: the comprehensive prompt | the prompt teaches a stance, facts apart from opinions and register matching in plain words | the prompt teaches a stance, facts apart from opinions and register matching in plain words; questions, investigations, reviews, options, plans, and wording requests deliver their artifact without authorizing code changes (`prompt_drift::read_only_requests_stop_before_implementation`)
---
Questions, investigations, reviews, options, plans, and wording requests no longer authorize code changes in the model instructions. The always-loaded identity delivers the requested artifact and waits for an explicit implementation request. Diagnosis stops at the reported cause unless a fix was requested, an unanswered options request no longer proceeds on a default, and a written plan is a stopping point until execution is requested. Unattended runs and the prompt rewriter preserve the same request scope. The blocker-fix draft-pull-request exception remains scoped to an authorized change.
