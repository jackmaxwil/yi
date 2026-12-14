---
version: 0.1525.0
issue: Closes #3027
shares: #3025 it changes the phone test harness's start and join helpers in root/tests.rs and the push registration in start.rs's connect; this branch adds one keyboard test in root/tests.rs and sets the served panels in connect, and its root.rs lines come from #3015 below it
shares: #3026 it moves the Hosts row in root.rs and one test helper in root/tests.rs; this branch adds one keyboard test in root/tests.rs, and its root.rs lines come from #3015 below it
shares: #3024 it changes the lock in root.rs and the lock tests in root/tests.rs; this branch adds one keyboard test, and its root.rs lines come from #3015 below it
shares: #2943 it adds the square-code fields to state.rs's Wire and the hosts screen in root.rs; this branch adds the served field to Wire, and its root.rs lines come from #3015 below it
cut: desktop/crates/core/src/settings/store/bar.rs | pub fn used_where(&mut self, kind: PaneKind, offered: impl Fn(PaneKind) -> bool) { | Changes and Terminal are pinned in the phone's bar and only its last slot moves, so no slot is picked by age
cut: desktop/crates/panes/src/has.rs | pub fn lacks(kind: PaneKind) -> Option<&'static str> { | what a host lacks is read from the panels the wire says it serves, not a fixed table
cut: desktop/crates/phone/src/start/far/tests.rs | fn a_local_link_starts_no_far_source() -> Check { | a phone joined to its own Mac reads Files and Changes from that daemon, as a far host's are read
cut: none desktop/crates/phone/src/root/tests.rs
cut: none desktop/crates/panes/src/compact.rs
cut: none desktop/crates/app/src/shell/view/tests/phone.rs
cut: none desktop/crates/phone/src/start/far/host.rs
ledger+: desktop app | on a phone, All lists as missing only a panel its host does not serve, under "Needs the Mac app"; a phone joined to its own Mac reads Files and Changes from that daemon; a host whose Yi is too old for a call says to update it there; the bar pins Changes and Terminal and only its last slot moves (`shell::view::tests::phone::all_lists_as_missing_only_what_the_host_does_not_serve`, `start::far::tests::a_local_link_reads_files_and_changes_from_its_daemon`, `shell::view::tests::phone::a_tile_fills_the_window_and_takes_the_bars_last_slot`, T0)
---
A phone's panels say what its host does and does not serve (the owner's simulator session of
2026-12-13).

- A phone joined to its own Mac reads Files and Changes from that Mac's daemon. Before, every
  feed the host fills was refused unless the link named a far host.
- All lists as missing only a panel the host does not serve, under "Needs the Mac app". Files,
  Code and Changes no longer sit under "The host does not send these yet" on a phone that fills
  them, and Hosts is no longer pressable there.
- A panel that failed says "not available" on its All tile, not "0 files", and carries no news
  dot. A host whose Yi is too old for a call says to update Yi there, in one line, wherever the
  call is unknown to it. The computer-does-not-send text drops its git advice.
- The bar pins Changes and Terminal; only its last slot takes a panel opened from All. The bar
  hides while the keyboard is up. IPython is among the live panels once the session ran a cell.
  A state's wrapped sentences are centred under its title.
