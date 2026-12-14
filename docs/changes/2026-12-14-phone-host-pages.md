---
version: 0.1531.0
issue: Closes #3047
cut: none desktop/crates/phone/src/start/far.rs
cut: none desktop/crates/phone/src/start/far/page.rs
cut: none desktop/justfile
cut: none desktop/crates/phone/src/root/tests.rs
ledger+: desktop app | on a paired phone, Browser, Report and Design open from All and show the host's page: a typed address opens on the host and its frames show, Report shows the newest page the agent wrote, read from the host when the phone has no copy, and a host too old for pages says to update Yi there; `just ios-sim` takes a device and refuses when several are booted and none is named, and a simulator build can keep its pairing key (`start::far::tests::a_phone_opens_browser_from_all_and_the_host_opens_the_page`, `start::far::page::tests::a_page_file_is_read_by_its_escaped_address_up_to_the_hosts_cap`, `start::far::page::tests::a_far_page_draws_the_hosts_frame_says_it_saw_it_and_sends_a_tap_back`, T0)
---
A paired phone opens Browser, Report and Design (the owner's dogfood run of 2026-12-14, against
the Mac's own daemon through a relay).

- Browser, Report and Design are no longer greyed under "Needs the Mac app" on a phone. The
  phone has filled the `web` feed family from its host since #2980, so they are listed among
  the panels the host serves. A typed address opens on the host and its frames show on the phone.
  Design opens on its empty state only: picking an element needs the host to run the design
  script in its page, which no verb does yet, and is the follow-up under #2930. Until then
  Design on a phone is a page with no picker.
- A report the agent wrote lives on the host. A page file the phone does not have is now read
  from the host with `_yi/read` by its `local://` address in the session's folder (the host's
  read refuses `file://`: "external scheme file is a tool call under permission, not a free
  read"), up to the same `MAX_HTML` cap, and sent back as the page's `html`. A file outside that
  folder is refused by name. Before, a real phone could never open a report; a simulator hid it
  by reading the Mac's paths.
- A host whose Yi predates `_yi/page_open` says "Yi on <host> is older than this app: update it
  there to use this", as every other far panel does, instead of "unknown method _yi/page_open"
  under advice to install Chrome.
- `just ios-sim [DEVICE]` installs on the simulator it names. With none named it refuses when
  more than one is booted: `simctl install booted` had picked one and replaced another
  session's app.
- A simulator build carries an entitlements section (`crates/phone/build.rs`,
  `simulator.xcent`). A simulator signed ad hoc with none answered the Keychain with -34018, so
  the phone could not keep its device key and no pairing could finish. Signing the bundle ad hoc
  with `--entitlements` instead was tried first: the simulator then refused to launch it
  ("denied by service delegate (SBMainWorkspace)"). The linked section is how Xcode itself
  gives a simulator build its entitlements.
