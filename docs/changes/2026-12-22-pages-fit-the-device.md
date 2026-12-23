---
version: 0.1570.0
decisions: D916
issue: Closes #2930
shares: #3158 signing's design paragraph there, the host page's here; the lines merge cleanly
shares: #3141 the desktop's language crate rows there, the phone's rustix feature and the host page's paragraph here; the lines merge cleanly
shares: #3137 the console's marks in the design there, the host page's paragraph here; the lines merge cleanly
shares: #3136 a permission mode in the design there, the host page's paragraph here; the lines merge cleanly
shares: #3122 a deadline's wire method and its test there, a host page's here; the lines merge cleanly
decision: a paired device asks a host page Design's question as data (`ask{id, args}`), run by the one script the host holds, never as CDP | a device that could send raw protocol could run any script in a page the host's session reaches | drop `Ask` and `answer` from acp_page.rs and `ask.rs`
ledger~: desktop app | a phone's New chat offers the host's folders, not the phone's: the Mac it joined | a page is laid out at its device's own points and drawn as sharp as its glass once it rests, and an iPhone's page is told it is on one, so a site serves its phone layout; a phone picks an element of its host's page, changes it and hands it over, a drag scrolls, and a page's text field raises the phone's keyboard (`shell::view::tests::design::a_phones_page_is_as_wide_as_the_phone_and_a_tap_picks_from_it`, `start::far::page::tests::a_far_page_draws_the_hosts_frame_says_it_saw_it_and_sends_a_tap_back`, T0); a phone's New chat offers the host's folders, not the phone's: the Mac it joined
growth: +399 the page script moved here from the desktop app, which loses 133 lines, so the host can run it for a phone; 187 of the rest are the real-browser journeys. Weighed: raw CDP from the device, refused as unsafe
raise: crate browser +139
raise: crate runtime +231
raise: crate types +29
raise: tests +82
raise: comments +30
cut: desktop/crates/sources/src/browser.rs | fn ratio(&self) -> f64 { | the surface says where a press landed in the page's own points, so a second conversion would move it
cut: none desktop/crates/sources/src/browser/tests.rs
cut: none desktop/crates/ui/src/screen/surface.rs
cut: none desktop/crates/sources/src/cdp.rs
cut: none desktop/crates/panes/src/web/pane.rs
cut: none desktop/crates/panes/src/design/pane/tests.rs
cut: none desktop/crates/panes/src/design/pane/scenes.rs
cut: none desktop/crates/panes/src/design/pane.rs
cut: none crates/runtime/src/page_host.rs
cut: none desktop/crates/phone/src/start/far/page.rs
cut: none desktop/crates/panes/src/design/handles.rs
---

A page in the Browser pane now fits the device it is shown on. The pane says its size before any
page opens, so the first page is laid out at that size instead of at 800 by 600; a phone's page is
402 points wide on an iPhone 17 Pro, not the 289 its zoomed view counts. `_yi/page_open` takes
`phone`, which tells every site it is on an iPhone. A page at rest is drawn once more at the
glass's own pixels, and a moving one stays at one pixel a point so it keeps up.

`_yi/page_input` takes `ask{id, args}`, Design's question, and `_yi/page` brings back its
`answer`. The script that finds an element, changes it and puts it back moved out of the desktop
app into `crates/browser/src/ask.rs`, where the host and the Mac app both use it, so picking works
on a phone. It also measures an inline link by its own box and no longer lists a change nobody
made after a reset. A tapped text field answers `field`, and the phone raises its keyboard for it.
