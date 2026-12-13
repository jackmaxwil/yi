---
version: 0.1376.0
issue: Refs #2369
ledger+: desktop app | a finished tool row is built once and kept until its call, its opened state, its folder or the theme changes, while a running or background-job row is built every frame; the shortcut map is built once until a pane list or a `keys.*` setting changes; the thread a window falls back to is found without sorting every thread (`chat::pane::tests::a_finished_tool_row_is_built_once_and_a_live_one_every_frame`, `menu::command_box::tests::the_map_is_kept_until_a_key_setting_changes`, `shown::tests::the_fallback_thread_is_the_first_the_list_shows`, T0)
---
Three costs every Yi Desktop frame that ran the view paid again, cut toward the 4.2 ms a frame
may take before a 120 Hz ProMotion display drops to 60 frames a second:

- A tool row whose call is done, failed or lost is kept between view runs until what it shows
  changes: the call's state, times, ask, arguments, result facts or output length, whether it
  is opened, its folder, its pane and the theme. Running rows and background-job rows, which
  read the clock and other calls, are still built every frame.
- The shortcut map is built once and shared, instead of by each of the top bar, the sidebar
  heads and the menu bar on every run; a changed key setting shows at once.
- With no thread picked, the window's thread is the first of the listed threads found in one
  pass, instead of a sort of every thread. Which thread that is does not change.
