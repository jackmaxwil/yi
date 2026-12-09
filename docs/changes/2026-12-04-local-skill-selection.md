---
version: 0.1382.0
decisions: D830
issue: Refs #1908
decision: skill selection is local only and never calls the remote classifier; command approval and injection screening keep their configured classifier (amends D297, D497 and D518) | the owner selected local-only skill routing, and the deployed skill consumer fired 14 times while erroring 2,978 times | restore SkillClassifier, its RuleEngine slot and its attach branch
ledger-: skill classifier
ledger=: classifier approvals and injection screening | 6, 5 | gated `models.classifier` | M | M | TypeSafe's Jev (`typesafe/jev-1.13`) through OpenRouter answers command approvals and marks outside text that addresses the agent; judged commands, the working directory and screened outside text leave the machine; every decision is journaled as `classify`, approval uses its configured timing and thresholds, and screening marks rather than withholds outside text (`session_faux::an_armed_classifier_never_selects_a_skill`, `classifier_e2e::a_flagged_page_reaches_the_prompt_marked_and_keeps_its_line`)
cut: crates/runtime/src/classifier.rs | pub struct SkillClassifier { | the remote skill consumer is deleted under local-only routing
cut: crates/runtime/src/rules.rs | classifier: Mutex<Option<Arc<SkillClassifier>>>, | rule reminders no longer have a second selector
cut: crates/runtime/tests/classifier_e2e.rs | const LAND: &str = "land"; | skill-choice fixtures leave with the consumer; approval and screening fixtures stay
cut: crates/runtime/tests/session_faux.rs | async fn an_unset_classifier_threshold_points_at_0_9_through_attach() -> Result<(), Box<dyn Error>> | the retired threshold behavior is replaced by a five-message no-socket regression
cut: evals/skill_labels.py | def main() -> None: | the remote skill classifier no longer consumes teacher labels
cut: evals/tests/test_skill_labels.py | from __future__ import annotations | the labelling tool and its tests leave together
---
Typed messages no longer leave the machine for skill selection. An armed classifier now emits one migration notice explaining that skill selection is local while approvals and injection screening are unchanged. A five-message faux session against a counting dead endpoint opens no socket and journals no `consumer: skill` record.

The skill-only threshold helper, `Sidecar` field, config field, settings row and labelling tool are gone. Config migration drops an old `classifier.threshold` key with a named explanation, so existing configurations still parse. Approval and injection-screening consumers, their thresholds, breaker behavior, journals and replay fixtures are unchanged.
