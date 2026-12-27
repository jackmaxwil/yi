---
version: 0.1387.0
issue: Refs #2733
growth: +219 net src lines: the recall arm in the composer, the take-back verb with its ACP method, and the branch seeding. The first take-back lived in the run file and the seeding in the composer, and both moved to a seam rather than past the file ceiling; nothing else was worth deleting.
ledger~: TUI | headless drive mode | headless drive mode, up and down recalling the session's own prompts at the box's edge row and taking a message still waiting to be sent back into the box to edit (`input::up_edits_a_queued_message_instead_of_recalling_an_older_prompt`, T0; `input::a_resumed_session_recalls_its_own_prompts`, T0)
raise: comments +13
raise: crate acp +17
raise: crate console +12
raise: crate runtime +105
raise: crate tui +84
shares: #2736 both name a method in the ACP dispatch list; this adds `_yi/unsteer` and touches nothing of the config path
shares: #2730 the composer's command match and the port gain an arm and a seed; the schema deferral moves what is sent, not which keys send it
shares: #2729 a new arm in the app command enum and the bridge; the compaction trigger changes when a turn ends, not what the box holds
shares: #2728 a new arm in the app command enum and the bridge; the task board adds its own verbs
shares: #2726 both touch the rewind path: this seeds the recall history where a rewind resets the transcript, theirs adds the turns rewound to
shares: #2724 both name a method in the ACP dispatch list; the server handover adds its own
shares: #2705 both extend the session's tool surface and the console's command map; this adds one verb the box sends
shares: #2697 both change how the console answers a command; this forwards a take-back, theirs draws pictures
shares: #2692 both add a line to the console's request map; the shell hand-off adds its own request kind
shares: #2691 a new arm in the app command enum and the bridge; the background pane owns its rows
shares: #2688 both extend the tool and command vocabulary; the secret store owns its own verbs
shares: #2660 both regenerate the config page; this changes the keys paragraph, theirs the settings rows
shares: #2656 both regenerate the config page; this changes the keys paragraph, theirs the settings rows
raise: tests +191
shares: #2737 both name a method in the ACP dispatch list; this adds `_yi/unsteer` and touches nothing theirs
---

Up and down in the composer move the cursor inside a draft and do nothing else, so a prompt already sent has to be retyped to be read again or changed, and a message queued behind a running turn shows in the HUD but cannot be touched.

Up and down now carry the recall actions by default and give them to the box first: inside a draft with a row above or below the cursor they still move it, and at the edge row up recalls the last prompt, walking back through the session's own turns. Down walks forward and hands the unfinished draft back when it passes the newest entry.

A resumed session used to recall nothing, because the history was filled only by what the composer sent in this process. A replayed branch now seeds it from its own typed prompts, and a new session or a rewind clears it to the branch it shows.

When a message is queued, up takes that message instead of an older prompt: the newest one goes into the box and the session's queue drops it through a new take-back that matches the words and only the person's own messages. A run that already read the message is past taking back, so the box gets a notice and no second copy. One queued message per press is deliberate: walking a longer queue would mean re-queueing the ones walked past.

The route to the runtime is one command carrying the message's words, and the help text for the `keys` setting names the new defaults.
