---
issue: Refs #2733
growth: +161 net src lines: the recall arm in the composer, the take-back verb with its ACP method, and the branch seeding. The first take-back lived in the run file and the seeding in the composer, and both moved to a seam rather than past the file ceiling; nothing else was worth deleting.
ledger~: TUI | headless drive mode | headless drive mode, up and down recalling the session's own prompts at the box's edge row and taking a message still waiting to be sent back into the box to edit (`input::up_edits_a_queued_message_instead_of_recalling_an_older_prompt`, T0; `input::a_resumed_session_recalls_its_own_prompts`, T0)
raise: comments +12
raise: crate acp +17
raise: crate console +6
raise: crate runtime +81
raise: crate tui +77
raise: tests +155
---

Up and down in the composer move the cursor inside a draft and do nothing else, so a prompt already sent has to be retyped to be read again or changed, and a message queued behind a running turn shows in the HUD but cannot be touched.

Up and down now carry the recall actions by default and give them to the box first: inside a draft with a row above or below the cursor they still move it, and at the edge row up recalls the last prompt, walking back through the session's own turns. Down walks forward and hands the unfinished draft back when it passes the newest entry.

A resumed session used to recall nothing, because the history was filled only by what the composer sent in this process. A replayed branch now seeds it from its own typed prompts, and a new session or a rewind clears it to the branch it shows.

When a message is queued, up takes that message instead of an older prompt: the newest one goes into the box and the session's queue drops it through a new take-back that matches the words and only the person's own messages. A run that already read the message is past taking back, so the box gets a notice and no second copy. One queued message per press is deliberate: walking a longer queue would mean re-queueing the ones walked past.

The route to the runtime is one command carrying the message's words, and the help text for the `keys` setting names the new defaults.
