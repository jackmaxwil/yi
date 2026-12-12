---
issue: Closes #2834
raise: crate cli +12, comments +2
shares: #2863 this branch stands on its branch and edits the phone crate's start.rs, root.rs, cache.rs, lib.rs and manifest, and desktop/docs/deps.md, which it changes or adds
shares: #2866 its stack (#2861, #2822, #2817) is merged into this branch; the merge commit resolves that stack against main in daemon.rs, commands.rs, config.rs, settings.rs, the completions and cli.md
shares: #2817 main and its branch each added a `hosts` row to crates/types/src/settings.json and docs/reference/config.md; this branch keeps one row, which #2817 owes when it merges main
shares: #2822 it stands on #2817 and carries the same two `hosts` rows in settings.json and config.md
---
The phone app pairs with a host by its eight-character code and carries Yi's protocol to it
through `yi relay`, sealed end to end.

- `yi-phone::link` is the phone's half of the pairing channel, in blocking code that shares no
  line with the host's: the relay's join line, the two-byte frames, the pairing exchange (SPAKE2
  over the code, then Noise `XXpsk0` keyed by what it agrees), the connect exchange (Noise `KK`
  between pinned keys), and a link whose stream is the opened bytes. Every constant is read from
  `yi_types::pairing_wire`. The Noise exchanges are the `snow` crate's and the key agreement the
  `spake2` crate's, the crates and features Yi's side uses; both are new to `desktop/` and have
  their rows in `desktop/docs/deps.md`. HKDF is the `hkdf` crate already under `spake2`; `ring`
  is not taken.
- The relay id comes from the code's first three characters alone (`link::relay_id`), and the
  key from the SPAKE2 exchange (`spake_end`): one function each, both held to the fixture
  `pairing-channel-v4.json`, whose frames were computed by code that shares none with Yi.
- A wrong secret under the right tag reaches the host, which answers in its own words ("the code
  did not match; 2 tries left"); the phone shows them. The host's refusal can come where its
  exchange frame or its handshake message was due, or as its last sealed word after the hellos
  (empty is paired); a host from before that last word hangs up there, which is paired too.
- The link says it is far and names the host (`Link::far`), so the saved view and the read-only
  state of #2836 apply to it.
- The relay's own notice (an empty frame, then its reason) is the reason the link is down, in the
  relay's words; a refusal by the host is shown in the host's. A frame or a notice cut short is
  said to be cut ("the connection was cut inside a frame"), never read as the host hanging up.
- A host's refusal, or a connect exchange that fails, stands: the link keeps its reason and does
  not dial again, so a phone the host unpaired no longer takes the host's one waiting place at
  the relay every two seconds. Pressing the host's row on Hosts asks again. A relay out of
  reach, no host waiting, and a cut are still tried again.
- One function, `yd_core::address::uri::hidden`, names the characters that turn a line, break
  it or take no room (U+061C, U+200B, U+200E, U+200F, U+2028, U+2029, U+202A to U+202E, U+2060,
  U+2066 to U+2069, U+FEFF). The two joiners, U+200C and U+200D, stay: they turn and clear
  nothing, and joined emoji, Persian and Indic text need them. The relay's and the host's words lose them and control characters and are
  cut at 400 characters; so does a far server's refusal of `initialize`, and the three places
  that each kept a shorter list (code and terminal text, a chat row's one-line text, a log
  line) and an address's escaping now read the one list.
- This device's key pair is made on the first pairing and kept in the Keychain through
  `rune::credentials`, read on a worker thread and once a launch. The hosts paired (name, the
  host's public key, relay address) are a file in `Library/Application Support/yi-phone`; it
  holds no secret. The private key is wiped from memory when dropped. The phone pairs under the name `phone-` and the first eight digits of its
  public key, so a second phone does not take the first one's place on the host.
- Screens: Hosts (the list, how the joined host's link stands, Forget, Add a host) and Add a host
  (the code, the relay address filled in, Pair). A row over the thread list names the joined
  host and opens Hosts. Picking another host starts the window over, so one host's threads are
  never shown as another's. A first run with no host opens on Add a host.
- A host from before the last word is proved by one connect straight after pairing, before the
  host is saved: a host that kept nothing (it could not write its list) refuses that connect, the
  phone saves nothing and says "the host did not keep this pairing; get a new code on the host".
  A proving connect that cannot reach the host proves nothing either, so the phone saves nothing
  and says "Couldn't confirm the pairing with <name>; pair again with a new code".
- Under a host's refusal of a connect, whose words name a laptop's command, the Hosts row adds
  the phone's own line: "Pair again with a new code from <name>". A connect exchange that does
  not open says "the host's key changed, or the connection was damaged", and stands.
- A code under another tag, and a used code, read "the relay at … refused: no host is waiting
  under this id": the tag names the relay id, so only the relay can tell.
- `just phone-journey` (in `desktop/`) builds `yi` and runs two journeys the gate leaves ignored,
  since the gate builds no `yi`: a pairing through a real `yi relay` and `yi serve --relay` with
  a prompt and the three refusals; and a link cut twenty times while a turn waits on its ask,
  where the ask comes back, Allow still ends the turn, and no connection is left at the relay.
- Not built here: pairing by the host's square code (#2852), and reading a new code out from an
  already paired device (`_yi/pair_code`, which a paired phone can already ask for).
- This branch carries #2866's stack (#2861, #2822, #2817) merged onto #2863. Main had moved
  under that stack: the merge keeps both sides of the verb, flag and `hosts` config lists, as
  those branches' change files agreed, reprices #2817's `raise:` line to what the merged tree
  measures, and takes one comment and one statement out of `crates/acp/src/daemon.rs` to keep it
  at 1,000 production lines.
