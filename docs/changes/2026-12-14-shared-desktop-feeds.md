---
version: 0.1542.0
issue: Closes #3060
growth: +231 the daemon's two feed verbs and the feed event with their DTOs and the phone's shared-feed read; weighed for deletion the hand-kept table of Mac-only panel kinds (deleted from has.rs, one rule instead) and the daemon's own copies of the per-pane frame helpers (moved beside the client they answer)
cut: desktop/crates/panes/src/has.rs | Plugins | PluginKit | Script => Some(scripting), | a phone greys a panel by one rule, the host does not serve it; no table of Mac-only kinds
raise: crate acp +186, crate types +49, tests +114, comments +6
ledger+: desktop app | on a paired phone, Language servers and Debugger open and show the rows Desktop on the host shows, updating as Desktop's rows change, and a phone greys a panel only when its host does not serve it; the daemon carries them as shared feeds, a put only from the host's own clients, at most 500 rows a set with the cut said in the panel, and at most one put each 250 ms (`start::far::shared::tests::a_phone_shows_the_hosts_desktop_language_servers_and_their_cut`, `start::far::shared::tests::a_phone_lists_only_the_panels_desktop_on_the_host_has_put`, `daemon::feed::tests::a_desktops_feed_reaches_a_phone_capped_and_a_phone_cannot_put_one`, T0)
---
A paired phone opens Language servers and Debugger (the owner's dogfood run of 2026-12-14:
"i want all to be functional, not to be greyed out"), and greys a panel by one rule: its host
does not serve it.

- Their rows come from Desktop's own sources on the Mac, which the daemon never saw. Desktop
  now puts both feeds on its daemon with `_yi/feed_put` when its table changes,
  and the daemon keeps the newest set. Every other client hears `_yi/feed`, and a client reads
  the newest set with `_yi/feed_get`. The daemon never reads the rows: they are Desktop's own
  list rows, carried as JSON.
- Only the host's own clients may put. A paired device's put is refused by name, as `_yi/open`
  is. A set over `MAX_FEED_ROWS` (500) is cut, and the cut is a row in the phone's panel:
  "[… 500 of 501 rows (MAX_FEED_ROWS 500); the rest are in Desktop on the host]". A second put of
  one feed inside `FEED_PUT_EVERY_MS` (250 ms) is refused; Desktop waits that long between puts
  and puts the newest set when the wait ends.
- Which panels a phone greys is no longer a hand-kept table of Mac-only kinds. A panel is
  greyed when the host does not serve it (`Wire::served`). The phone's own sources fill some
  panels, its wire fills others (`PaneKind::WIRED`), and the rest come from what Desktop on the
  host has put. The phone asks the daemon for each shared feed when it joins, and lists a panel
  as served once a set exists or is put while it is joined. A host whose Desktop never opened
  Language servers has put nothing, so the panel stays under "Needs the Mac app", the one reason
  left. A Mac reads its own panels, so it greys nothing.
- Plugins, Plugin kit and Script stay greyed on a phone. They run on the phone itself, from its
  own plugin folder, and that follows separately. Their grey reason reads "Needs the Mac app"
  now, like every other greyed panel, on purpose: the scripting wording the deleted table had
  is gone with the table.
- The daemon's frame helpers moved beside the client code they answer, so the daemon's main
  file stays under its ceiling.
