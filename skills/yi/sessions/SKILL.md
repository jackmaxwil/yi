---
name: sessions
description: Start or offer a full session, or find and open another session. Use when work belongs in a separate session, when the user asks to find a past session, or when the current session should let the user choose where a task runs; not for subagents.
covers: tool:session_new, tool:session_search, tool:offer
match_phrases: |
  ask: past session | previous session | recent session
  ask: session from yesterday | session where we | search sessions
  ask: search past sessions | read recent session | read last session
  ask: last time we | while ago we | see where we left off | open new session
  ask: start new session | start a separate session | run in separate session
  ask: switch to session | resume the session | read old session
  ask: find the session where
near_miss: |
  Delete old sessions from the redis store.
  Why is the session cookie missing?
  Schedule a grill session with the team.
  The session list renders too slowly.
---

# Sessions

Three tools reach full Yi sessions. A subagent is a child of this session; a full session has its own transcript, its own model turns, and a place in the user's session list.

Use `session_new` when the user wants a full session started now. Give it a self-contained task prompt and, when the work has a name, a short title. The tool card carries an Open session action; pressing it opens the new session and submits the prompt there. Do not also mail the prompt to the session, or it arrives twice.

Use `offer` when the user should decide whether a task stays here or moves to another parent. It presents one to three tasks, each with `✓ Do <title> here` and `↗ Start <title> in a new parent` rows. It ends the turn. The click arrives as the next message: if the user chose `Do here`, carry the task out in this session; if they chose a new parent, call `session_new` with that title and prompt, then stop. Do not create the session before the click.

Use `session_search` to find another full session by a word or phrase from its transcript, or with an empty query to list recent sessions. It searches this repository by default; set `all` when the session may belong to another repository. The current session is left out. Each result carries an Open session action, so the user can jump straight to it.

If `session_new` reports that sessions are unavailable, this runtime has no session store; say so rather than spawning a subagent as a substitute. If a search finds nothing, broaden the words, try `all`, or list recent sessions before reporting that no session matches.

To delete a session for good, `yi sessions rm <id>` takes everything it left: its transcript and its children's, kernel, board with saved output, mail and clocks. The apps' Delete does the same. A running session is refused first (`yi kill <id>`). Nothing deletes a transcript or a session's saved output by age, so a session stays until someone deletes it.

When the user wants a session kept within reach, point them at `/pin`: it pins the current session to the top of every session list (console, terminal, Desktop and phone) or unpins it, and the pin is the daemon's, so it shows everywhere. `/pin` is the user's to type; there is no tool for it. In the console the pin key (⌥p) pins the session the sidebar or the command palette has picked, Desktop pins from a row's menu or its hover pin, and the phone from a long press on a row. `/sessions` lists pinned sessions first, marked ▴.
