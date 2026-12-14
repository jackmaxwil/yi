---
version: 0.1492.0
decisions: D885
issue: Closes #2995
growth: +233 the daemon's `/pin` verb and the one `set_pin` both pin calls share, the solo `/pin` client and the pin-ordered `/sessions` listing in yi-runtime (the ledger reader moved there from yi-acp, not copied), the palette's pin key and the sidebar and palette marks in the console, and their in-file tests; weighed for deletion: a second pin store in the session file (a new noun beside the ledger, cut), a solo fallback that writes the ledger itself with no daemon (cut, the daemon owns the file), and a rail mark (cut, the rail lists pins first already)
raise: tests +219, comments +8, crate acp +43, crate console +23, crate runtime +166, crate tui +1, crate types +3
decision: `/pin` is the daemon's own slash verb, answered from its ledger for any client and toggling the pin `_yi/pin` sets, so a pin made on any surface shows on every list; the solo TUI pins through the default daemon's socket with its `cwd`, and lists pins from that daemon's ledger file | the owner asked to "add pinnable chats across tui, desktop, and ios", and the ledger already held every pin the console, Desktop and phone lists draw; a second store per app, or a pin fact in the session file, would be a new noun beside it | drop the `pin` arm of the daemon's slash verbs and the solo port's `pin`
shares: #2992 phone root.rs only gains one secondary-press handler on the root column
shares: #2988 thread_list.rs only adds a pin button and mark to a row; phone root.rs one handler; root/tests.rs one appended test; context.rs only makes PIN_ICON public
shares: #2981 daemon.rs only folds `_yi/pin` into a shared set_pin and moves the ledger reader to yi-runtime
shares: #2980 daemon.rs only folds `_yi/pin` into a shared set_pin and moves the ledger reader to yi-runtime
shares: #2973 threads.rs only guards one pinnedMs read; thread_list.rs only adds a pin button and mark; phone root.rs one handler; root/tests.rs one appended test
shares: #2968 threads.rs only guards one pinnedMs read; thread_list.rs only adds a pin button and mark; phone root.rs one handler; root/tests.rs one appended test
shares: #2966 thread_list.rs only adds a pin button and mark; phone root.rs one handler; root/tests.rs one appended test; context.rs only makes PIN_ICON public
shares: #2943 daemon.rs only folds `_yi/pin` into set_pin; handover.rs one `pin` arm and one appended test; phone root.rs one handler; root/tests.rs one appended test
shares: #2868 daemon.rs only folds `_yi/pin` into set_pin; serve_daemon.rs one appended journey
shares: #2867 thread_list.rs only adds a pin button and mark; phone root.rs one handler; root/tests.rs one appended test
cut: none crates/acp/src/daemon.rs
cut: none desktop/crates/panes/src/thread_list.rs
ledger+: daemon (ACP-router supervisor + worker/root) | `/pin` on any client's `_yi/slash` flips the session's pin in the ledger, and with a `cwd` pins a session the daemon never served, which is how the solo TUI pins (`serve_daemon::slash_pin_flips_a_pin_even_for_a_session_the_daemon_never_served`, T2)
ledger+: console sidebar | a pinned row wears ▴, `/pin` moves the row at once, and the command palette's pin key (⌥p, ⌘⇧K) pins the session it has picked (`drive::the_palettes_pin_key_pins_the_picked_session_and_marks_it`, T0)
ledger+: TUI | `/sessions` and `yi sessions` list pinned sessions first, each row ending in ▴, from the default daemon's ledger (`slash::tests::a_pinned_session_heads_the_listing_with_its_mark`, T0)
ledger+: desktop app | a sidebar row shows a pin under the pointer and keeps it as its mark once pinned, a long press on a phone row opens its menu with the pin, `/pin` is in the composer's menu, and a folder's list no longer clears the pin the daemon's list gave (`pinned::the_pin_under_the_pointer_pins_its_row_and_stays_as_its_mark`)
---
A chat can be pinned to the top of every session list from every surface, and one pin shows on all of them. The daemon already kept a pin per session in its ledger (`_yi/pin`, `pinnedMs` on its `session/list`), and the console sidebar, Desktop's sidebar and the phone's list drew a Pinned group from it; what was missing was a way to pin from most places, and a mark on the row.

- `/pin` pins or unpins the current session. The daemon answers it itself, so the console, Desktop and phone composers all reach the same ledger; the solo terminal (`yi --solo`) sends it to the default daemon's socket with its folder, so the daemon can pin a session it never served. With no daemon running the solo terminal says so and that `yi` starts one.
- The console's command palette pins the session it has picked with the pin key, marks pinned sessions ▴, and the full sidebar marks a pinned row ▴. A `/pin` re-lists at once instead of waiting for the five-second poll.
- The solo terminal's `/sessions` and `yi sessions` list pinned sessions first, in pin order, each row ending in ▴ so it still opens on its id, read from the daemon's ledger file. A daemon started with `--socket` elsewhere is not the one it reads.
- Desktop shows a pin button on the row under the pointer, keeps it on a pinned row as its mark, and offers `/pin` in the composer's menu. The phone opens a row's menu on a long press, the same menu as the Mac's right click, whose first item pins.
- Fixed: a folder's `session/list`, which carries no pin, cleared every pin it listed until the daemon's own list came back, so Desktop's Pinned group blinked out on each poll.

The ledger reader moved from `yi-acp` to `yi_runtime::slash` so the solo terminal can read pins; the daemon's `_yi/pin` and `/pin` share one `set_pin`.
