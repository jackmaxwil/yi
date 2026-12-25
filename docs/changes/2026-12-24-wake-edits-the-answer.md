---
issue: Closes #3216
decision: a turn that a job or a watcher opens after the answer was delivered may only edit that answer or end silently: the host holds the delivered answer in memory and prints its rows, `answer` with a `patch` of those rows puts the edited answer in its place (its projection is marked `edited`), `answer` with only `summary` ends the turn with nothing shown, and any other words are recorded `unchanged` and never drawn over the answer | the owner, 2026-12-24: "I just wanted Yi to be able to edit the final answer or stay silent. I dont want to only see the edit"; since D884 such a turn wrote a new answer that replaced the old one, and of 44 wake revisions in the owner's sessions 40 kept no line of the original; a refused answer is patched the same way, since no draft file was ever written: `write` and `edit` refuse the session store, and 106 of 106 held answers came with no draft; it amends D884 | drop `Draft::delivered` and the `edited` mark, and let a woken turn answer afresh
ledger~: final answer (`answer`) | a turn ends with `answer {summary, text}`; candidates, corrections, and watcher or job results replace one projected answer | a turn ends with `answer {summary, text}`; a correction in the same turn replaces one projected answer, and a watcher or job that returns later edits lines of it or changes nothing (`answer_turn::a_wake_edits_one_line_of_the_delivered_answer`, T1)
cut: crates/runtime/src/answer.rs | pub(crate) fn tool(handle: AnswerHandle, tools: &[Arc<dyn Tool>]) -> Arc<dyn Tool> { | the draft file route: `write` and `edit` refuse the session store, so no draft was ever written; the draft is held in memory and patched through `answer`
cut: crates/runtime/src/session.rs | answer_write: Mutex<Option<Arc<dyn yi_tools::Tool>>>, | it carried `write` to the draft file route, which is gone
cut: crates/runtime/src/session/answer.rs | pub(crate) fn set_write(&self, write: Option<Arc<dyn yi_tools::Tool>>) { | it carried `write` to the draft file route, which is gone
cut: crates/runtime/src/session/projection.rs | fn remember_calls(shared: &Arc<Shared>, content: &[Content]) { | the `attention` record it fed drew a repeated answer again after a job; a woken turn now edits the answer or changes nothing
cut: none crates/runtime/src/session/run.rs
cut: crates/tui/src/transcript.rs | if matches!(outcome, "revised" | "unchanged") { | only a record marked `edited` replaces the answer, so the outcome alone no longer decides
cut: crates/runtime/tests/answer_turn.rs | async fn a_mutating_reconciliation_with_the_same_answer_is_visible() -> TestResult { | it held the `attention` record, which is gone; the wake tests beside it hold what a job may do to a delivered answer
shares: #3212 .config/nextest.toml: this branch renames one answer test in the slow list, #3212 edits the yi-cli binary lines; they merge clean
shares: #3199 .config/nextest.toml: this branch renames one answer test in the slow list, #3199 removes two console rows; they merge clean
shares: #3141 .config/nextest.toml, session.rs, run.rs and wiring.rs: this branch changes how a delivered answer is held, #3141 adds language intelligence; one conflict in wiring.rs, where #3141 moves the tool list into `wire_attached_tools` and the `answer::tool` call there loses its second argument; conflict
raise: tests +290, comments +35, crate context +1, crate runtime +106, crate tools +47, crate tui +46
growth: +200 deleted the draft file route (`answer_write`, `set_write`, the tag header) and the attention gate; weighed a separate edit tool and letting `write` into the session store, and patched through `answer` instead
---
When a job or a watcher came back after the final answer, Yi wrote a short note about it, and the note was drawn over the answer: a 4,759-character answer became a 90-character line, on screen and again whenever the session was opened.

Yi now gets the lines of the answer it delivered. It can change the ones the result made wrong, and the answer is redrawn in place with every other line kept, or it can end the turn silently. A note, a fresh text or a plain reply no longer replaces the answer: Yi is told once to edit or leave it, and the answer stands either way. A Problem or Ready line is sent back to be edited in, so trouble the result brings is not lost.

Answers that such notes covered in older sessions show again when the session is opened, in the terminal, the console and Yi Desktop. The note itself stays in the session file.

The same repair reaches an answer Yi's own checks send back before you see it. Yi was told to correct a saved copy, but saving it was always refused, so it wrote the whole answer again. It now corrects the lines through `answer` itself.
