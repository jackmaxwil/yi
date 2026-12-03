---
version: 0.1251.0
decisions: D715
issue: Closes #2562
decision: the plan is drawn in the transcript and its steps part it: a tool call's head has no rail and its output sits beside one, a folded thought is one row (`∴ thought · 24s · 338 chars`) that leads the call or the answer it led to, with the gap above it and none under, held until then so a step's own lines land above it, and opened where it stands by a press, a plan step opens with a blank row and a heavy line carrying its place, name and beads and closes with a thin rule carrying its name, the line it was closed on and how long it ran, the first prose after a call in a message that calls no further tool opens under a titled `Answer` rule carrying the call count and the time, the turn's receipt is a thin rule, and the gap between turns is one blank row; step lines are read from what each call's result says moved (the `[todo: …]` row the runtime writes, or a `todo` call's own listing) and never from the list, so a resumed session draws what the live one drew, timed on the entries' own clock; folded, the HUD's list is one pinned row (place, beads, the item in hand, the next) and the list itself shows only while it is new or while an item asks the user; every tool head is one tone with colour left for state, a command head folds after two rows, an exit code is said once on the head, and a written file's diff stops at the row budget; Yi Desktop draws the same structure in its own idiom: a finished step is one line that opens on a press, the step in hand stays open over its rows, a plan row sits above the composer and the side column lists the items; one reader of the row and of the listing lives in `yi_types::todo_row` for the runtime, the terminal and Desktop; an answer that names its running item done closes that item before the answer's own gate reads the list, on the answer's summary where no call landed under it, and a label that names a finished item leaves it finished (revises D204, whose folded list was a four-row window; revises the rule that a todo step is the HUD's alone and leaves no row; revises D201's card rail, which now runs beside the body only, and a rule joins it as chrome a copy drops;) | the owner asked for the todos to show in the terminal and Desktop, for "those lines in between sections on scrollback, just like how we added lines for the watcher/polling tool", and for "anything else you see that could be improved visually", then chose from options drawn on his own session: "I actually think 3 Ruled is easiest to read at a glance", and of the step variants "3D is best"; on the built console he cut the rule above every call, "the line between tool calls is too much", and chose "Steps": rules at plan steps and the answer only; and of a thought said only as a count on its call's row, "i still want to see expandable thinking in the scrollback"; in that turn of 29 calls and 447 rows there were 23 thought rows, one dim row for the whole plan, and 17 of 22 commands wrapped past one row | reversible per part in `crates/tui/src/section.rs` and `app/steps.rs` (drop the `Section` cells and the hold) and `desktop/crates/panes/src/chat/plan.rs`; nothing stored changed shape
ledger+: TUI | a tool call's output sits beside a rail and its head has none, a folded thought is one row that leads the call it led to and opens on a press, a plan step opens with a heavy line and closes with a thin one read from the calls' own results so a resumed session draws the same lines, the answer opens under a rule that counts the turn's calls, and the folded plan is one pinned row (`resume::a_recorded_planned_turn_draws_the_same_step_lines_live_and_resumed`, `resume::only_the_prose_that_ends_the_work_gets_the_answers_rule`, `tui_unit::a_thought_before_a_step_lands_under_the_steps_own_line`, `hud_todos::a_seen_list_folds_to_one_row_naming_the_item_in_hand_and_the_next`, `pane_scroll::a_thoughts_row_leads_the_call_under_it`, T1)
growth: +637 measured as console +12, runtime +51, tui +467, types +118. The terminal's share is the new section lines (`section.rs`: the rule, the four marks, the beads and the pinned row), the step reader and the thought hold (`app/steps.rs`), less what they replaced. Weighed for deletion and deleted: the rail's per-status colours, the per-tool hue table, the HUD's four-row fold window with its four tests (the pinned row replaced it, and nothing but tests still reached it), the `todo_finished` dim row, and the terminal's own two parsers of the todo row and listing (now the shared one in yi-types). Weighed and kept: `thought::head`, still the live thinking window's first row; the HUD's full list, which shows a new list and holds a question's options; the wait card's own two rules, which this design was modelled on
cut: crates/tui/src/card.rs | pub fn tool_hue(theme: &Theme, name: &str) -> Color { | every tool head is one tone and colour is left for state; the owner found "the mix of grey text, white text, and colored text is hard to glance at"
cut: crates/tui/src/hud.rs | const TODO_COMPACT: usize = 4; | folded, the list is one pinned row; the four-row window is gone and must not come back beside it
cut: crates/tui/src/transcript.rs | pub(crate) fn todo_finished(text: &str) -> Option<String> { | a finished list is said by its steps' closing lines and the receipt, not by a dim row at the end
cut: none crates/tui/src/app.rs
cut: none crates/tui/src/cell.rs
cut: none crates/tui/src/app/stream.rs
cut: none crates/console/tests/copy.rs
cut: none crates/console/tests/drive.rs
cut: none crates/runtime/src/ride.rs
cut: none crates/tui/src/diffview.rs
cut: none crates/tui/tests/cards.rs
cut: none crates/tui/tests/hud_todos.rs
cut: none crates/tui/tests/streaming.rs
cut: none crates/tui/tests/toolcells.rs
cut: none crates/tui/tests/tui_e2e.rs
cut: none crates/tui/tests/tui_unit.rs
cut: none desktop/crates/panes/src/chat/messages.rs
raise: crate console +12, crate runtime +159, crate tui +462, crate types +118, tests +913, comments +43
---
The plan is now drawn in the transcript, and its steps part it with lines.

In the terminal and the console:

- A tool call's first row has no bar; the bar runs beside its output only, so a command and what it printed read apart. Calls are parted by a blank row, as before.
- A folded thought is one row, `∴ thought · 24s · 338 chars`, directly above the call or the answer it led to, with the gap above it. In the console a press opens it where it stands; ctrl+o opens them all. Two thoughts with no call between them are one row.
- A plan step opens with a blank row and a heavy line: its place, its name and beads for the list (`━━ ▶ 2 of 5  Commit the change ━━━ ●━◉─○─○─○ ━━`). It closes with a thin line: `✓ 2 Commit the change · 1m 36s`, with the line of output it was closed on when that line is further up.
- The answer opens under `── Answer ──── 28 calls · 7m 46s ──`. Words written on the way to another call get no such line.
- The turn's receipt is the line that closes the turn. Turns are parted by one blank row.
- Once a list has been on screen for ten seconds it folds to one row above the composer: `Plan 2 of 5  ●━◉─○─○─○   ▶ Commit the change   next  Push it`. The full list still shows while it is new, and stays up while an item asks you a question.
- A tool's name is drawn in one tone; colour means state. A long command folds after two rows and says how many it folded. A failing exit code is on the command's row and is not repeated under it. A written file stops at the same number of rows as any other result. A failed call's reason is still shown whole.
- Copying in the console leaves the bar and the lines out.

A resumed session draws the same lines as the live one did, because the lines are read from what each call's result recorded, not from the list. Step times on a resumed session come from the session's own timestamps.

In Yi Desktop:

- A finished plan step is one line (`✓ 1 of 3 · Write the note · 1 step · 2.1 s · wrote note.txt`); pressing it opens the calls under it.
- The step in hand stays open, with its place, its name and beads above its calls.
- A plan row sits above the composer, and the side column lists every item with its mark.

Limits. A session recorded before calls named their todo draws steps only where a `todo` call started or finished one. Words written before a tool call, if they run to more than one paragraph, can still get the answer's line live, because the line is drawn before the call is known; a resumed session never does this. A step that the final answer closes gets no closing line.

Two faults in ticking a todo from a call, both hit by one recorded claude-haiku-5-5 turn on 2026-12-02, are fixed:

- An answer marked as finishing its own item (`todo: "t2 done"`) was held because that item was still open. The item is now closed before the answer's gate reads the list. Where no call landed under the item, the evidence is the answer itself: `` `answer`: <its summary's first line> ``.
- Naming an item that was already done started it again, so an answer that named it was held on a list it had just finished. Naming a finished item now changes nothing.
