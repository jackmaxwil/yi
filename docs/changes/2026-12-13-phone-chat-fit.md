---
issue: Closes #2963
shares: #2962 it rewrites `thought` in messages.rs; this branch adds four lines to the notice loop in `range`, another function
shares: #2943 its step.rs hunks are the pairing replies; this branch changes only `gone`, which a refused child replay calls
shares: #2920 it adds the child-transcript pane's folds to threads.rs and turns.rs; this branch adds one `Fact` variant and its arm, and one check in `Thread::event`
shares: #2911 it reconciles the final answer in turns.rs; this branch adds one `Fact` variant and returns it from `absorb`'s message arm
shares: #2908 it adds one line to the result's press in tools.rs; this branch changes the row's verb and widths
shares: #2928 panes/src/lib.rs comes from #2867, the base this branch stands on; this branch does not edit it
shares: #2886 phone/src/root.rs and its tests come from #2867, the base this branch stands on; this branch does not edit them
cut: desktop/crates/panes/src/chat/tools.rs | let aimed = row().grow(1.0).min_w(60.0).gap(6.0).center_y(); | a grown command had no width of its own and got only what the preview left; the preview grows instead
cut: none desktop/crates/app/src/shell/view/scenes.rs
cut: none desktop/crates/panes/src/thread_list.rs
cut: none desktop/crates/phone/src/root/tests.rs
cut: none desktop/crates/ui/src/chrome/tabs.rs
cut: none desktop/crates/panes/src/chat/pane/agents.rs
cut: desktop/crates/panes/src/compact.rs | None => el().grow(1.0).w(0.0), | an empty slot kept its room, which pinned Chat and All to the ends with nothing between; the buttons now share the bar
---
Yi Desktop's chat fits a phone (the owner's read of real sessions on an iPhone 17 Pro, 402
points wide, whose chat pane is about 289 of the view's points).

- A tool row gives its command the room first. The command was a `grow` with no width of its
  own, so it got only what the result left: the real `git … && printf …` row drew its command 97
  points wide beside a 95-point result. The command is now sized by its words and the result
  gives up room twenty times as fast, so a long result shortens or goes before the command is
  cut, and the duration stays.
- In a window sized for a finger, a tool row whose icon says what it did (Ran, Read, Showed,
  Searched, Edited, Waited, a job's and a watch's clock) draws no verb word: the command or path
  starts at the icon. The verb stays in the row's label for a screen reader; a tool with no icon
  of its own (`ipython`, `todo`) keeps its name. A Mac's rows are unchanged.
- An allowed call answered within a second of being asked no longer carries an `Allowed · waited
  0:00` line under it, on a phone or a Mac: nobody waited, and five of them filled a phone's
  screen. A denial, and an allow a person took a second or more over, keep the line.
- A phone's child row names the child by what it ran, its latest call's command or path, else
  its task, where a Mac's names it by its host name (`Bash50 4`). The host name stays in the
  row's label.
- A child whose end reached the parent only as the host's notice (`[subagent bash50-4
  (sub-a59f48db) interrupted]`, as the owner's session stored it: spawned, then that line, with no
  update or trail saying it ended) read `Starting` with its clock running a day later and a Stop.
  The notice is now read as the child's exit (finished, interrupted, reaped, repossessed, failed
  or ended), live and from a stored session alike, and its row reads `Stopped` with its clock
  still. The notice is no longer drawn as a `Note` row when the thread knows the child: its row
  says it, as the terminal UI's card already did. A child the server refuses to replay is no
  longer made a row when the app never knew it, and a known one reads `Ended` with its clock
  still.
- The narrow view's bar shares its width evenly among the buttons it has, as an iOS tab bar
  does; an empty slot no longer keeps its room, so Chat and All are no longer pinned to the
  ends with nothing between.
