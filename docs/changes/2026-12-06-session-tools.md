---
version: 0.1398.0
issue: Closes #2682
shares: #2697 additive session and offer rows touch the shared TUI and console card files; no rework of that PR's lines
shares: #2692 one additive session row block in the shared runtime and console files
shares: #2691 the console offer hit row is additive beside that PR's changes
shares: #2688 additive rows and one tool wiring line; no shared line changes
shares: #2660 one additive wire_tools call in wiring.rs; not a rework
growth: +844 session start, search and offer tools with their two-choice cards; weighed deleting the console hit wrapper, kept it because console pane ids are not TUI pane ids
raise: tests +186, comments +6, crate console +108, crate runtime +441, crate tui +310
ledger+: mail between sessions | `session_new` starts a real full session in the session store, not a child, `session_search` finds full sessions by transcript text or lists recent ones, and `offer` lets the user choose whether a task stays here or goes to a new parent session
ledger+: TUI | a session tool card draws one `↗ Open session` row per session; an offer card draws `✓ Do <title> here` and `↗ Start <title> in a new parent` rows, all hit-tested like buttons
ledger+: console right-click menu and pane close mark | a session tool card's action rows are hit-tested as `SessionOpen` controls, and an offer card's rows are hit-tested as `Offer` controls that send the chosen prompt
---

Yi can now start a real full session for work that deserves its own window, instead of forcing every piece of work through a subagent. `session_new` writes a normal session into the same store the session list reads, with a name and no parent, and returns a tool-card action. `session_search` finds full sessions by a transcript phrase, lists recent sessions with an empty query, stays in the current repository unless `all` is set, and leaves the calling session out.

The visible action is the same in both front ends: a `↗ Open session <title>` row on the tool card. The TUI hit-tests the row through `ChatHits.sessions`, switches the current pane to the session, and sends the prompt. The console maps the row to a `Hit::SessionOpen` control, opens or resumes the session in the pane, and sends the prompt once the resume lands.

Claude Code's `offer` is a task-suggestion surface, not a session launcher: its prompt asks for up to three real, file-pointed tasks, best first, and its task tools are separate from session creation. Yi borrows the useful part, a concrete next action the user can take, but attaches it to a real session the user can open and steer.

`offer` is the second tool and serves a different purpose. `session_new` starts a session immediately. `offer` presents one to three tasks with a `Do here` and a `Start in a new parent` row for each, ends the turn, and lets the user choose. The click arrives as the next message; the model does the task in place or calls `session_new` for another parent.