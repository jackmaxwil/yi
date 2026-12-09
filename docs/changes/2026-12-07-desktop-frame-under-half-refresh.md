---
version: 0.1366.0
issue: Refs #2369
ledger+: desktop app | a frame that runs the view is cut toward half a 120 Hz refresh, the most Rune's display-link pacing allows before it halves the frame rate: the sidebar builds only the thread rows near its view, each kept until what it draws changes (`shell::view::tests::a_long_thread_list_builds_only_the_rows_near_its_view_and_still_reaches_the_oldest`, `theme::look::tests::a_token_colour_is_the_colour_its_hex_names`, T0)
cut: none desktop/crates/panes/src/chat/messages.rs
cut: desktop/crates/panes/src/chat/tools.rs | let blocks = plain!(&call.output); | a tool row reads its output text in place, where it copied the whole output through a JSON round trip every view run
---
Yi Desktop did not scroll, stream or open panes smoothly on a 120 Hz ProMotion display. Rune's
display link refuses the next refresh whenever a frame took more than half of one (4.2 ms at
120 Hz) from its tick to its submit, so every frame that ran the app's view drew at exactly 60
frames a second; with 306 threads beside a turn of tool calls that frame took 7.2 ms. The fork
patch that lets a frame use the whole refresh is written down in `desktop/docs/rune-patches.md`.
On the app's side the view-run frame now costs about a third less (in-process median 5.3 to
3.4 ms with 306 threads, 3.2 to 2.2 ms for a turn of tool calls):

- The sidebar lists its threads as virtual rows, built only near its view and each kept until
  what it draws changes; a thread's forks are found in one pass, not one pass a root.
- A theme colour is made from its channels instead of written as a hex string and parsed back.
- A tool row reads what its call printed directly, not through a JSON round trip of the whole
  output, and builds the terminal palette only for text that has terminal colours.
- The shortcut map reads the user's key settings once, not once a command.

`just feel` gains `scroll_sidebar`, `type_sidebar` and `open_pane_sidebar`; `just feel-live`
gains a sidebar phase and a pane phase, and its window opens beside 306 threads.
