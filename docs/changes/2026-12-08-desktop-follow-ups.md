---
version: 0.1374.0
issue: Refs #2789
shares: #2690 both change the chat's messages.rs and chat/mod.rs; #2690 already conflicts with main there, where its pictures have partly landed
shares: #2691 both change the Desktop reducer, root.rs and the chat; #2691 already conflicts with main, which holds the job watching it adds
shares: #2692 both change the Desktop reducer, start.rs, root.rs, the wire frames and shown.rs; #2692 already conflicts with main, which holds the handoff it adds
shares: #2748 both change seen.rs, pane.rs and the pane picker; #2748 already conflicts with main on its own files
ledger+: desktop app | a Browser shown again after its last pane closed opens the address it showed, as the Report, IPython and Remote desktop pages ask for theirs again; New chat's mode and model chips say what the thread it makes starts on, the pick made there else the server's defaults from its last `session/new` answer, else "Default mode" and "Default model", never the thread shown before; New chat's branch chip lists the repository's checkouts and a pick starts the thread in that checkout on its branch with no lane of its own (`_meta.yi.launch.here`); a pin names the thread's folder as the console's does; a window that picked no thread opens the newest, pinned or not (`shell::view::tests::outside::a_browser_reopened_after_its_last_pane_closed_opens_its_address_again`, `shell::view::tests::home::new_chats_chips_say_what_the_new_thread_starts_on_not_the_shown_threads`, `shell::view::tests::home::new_chats_branch_chip_starts_the_thread_in_the_checkout_picked`, `wire::client::tests::replays::a_pin_names_its_threads_folder_and_its_answer_is_kept_then_dropped`, `shown::tests::a_window_that_picked_nothing_shows_the_newest_thread_pinned_or_not`, T0)
cut: desktop/crates/ui/src/shown.rs | .or_else(|| roots(wire).into_iter().next()) | a window that picked no thread opens the newest thread, pinned or not, where the first of the list was a pin
cut: none desktop/Cargo.toml
cut: none desktop/Cargo.lock
cut: none desktop/crates/app/src/shell/sidebar.rs
cut: none desktop/crates/app/src/shell/view.rs
cut: none desktop/crates/app/src/windows/hub/tests.rs
cut: none desktop/crates/core/src/reduce/step.rs
cut: none desktop/crates/core/src/reduce/step/commands.rs
cut: none desktop/crates/panes/src/chat/composer.rs
cut: none desktop/crates/panes/src/new_chat/view.rs
cut: none desktop/crates/sources/src/git.rs
cut: none desktop/crates/ui/src/menu/command_box.rs
cut: none desktop/docs/architecture.md
---
Five follow-ups the earlier Yi Desktop changes left.

- **Browser reopened.** Closing the last Browser pane stops its page engine but kept the old
  address in the bar, so a Browser reopened from the Panes panel showed that address over a
  blank page. It now opens that address again, the way the Report, IPython and Remote desktop
  panes ask for their pages again when they come back.
- **New chat's chips tell the truth.** The mode and model chips on New chat showed the settings
  of the thread looked at last, while the new thread starts on the server's defaults. They now
  show the pick made on New chat, else the defaults the server gave its last new thread, and
  until the app has seen one, "Default mode" and "Default model". Saving a setting in Desktop
  forgets the defaults it knew, since they may have changed.
- **A branch picker under New chat.** "on branch main" was a plain label. When the project's
  repository has checkouts (the main one and any `git worktree`), the chip opens a menu: the
  default, a checkout of the thread's own cut from the base, or one of those checkouts. A pick
  starts the new thread in that checkout, on its branch, working there directly rather than in
  a lane of its own (`session/new` with that folder and `_meta.yi.launch.here`). A branch with
  no checkout is not offered: Yi's server cuts a new thread's lane from the base only.
- **Pins name their folder.** Desktop's `_yi/pin` now carries the thread's folder (`cwd`), as
  the terminal console's does, so the server need not look for it on disk. A new recording,
  `desktop/fixtures/wire/pin.jsonl`, holds a real server answering it.
- **The newest thread opens first.** With no thread picked, a window opened the first row of
  the list, which is a pinned thread whenever one exists. It now opens the thread worked in
  last, pinned or not; the Pinned group still heads the sidebar.
