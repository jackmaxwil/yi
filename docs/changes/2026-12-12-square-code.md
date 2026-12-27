---
version: 0.1513.0
decisions: D894
issue: Closes #2852
growth: +1029 the QR encoder (`pair/square.rs`, 346 code lines and its two tests: byte mode, level L, versions 1 to 10, the standard's mask penalty), the square's mint and link in the daemon's `_yi/pair_code` (about 60), the terminal drawing and `yi host pair <link>` in the cli (about 100 with its read-back test), the link's shape and parser in yi-types (about 210, strict after review: padding bits, invisible characters, hostnames, ports, IPv6, fragments), the review round's daemon self-check and end notice, terminal width check and link read at the prompt (about 110), and the tests that extend the typed code's refusals to a square; weighed for deletion: `qrcodegen` 1.8.0 in place of the encoder (the same 16.6 KB in a dist-profile probe, 1,302 lines of someone else's to vet, a §18.3 row and a second workspace's register; refused, the encoder is pinned to Apple's at each version's limit instead), a typed code repeated inside the square (refused by the owner's ruling on #2866: a square carries its own 128-bit secret), and the penalty-based mask choice (kept, a fixed mask can draw a block a camera misreads)
raise: crate acp +616, crate cli +143, crate types +210, tests +358, comments +32
shares: #2886 this branch adds one `on_open_url` line to the phone's root.rs and `--info-plist` to the justfile's ios-sim; that lock wraps `hosts::open_link`, the call the line makes
shares: #2858 this branch adds one `on_open_url` line to the phone's root.rs app()
shares: #2862 this branch adds one `on_open_url` line to the phone's root.rs app(); chat/messages.rs comes from #2939, the branch this stands on
shares: #2867 this branch adds one `on_open_url` line to the phone's root.rs app(); root/tests.rs and chat/messages.rs come from #2939, the branch this stands on
shares: #2928 the phone's start.rs comes from #2939, the branch this stands on; this branch does not edit it
shares: #2924 crates/acp/src/lib.rs and the phone's lib.rs and start.rs come from #2939 and #2866, the branches this stands on; this branch edits none of them
shares: #2920 chat/messages.rs comes from #2939, the branch this stands on; this branch does not edit it
decision: A host's square code holds `yi://pair/<secret>?relay=<host:port>&host=<name>` with its own 128-bit secret (26 Crockford base32 characters) keying the typed code's exchange unchanged, SPAKE2 then Noise `XXpsk0`, with the relay id HKDF of the whole secret; a host mints one code at a time, square or typed, so `yi daemon pair` shows the square and its link and `yi daemon pair code` the typed code, and minting either ends the other's wait; the QR encoder is Yi's own, byte mode at level L for versions 1 to 10, drawn in a terminal with the 256-colour palette's fixed black and white | the owner on #2852, "can we support both the 6 or 8 character code and the square code", and on #2866's review that a scanned pairing must give an eavesdropper nothing and must not stand beside a wait under the typed code's public tag; a host waiting under both is as weak as its typed code, and the existing single open code already ends an older wait when a newer is minted; the encoder measured 16,640 bytes in a dist-profile probe against qrcodegen's 16,656 and qrcode 0.14's 33,168, so a dependency bought no bytes and cost its review | reversible via `qrcodegen` behind the same `rows` function, or both codes minted as separate pairings with separate secrets in `Pairing`
ledger+: daemon (ACP-router supervisor + worker/root) | `yi daemon pair` shows a square code a phone's Camera reads, holding its own 128-bit secret and the relay, and prints its link, which, pasted at `yi host pair`'s prompt, pairs a laptop; the host waits under one code at a time, so a square ends the typed code's wait, and `yi daemon pair code` shows the typed code (`daemon::peer::tests::a_square_ends_the_typed_codes_wait_and_pairs_under_its_own_link`, `host_pair::a_laptop_pairs_and_speaks_acp_to_a_host_through_a_local_yi_relay`)
---
A host can be paired by pointing a phone's camera at its screen. `yi daemon pair` now asks the
daemon for a square code (`_yi/pair_code` with `{"square": true}`) and prints its link,
`yi://pair/<secret>?relay=<host:port>&host=<name>`, then, in a terminal, the square itself. The
typed code is `yi daemon pair code`, as it read before.

- **The square carries its own secret.** It is 128 random bits written as 26 Crockford base32
  characters, not the eight-character typed code. It keys the typed code's exchange unchanged:
  SPAKE2 with the secret as the password, then Noise `XXpsk0`, with the same refusals, the same
  three tries, ten minutes and one pairing. The relay id is HKDF of the whole secret, since none
  of it is public. A host keeps one open code: minting a square ends a typed code's wait at the
  relay and the other way round, so a watcher of the screen never has the typed code's 25 secret
  bits to try beside the square's 128.
- **The link pairs a laptop too.** Pasted at `yi host pair`'s prompt it pairs with no
  `relay.url` set, since the link names its relay; a link in argv is refused by name, since every
  process on the machine can read argv. A link is parsed strictly
  (`yi_types::pairing::PairLink`): the prefix, a 26-character code from the alphabet whose last
  character sets no bit past the secret's 128, `relay` as a DNS name, IPv4 address or bracketed
  IPv6 address with a port of digits alone, `host` as 1 to 64 characters with no control or
  invisible character (`yi_types::encoding::invisible`, moved from yi-runtime's titles), each
  once and nothing else, no `#fragment`, `%XX` escapes that decode to UTF-8, and at most 1,024
  bytes; each refusal names the field. The daemon parses its own link before minting a square,
  and checks it fits one, and refuses by name when a phone would refuse it or it is too long.
- **The square in a terminal** is two modules a character, the upper half block in the top
  module's colour over the bottom one's, in the 256-colour palette's fixed black (16) and white
  (231) with a two-module white margin, so a light and a dark theme draw the same square. It is
  printed last: printed first, the lines under it scrolled its top off a 24-row terminal. Only a
  terminal gets it; a pipe gets the link alone, and a terminal narrower than the square gets
  "This terminal is N columns; the square needs M", M the square plus its margin (37, 41 or 45
  columns for the links hosts write), and the typed code's command instead.
- **The encoder is Yi's own** (`yi_acp::pair::square`): byte mode at error correction level L,
  versions 1 to 10 (up to 271 bytes, past which the daemon refuses with the link's length), and
  the mask the standard's penalty picks. Under the same mask it writes exactly the matrix Apple's
  CoreImage writes for the same text, at version 1's limit and one past it, a host's link,
  version 7's version blocks, and the limits of versions 3, 5, 6, 8, 9 and 10;
  `crates/acp/tests/fixtures/square/` holds
  that reference and the Swift that wrote it.
- **The phone** registers the `yi` scheme (`desktop/crates/phone/Info.plist`, which
  `just ios-sim` now installs), and a link the system opens it with (`hosts::open_link`) puts
  "Pair with <host>?" over every screen, the start's included, with the relay it goes through.
  Pair runs the typed code's exchange against the link's relay, then shows "This host calls
  itself <name>", the name the host's own handshake sent (and the link's, when they differ);
  only a second tap saves and joins it. Cancel drops either. A malformed link
  opens Add a host with the parser's refusal. Every link into the app comes through
  `open_link`, the one call the Face ID lock of #2849 wraps when it lands.
- **Yi Desktop's Hosts pane** has Pair a phone, which asks the daemon the app is joined to for a
  square and draws it in the theme's text colour on its window colour, whichever is darker as
  the ink, so it reads dark on light in any theme; the daemon's refusal shows in its own words.
  The square's accessibility label is "pairing code for <host>" and the link is in no text, so
  an app reading the accessibility tree never has the secret. The daemon tells the asker
  `_yi/pair_code_ended`, naming the request that asked, once it stops waiting under the code
  (paired, expired or replaced), and the pane drops the square that request drew and no other,
  so pressing Pair a phone twice keeps the second square. On the phone a pairing is keyed to
  the link that started it: Cancel drops it and its late answer, and a link arriving while
  another pairing runs neither relabels nor takes over that pairing's answer. A Desktop draws a square wherever it is joined: a Mac over ssh is
  local to its daemon, and a paired device asks the host's daemon as any client does.

`crates/types/tests/fixtures/pairing-channel-v5.json` records a square code's pairing and
connect, computed by the same committed generator as v4 (`make_v4.py --v5`, independent of Yi),
with the secret's 16 random bytes and the link; the acp replay and the phone's link replay both
write its frames byte for byte. `pair-square-result-v1.json` is a daemon's recorded answer.

Three limits this does not solve. The Camera offers to open Yi only once the app is installed.
Another app on the phone could claim `yi://` and receive a scanned link; the ten-minute one-use
secret and the question before pairing bound that, and a link tied to a domain would close it.
And whoever can photograph the host's screen during the ten minutes can pair, as whoever can read
the typed code can today.
