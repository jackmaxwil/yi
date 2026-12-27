---
version: 0.1625.0
decisions: D950, D951
issue: Closes #3208
shares: #3272 each adds its own entry to the same lists of messages, slots, scenes and tests; it lands after this one and takes it in
shares: #3141 it changes how a call is walled, and this adds a debugger that a session keeps
shares: #3218 it edits the console's drive tests, which this holds only through #3247, and that lands first
shares: #2823 both add a test module to the one list of them
shares: #3270 each adds its own entry to the same lists of modules, tests, scenes or design rows
shares: #3268 each adds its own entry to the same lists of modules, tests, scenes or design rows
shares: #3267 each adds its own entry to the same lists of modules, tests, scenes or design rows
shares: #3266 each adds its own entry to the same lists of modules, tests, scenes or design rows
shares: #3265 each adds its own entry to the same lists of modules, tests, scenes or design rows
shares: #3262 it edits the skill's phrases, and this names debug:// in its text
shares: #3261 it edits the skill's phrases, and this names debug:// in its text
growth: +7479 the debugger as one part of the host: its process and connections (`runtime/src/debug/link.rs`), its session with threads, frames, variables, watches and output, which debugger runs a file and what is built first, the project's breakpoints that follow a draft, the page the model reads, the shapes and rules every app shares (`yi_types::debug`, `yi_types::dap`), and the console's pane with its keys and gutter; weighed for deletion: Desktop's own client and its shared feed (deleted, 2,300 lines under `desktop`), a debugger in each app (refused: it dies with the app), an adapter Yi installs (refused: a second Python and a Node program to keep current), and a tool that steps for the model (refused: the model reads and the person moves)
raise: crate acp +74
raise: crate console +2145
raise: crate runtime +4019
raise: crate tools +223
raise: crate types +1018
raise: comments +345
raise: tests +4229
cut: desktop/crates/core/src/feed.rs | pub const DEBUGGER: FeedId = FeedId::new(yi_types::acp_feed::SHARED_FEEDS[1]); | a phone asks the host for the debugger itself; it is no longer a copy of the Mac app's rows
cut: desktop/crates/panes/src/debugger/desc.rs | fact(row, "Changed at", "changed_at"), | where a value last changed came from the same lldb stop, which is gone
cut: desktop/crates/panes/src/debugger/pane.rs | row_command(desc::STOP_WHEN_CHANGES, "Stop When It Changes", VARIABLES), | only lldb could stop when a value changed, and every app drives every debugger alike
cut: desktop/crates/panes/src/debugger/pane/header.rs | const ADAPTERS: [&str; 2] = ["LLDB", "GDB"]; | the header names the one debugger that runs, not two of the five
cut: desktop/crates/sources/src/lib.rs | pub mod dap; | the debugger runs on the host; the app keeps no client of its own
cut: none desktop/crates/app/src/shell/view/tests/tools.rs
cut: none desktop/crates/app/tests/journeys.rs
cut: none desktop/crates/panes/src/debugger/console.rs
cut: none desktop/crates/panes/src/debugger/pane/scenes.rs
cut: none desktop/crates/panes/src/debugger/pane/session.rs
cut: none desktop/crates/panes/src/debugger/pane/side.rs
cut: none desktop/crates/panes/src/debugger/pane/tests.rs
cut: none desktop/crates/panes/src/debugger/source.rs
cut: none desktop/crates/panes/src/debugger/source/plain.rs
cut: none desktop/crates/panes/src/debugger/states.rs
cut: none desktop/crates/phone/src/start/far/page.rs
cut: none desktop/crates/phone/src/start/far/shared.rs
cut: none desktop/crates/phone/tests/journey.rs
cut: none desktop/crates/sources/src/dap/client.rs
cut: none desktop/crates/sources/src/dap/client/adapter.py
cut: none desktop/crates/sources/src/dap/client/fixtures/probe.jsonl
cut: none desktop/crates/sources/src/dap/client/session.rs
cut: none desktop/crates/sources/src/dap/client/session/rows.rs
cut: none desktop/crates/sources/src/dap/client/tests.rs
cut: none desktop/crates/ui/src/code/view.rs
cut: desktop/crates/panes/tests/support/rows.rs | pub const DEBUGGER: [&str; 8] = [ | the list of debugger buttons that did nothing is empty, since the host carries out every one
cut: desktop/crates/phone/src/root/tests/rows.rs | // A phone's debugger panel watches the Mac's, so these reach no debugger from here. | a phone drives the host's debugger itself, so no button is excused
cut: desktop/crates/phone/src/root/tests/all.rs | for slug in ["debugger", "lsp"] { | the debugger is the host's own on a phone too, so its panel no longer asks for the Mac app
cut: none crates/console/src/app.rs
cut: none crates/console/src/app/editor.rs
cut: none crates/console/src/app/navigator.rs
cut: none crates/tools/src/diff.rs
cut: none crates/tools/src/process.rs
cut: none desktop/crates/panes/src/acts.rs
cut: none desktop/crates/panes/src/code_view/pane.rs
cut: none desktop/crates/ui/src/list/view.rs
cut: none docs/YI_DESIGN.md
cut: none desktop/docs/architecture.md
cut: none crates/console/src/editor_view.rs
decision: the debugger is part of `yi-runtime`, one a session, started only when a person debugs and shown alike by the console, the Mac, the iPhone and the iPad through `_yi/debug`; Desktop's private debugger and its shared feed leave, and design §1.2 keeps only resident LSP servers out of the core | the owner, 2026-12-24, of the IDE plan's stage 2, and "yi tui desktop and ios mobile must have parity": a debugger inside one app dies with it, and a phone could only watch it | delete `_yi/debug`, `runtime/src/debug`, `acp/src/debug.rs` and the console's debugger pane, and give Desktop its client back from this change's parent
decision: a debug adapter is found, never installed: `debugpy` in the project's own Python, `js-debug` in `~/.yi/debug/js-debug`, `lldb-dap` or `gdb` from the system, and a missing one is answered with its install command | the plan, 4.8: nothing installs itself; an adapter Yi pinned would be a second Python and a Node program to keep current | add a `yi plugin` row for the adapter and look there first
ledger=: debugger | 17.1, 17.4, 17.5 | core | H | L | `_yi/debug` runs one debugger a session in the worker and every app shows it: Rust, C and C++ through `lldb-dap` or `gdb`, Python through the project's own `debugpy`, JavaScript and TypeScript through `js-debug`; breakpoints with conditions and log text are the project's, kept in `~/.yi/breakpoints` and found again by their line's text however a file is edited; a missing adapter shows its install command and a file that does not build its compiler's errors; an end asks the adapter and then ends the program it started with the children in its group, never one attached to; no timer ends a run; the model reads at `debug://` what a person's app has fetched, secrets hidden, and cannot fetch more or move the program (`debug_wire::two_apps_hold_one_paused_program_in_step`, `debug_wire::a_killed_server_leaves_no_debugger_and_no_program`, `console_debug::a_program_is_stopped_read_and_stepped_from_the_console`, `console_debug::a_press_beside_a_line_sets_its_breakpoint_and_the_pane_edits_it`, T2; `debug::python_runs_under_debugpy_from_the_projects_own_environment`, `debug::javascript_runs_in_the_session_js_debug_asks_for`, `debugger::pane::tests::the_paused_stop_shows_its_header_lists_console_and_the_rule`, T0)
ledger~: desktop app | on a paired phone, Language servers and Debugger open and show the rows Desktop on the host shows | on a paired phone, Language servers opens and shows the rows Desktop on the host shows
---
The debugger moved from the Mac app to the host, so the terminal, the Mac, the iPhone and the
iPad all start, pause and step the same program, and one app can close while another carries on.
It now debugs Python and JavaScript or TypeScript beside Rust, C and C++. Breakpoints belong to
the project: they survive a restart, follow their line however the file is edited, say so when
that line cannot be found or the file is newer than the program, and can carry a condition or print a text without stopping.
While a timeline or a file's clashes cover its text, no breakpoint can be set there. In the terminal ⌥d opens the debugger, F5 starts
and continues, F9 sets a breakpoint. A debugger that is not installed shows the command that
installs it. Yi can read at `debug://` what your debugger shows and still cannot move the program.
A debugged program runs with your own rights, outside the chat's sandbox, as the terminal pane
does. The two Mac buttons that stopped a program when a value changed are gone.
Every button, menu row and key of the debugger does something or is off with the reason, such as
"Nothing is paused" or "Put the caret in a line first".
