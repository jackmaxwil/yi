---
version: 0.1502.0
issue: Closes #2932
growth: +195 the JPEG turn in the router and the page loop, and one signature helper in yi-types; weighed for deletion: a host-side JPEG encoder (a new dependency where the engine already has one) and a per-frame comparison of both encodings (the engine sends one format at a time)
raise: comments +20, crate browser +18, crate runtime +123, crate types +9, tests +23
shares: #2980 the pull request this one is stacked on; it holds every file both change
shares: #2928 its files here are #2980's (crates/cli/tests/acp_protocol.rs, crates/runtime/src/fetch/mod.rs, desktop/crates/phone/src/far.rs, desktop/crates/phone/src/start.rs); this branch edits none of them
shares: #2935 its files here are the relay stack's that #2980 carries (crates/cli/src/shells.rs, crates/cli/tests/integration.rs); this branch edits neither
shares: #2966 both edit desktop/Cargo.lock and desktop/docs/deps.md; this branch adds the one JPEG decoder (zune-jpeg) and its row, beside that PR's own
shares: #2867 both edit desktop/Cargo.toml, desktop/Cargo.lock and desktop/docs/deps.md; this branch adds the one JPEG decoder (zune-jpeg) and its row, beside that PR's own
cut: none desktop/crates/sources/src/browser.rs
ledger~: ACP v2 server | on a page that is one photograph (frames to 795,768) inside 15,100 ms | on a page that is one photograph, sent as JPEG frames (to 27,556), inside 2,000 ms by the held-link journey (`page_host::tests::a_tap_on_a_photo_page_is_answered_over_a_held_link`), a page turning to JPEG until its next page view (`page_host::tests::a_page_that_does_not_pack_turns_to_jpeg_until_its_next_page_view`)
---
A host page that is a photograph now reaches the phone as JPEG frames, and a tap on it is answered in well under a second where it took six to thirteen.

A PNG holds every pixel exactly, so a photograph does not pack: one frame of a 390 by 700 photograph was 760 to 800 KB in base64, 6.4 s of a link held to 1 Mbit. The host now reads each frame's packed size as it is about to send it. A PNG frame past 96,000 base64 bytes is not sent at all: the page's screencast is turned to JPEG at quality 50 and the JPEG frame that follows is the first one the phone sees. The page then stays JPEG until its next page view, where it starts as PNG again. It never turns back by a frame's size: an earlier form did, and sent one page at rest the same 7 KB frame every 330 ms, each turn restarting the screencast. So a page whose PNG is under the threshold is sent as PNG, exact; this change does not claim PNG is kept wherever it would be the smaller, since a page that turned to JPEG stays so for that view.

Measured on the pinned page engine, a 390 by 700 page at scale 1, over a link held to 1 Mbit a second and 150 ms each way, a tap on a page at rest:

- A page that is one photograph: frames are 24,940 base64 bytes in the middle and 27,556 at most; eight taps were answered in 604, 612, 612, 620, 622, 635, 648 and 652 ms. The test holds 2,000 ms, the issue's target. Before, the same page's frames were 795,768 bytes at most and four taps took 6,104 to 12,908 ms.
- A flat page is unchanged: frames stay PNG, 22,008 base64 bytes at most, inside the same 1,148 ms bound.

On the phone, a frame is read as what its first bytes say it is: `yd_ui::screen::surface::Screen::push_picture` decodes a JPEG with `zune-jpeg`, strictly, so a frame cut short is refused and never drawn half grey, and checks the frame's size against the screen's limits before decoding a pixel. The pointer's ratio is read from a JPEG's own size as it was from a PNG's. `zune-jpeg` 0.5.15 is named in `yd-ui`'s manifest by the owner's word, with no default features and `std`, `neon` and `x86` named, as Desktop's manifest names every crate's; it was already in Desktop's lock through the toolkit, so no crate enters it, and `desktop/docs/deps.md` has its row.

`_yi/page`'s `data` is now "one frame in base64, PNG or JPEG"; a client gets JPEG only when its `_yi/page_open` says `"jpeg": true`, as the phone's does; a client that does not say so gets every frame as PNG, whatever its size. Desktop's own pages, the console's and the kernel's never ask for JPEG.
