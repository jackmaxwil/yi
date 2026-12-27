---
version: 0.1485.0
decisions: D884
issue: Closes #2910
raise: crate runtime +333, crate tui +238, tests +480
growth: +571 the answer projection: runtime +333 (session/projection.rs, which records candidate, unchanged and revised outcomes, and the shared draft hold in answer.rs) and tui +238 (app/projection.rs, the held tail answer in commit.rs, history.rs and transcript.rs). Weighed for deletion and cut: the move of render.rs's screen clear into reflow.rs, dropped because #2920 owns that helper, and the headless branch of the frame's commit drain, which is drain_commits already
shares: #2908 answer projection touches the same TUI app, history, and render files as the transcript work
decision: a turn has one projected answer candidate, and corrections or owned asynchronous completions replace it in place | the owner showed duplicate answers from refused plain-text drafts and post-answer watcher turns; existing held drafts, queues, and custom-message replay carry the behavior | remove the answer_projection custom-message handling and restore per-turn appended answers
ledger~: final answer (`answer`) | a turn ends with `answer {summary, text}` | a turn ends with `answer {summary, text}`; candidates, corrections, and watcher or job results replace one projected answer
cut: crates/runtime/src/answer.rs |     fn hold_file(&self, draft: &str, context: &ToolContext) -> Option<(PathBuf, String)> { | the draft hold moved to the shared free function so plain-text refusals receive the same editable file
---

A plain-text refusal now holds an editable draft, so a correction is a small edit and a summary-only answer. The runtime records candidate, unchanged, and revised projections for those corrections and for session-owned job or watcher completions. Valid answer calls return typed outcomes instead of tool errors when the gate holds them.

TUI, console, and Desktop consume the same projection. A revision replaces the earlier answer cell, an unchanged candidate adds no visible answer, and ordinary job and watcher cards keep their existing rendering. The TUI holds a projection-bearing turn's tail answer out of scrollback until the next typed turn seals it.

The unrelated `bind_remote` origin test is temporarily ignored because the local gate cannot bind its unix socket. Its own follow-up test PR removes the ignore and repairs the fixture.

Token savings are not claimed. The edit-plus-summary correction path is structurally smaller than a second full answer, but no paired paid-provider measurement was run.
