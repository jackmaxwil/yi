---
version: 0.1559.0
issue: Closes #3129
cut: none crates/cli/src/args.rs
shares: #3125 crates/cli/src/main.rs: this branch adds the kill and ps modules and the stop-word refusal in dispatch; #3125 changes the improve verb elsewhere in the file
shares: #2823 completions/yi.bash, completions/yi.fish, completions/yi.zsh, crates/cli/src/commands.rs, crates/cli/tests/integration.rs, docs/reference/cli.md: this branch adds the kill, stop, ps and status verb rows and the --force and --turn entries; #2823 changes other entries in the same lists
raise: crate acp +124
raise: crate cli +552
raise: comments +10
raise: tests +518
growth: +677 `yi kill` and `yi ps`: 245 lines in kill.rs, 245 in ps.rs, 65 in the daemon's ps responder, plus the close bookkeeping and CLI wiring in existing files; weighed for deletion: a `--child`/`--job`/`--lane` flag family on kill (not added: the existing verbs cover them and ps prints each), a process registry for foreground runs (not added: the daemon socket is the scope), typed shapes in yi-types for the ps answer (not added: it answers `json!` beside the relay status)
ledger=: kill and ps | 17.1, 17.2 | core | M | M | `yi kill` with no target stops the daemon on this socket by the graceful path SIGTERM and the console palette take, and `--force` or `-9` takes its workers out at once; `yi kill <id or unique name>` stops one session (cancels its turn, ends its children, kills its background jobs, closes it, frees its lane, keeps the record); `yi kill --turn <session>` cancels the turn alone; `yi stop` is the same verb and `yi quit` or `yi exit` answer one line naming `yi kill` instead of reaching the model; `yi ps` (alias `yi status`) lists the daemon, its live sessions, non-idle lanes and active watchers, each row printing the command that stops it, with `--json`; `yi sessions rm` refuses a live session and names `yi kill`; `yi doctor` names the daemon pid and stop command (`kill_ps::kill_stops_one_session_and_ps_names_every_row_with_its_stop_command`, `kill_ps::kill_stops_the_daemon_and_force_skips_the_settle`, `kill_ps::kill_turn_cancels_a_running_turn_and_keeps_the_session_loaded`, `kill_ps::kill_takes_a_unique_name_and_refuses_an_ambiguous_one`, `kill_ps::ps_lists_held_and_orphan_lanes_and_watchers_with_their_stop_commands`, `kill_ps::sessions_rm_refuses_a_live_session_and_names_kill`, `kill_ps::a_stop_word_a_missing_daemon_and_the_ps_view_answer_without_the_model`, T2)
---

`yi kill` stops what it names. With no target it stops the daemon on this socket and everything the daemon serves, on the graceful path SIGTERM and the console palette already take: no new prompts, clients closed, kernels and lanes settled, exit 0. With a session id or unique name it stops that one session the way the console closes it: the turn is cancelled, children and background jobs end, the session unloads, its lane is freed and its record stays on disk. `--force` (also `-9`) takes the workers out at once, `--turn <session>` cancels only the turn and keeps the session loaded, and `--socket` names another daemon. `yi stop` is the same verb, and `yi quit` or `yi exit` now answer one line naming `yi kill` instead of sending the word to the model.

`yi ps` (alias `yi status`) lists the daemon with its pid, version and socket, the sessions it serves with state and age, the lanes that are held or left behind, and the active watchers. Every row prints the literal command that stops it, so a row copied from the listing is the command that ends it. `--json` gives the same rows to a script. Without a daemon the listing still shows leftover lanes and watchers.

`yi sessions rm` refuses a live session and names `yi kill`; help, shell completions and `yi doctor` carry the new verbs, flags and the daemon's pid.
