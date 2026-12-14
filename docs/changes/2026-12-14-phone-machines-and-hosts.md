---
version: 0.1532.0
issue: Closes #3054
cut: none desktop/crates/phone/src/hosts.rs
cut: none desktop/crates/phone/src/start.rs
ledger+: desktop app | on a phone, VMs, Assets and Remote desktop open and show what the Mac shows for the same Machine host setting, the recorded machine's screen included; the Hosts panel lists the joined and the paired hosts; the Hosts screen lists the current host first as a card with how it is joined, its Yi and its sessions, then the paired hosts and Add a host, and a host's details rename it, unpair it and say when it was last seen (`start::far::tests::a_phone_lists_vms_as_the_macs_machines_adapter_does`, `start::far::tests::a_phone_shows_the_recorded_machines_screen_in_remote_desktop`, `hosts::tests::hosts_lists_the_joined_host_first_with_its_yi_and_its_work`, `hosts::tests::a_hosts_details_rename_it_on_disk_and_unpair_it`, T0)
---
VMs, Assets, Remote desktop and Hosts open on a phone, and its Hosts screen lists the host it is
joined to (the owner's dogfood run of 2026-12-14).

- VMs, Assets and Remote desktop run Desktop's own machines adapter on the phone. On a Mac
  these panels read the "Machine host" setting (none, or recorded data), not the daemon, so the
  phone shows exactly the state a Mac shows for the same setting. The adapter is named before
  a list is first read, as a Mac names it. The Remote desktop pane's screen is made before its
  source asks for it: the first try said "no pane shows this page". A live machine host is
  still #2844.
- The Hosts panel lists the computers the phone knows: the joined host first, with its link's
  standing, then every other paired host. It fills from the phone's own list, so no source is
  asked.
- The Hosts screen has a large title and full-width cards. The current host comes first, even
  when it is the simulator's own Mac. Its card says how it is joined ("paired · relay …" or
  "its own daemon, by its socket"), shows a connected dot, and gives the Yi it runs and its
  sessions and folders. The paired hosts come next, each saying when it was last seen; a tap
  joins one and Details opens it. Add a host is the last row. A host's details rename it (the
  saved view moves with the name), unpair it, and say "Connected now" or when it was last
  seen. That time is kept in `seen.json` beside the list, written at most once a minute.
- The Hosts screen's back row says "Sessions", as every other screen does, not "Threads".
