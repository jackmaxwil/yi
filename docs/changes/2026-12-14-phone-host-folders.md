---
version: 0.1526.0
issue: Closes #3020
cut: none desktop/crates/panes/src/new_chat/view.rs
cut: none desktop/crates/phone/src/start.rs
cut: none desktop/tools/fixtures/far_host.py
cut: none desktop/tools/fixtures/far_sources.py
cut: none desktop/tools/fixtures/stop.py
cut: none desktop/crates/phone/src/start/far/tests.rs
ledger+: desktop app | a phone's New chat offers the host's folders, not the phone's: the Mac it joined is a host whose projects are listed and typed, a Browse chip walks the host's folders over `_yi/folders` from its home and keeps the way up when a folder cannot be read, and a base named by a bare commit shows no branch (`root::tests::far::a_fresh_phone_browses_the_hosts_folders_and_picks_one`, `root::tests::far::a_folder_that_cannot_be_read_keeps_the_way_up`, `root::tests::far::a_phone_on_its_own_mac_offers_the_macs_folders_not_its_own`, T0)
---
A phone's New chat starts a session in a folder of its host, found by browsing (the owner's
simulator session of 2026-12-13). The daemon side, `_yi/folders`, landed with #3021.

- A phone joined to its own Mac treats the Mac as a host: New chat lists the Mac's projects and
  takes a typed Mac path, and no longer offers "Choose a folder…", which opened the iPhone's
  Files app and sent a phone folder as the session's `cwd`.
- A "Browse <host>" chip opens the host's folders from its home over `_yi/folders`: a folder
  opens into its folders, the row on top goes up, and Use starts the session there. A folder
  the host cannot read keeps its row on top, so the way up stays. A host whose Yi predates the
  call says to update it.
- The branch chip names no branch when the base is only a commit, and reads "detached head".
