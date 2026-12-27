---
version: 0.1380.0
issue: Refs #2789
ledger~: desktop app | `shell::status_bar::tests::the_server_version_follows_each_initialize_and_a_difference_is_said`, T0) | `shell::status_bar::tests::the_server_version_follows_each_initialize_and_a_difference_is_said`, T0); as the terminal UI does, the chat heads its composer with the thread's goal, its state and the tokens spent of its budget, a turn that ended on `ask_user` puts a card over the composer whose option buttons (or 1 to 9, s to skip) send the answers as the next prompt, the document view folds each thought to a line a press opens, Option-Down opens a child agent's chat, Option-Left and Right step to its siblings in the same tab and Option-Up goes back, and the status bar counts the repository's changed paths beside the branch and says how much of the requests was read from cache (`chat::pane::tests::ask`, `chat_doc::view::tests::a_thought_reads_as_one_line_that_a_press_opens_in_place`, `shell::view::tests::children::option_arrows_walk_from_the_thread_to_its_children_and_back`, `shell::view::tests::the_status_bar_counts_changed_paths_beside_the_branch_and_the_cache_share`, the `chat/asked`, `chat/answered`, `chat-doc/thought` and `shell/cached` scenes, T0)
---
Yi Desktop's chat and status now show what the terminal UI shows:

- **Goal.** The thread's goal sits over the composer, as the terminal heads its plan panel:
  `Goal <objective> · <state> · <spent>k/<budget>k`.
- **Question card.** A turn that ended on an `ask_user` call puts a card over the composer with
  the question and a button an option, each with what it costs or buys. A press, or its digit,
  sends the option as the next prompt; Skip (or `s`) sends the terminal's skip sentence; typing in
  the composer answers in your own words. Several questions page one at a time and go as one
  prompt, `question → answer` a line. Just chat shows the same card.
- **Thoughts in Just chat.** The document view drew no thoughts; each is now a folded line that a
  press opens in place, as in the chat pane.
- **Keys between agents.** Option-Down opens the chat of the thread's first running child,
  Option-Right and Option-Left step to the next and previous sibling in that same tab, and
  Option-Up goes back to the parent's chat. In the composer, Left and Right do this only while
  nothing is written, as in the terminal.
- **Status bar.** The branch is followed by `+N`, the paths the repository has changed, and the
  cost by `N% cached`, the share of what the requests held that was read from cache.

The terminal's sources row is not drawn. It is the compact form of a run of reads, standing in
for their rows; Desktop already draws each read and search as its own row naming its target, as
its mockup record has them. Drawing the row under them repeated every name and split a run of steps
the record keeps together, and folding the run into it would hide what each step found. Which form
a pane uses is a design decision still to make.

The subscription quota the terminal shows is not drawn: the server sends it only as the text of
`/quota`, never as a fact a client can show. The terminal's `0% cached`, shown where a cache read
was expected and none happened, needs the model's cache price, which the server does not send
either, so the bar says a share only once a read happened.

Recording the fixture found a server fault: with an active goal, the prompt that answers an
`ask_user` question was replaced by the goal's continuation prompt and never reached the session.
