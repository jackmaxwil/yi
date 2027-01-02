---
version: 0.1672.0
decisions: D996, D997, D998, D999, D1000
issue: #3347
cut: none crates/acp/src/daemon/pty.rs
cut: none desktop/crates/app/src/seen.rs
decision: a client lets a session go ten minutes after its last view of it, if it does no work and no child of it does: it asks `_yi/detach` of the server, frees its copy, and asks for the whole session when it is next opened; a server that does not know the request is asked once, and a session it refuses to let go of is not asked about again | every session ever opened stayed attached until the client quit, which kept its worker alive and its transcript in memory twice | drop the request from the clients
decision: Yi Desktop on the Mac closes its connection to the server after ten minutes with no window on screen and no running work, its own list of the sessions not counted; the phone never closes its link this way; the next look, a click on the menu-bar item included, connects again at once | a hidden app held the daemon up for as long as the Mac ran; while the link rests, work started from elsewhere is not told of | one condition
decision: a page, a file watch, a git poll and a log tail stop while no window on screen shows them, and start where they were on the next look; a page a pane still holds is frozen, never closed | ten git processes every two seconds ran under a hidden window | one condition
decision: closing a Terminal tab of Yi Desktop signals the shell's own process group and nothing else, so a job started there with `nohup` or in a group of its own runs on; the console and the daemon end every process of the closed terminal | the app's shell is its own child on this machine, and a search of every process for its terminal is not in it yet | share the daemon's search
decision: a client refuses a message over the 32 MiB one line to the daemon may hold, and leaves its words and pictures in the box | the daemon takes no longer line, and the console sent such a prompt again on every new connection | the one limit, `LINE_MAX`
ledger+: desktop app | what no window shows takes no work: files, git, logs, page frames and the orb stop under a hidden window and go on with the next look (`shell::view::tests::outside::a_hidden_window_rests_its_files_git_logs_and_page_until_it_is_back`); the shells of a pane closed for good or of a deleted session end, and a living session's stay (`shell::view::tests::outside::the_shells_of_a_closed_pane_and_of_a_deleted_thread_end_and_no_others`)
ledger+: desktop app | a memory warning on the phone sends what was typed last to the host and lets go of chats not on screen (`root::tests::a_memory_warning_keeps_the_words_typed_last_and_lets_go_of_chats_not_on_screen`); picking another host keeps the phone's own settings (`hosts::tests::another_host_keeps_the_phones_own_settings_and_their_file`)
ledger+: desktop app | a message too large for one line to the daemon stays in the box with its pictures, and the size and the limit are named (`chat::pane::tests::queued::a_message_too_large_for_one_line_stays_in_the_box_with_its_pictures`)
ledger+: console chat pane images | pasted pictures too large together for one line to the daemon stay in the box with the words, and the size and the limit are named (`input::tests::a_console_prompt_too_large_for_one_line_stays_in_the_box`)
ledger+: console terminal pane | closing the pane ends its shell and every job it started, one that ignores the hang-up included, as the daemon ends its own (`a_closed_console_pane_takes_its_shell_and_every_job_that_ignores_hangup`)
ledger+: console browser pane | a page behind another tab draws no frames until it is shown again (`app::browser::page_tests::a_page_no_pane_on_screen_shows_stops_drawing_and_lives_on`)
---
Yi Desktop, the phone app and the console now let go of what no one sees.

- A window says once whether anyone can see it, and every source, page and animation reads that one
  flag. Files, git, logs, page frames and orbs stop under a hidden window; the next look reads them
  again. Nothing is drawn or worded differently.
- A Terminal pane that is closed for good, and a session that is deleted, end their shells. A living
  session's shells stay, seen or not. A session counts as deleted once two lists in a row leave it
  out, since a list passes over one whose file it could not read.
- The console ends a pane's shell the way the daemon ends its own: a hang-up first, then a kill for
  every process of that terminal that did not go. A Terminal tab of the Mac app signals only the
  shell's own process group, so a `nohup` job started there runs on.
- A session left for ten minutes is given back to the server with the new `_yi/detach` request and
  freed in the client. It comes whole when it is opened again. Sessions at work, with a running
  child, or with words typed in the console's box are kept.
- After ten minutes with no window on screen and nothing running, the Mac app closes its connection.
  The phone never closes its link this way.
- A message too large for one line to the daemon, such as one with four large pictures, is refused
  before it is sent. The words and the pictures stay in the box, and the size and the limit are named.
- Both apps wait longer between failed tries, up to a minute for a far host and two seconds for this
  Mac's own server, and only an answered request counts as a connection that works. A phone whose
  request goes unanswered connects again instead of waiting on the dead link, and a large message has
  the time its upload takes.
- Decoded pictures, coloured text, parsed diffs and open files are kept to a size in bytes, not to
  a count, and what one redraw uses is never put out by the rest of it. What was held for a deleted
  session goes with it, except words no server has.
- On a memory warning the phone hands over what was typed and drops chats not on screen.
- Picking another host on the phone kept its settings only until the next start: the new host's
  window had no file to save them to. It has now.
- A pasted picture's copy goes when the picture is taken off the message or its session is deleted,
  and the sound a notice plays is one file, used again. A page engine's profile has the name that
  the sweep of crashed ones reads.
- Forgetting a host on the phone tells that host to send no more notices, and clears its plugins.
