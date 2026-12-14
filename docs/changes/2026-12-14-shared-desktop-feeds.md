---
issue: Closes #3060
raise: crate acp +186, crate types +35, tests +114, comments +5
ledger+: desktop app | on a paired phone, Language servers, Debugger and Plugins open and show the rows Desktop on the host shows, updating as Desktop's rows change; the daemon carries them as shared feeds, a put only from the host's own clients, at most 500 rows a set with the cut said in the panel, and at most one put each 250 ms (`start::far::shared::tests::a_phone_shows_the_hosts_desktop_language_servers_and_their_cut`, `daemon::feed::tests::a_desktops_feed_reaches_a_phone_capped_and_a_phone_cannot_put_one`, T0)
---
A paired phone opens Language servers, Debugger and Plugins (the owner's dogfood run of
2026-12-14: "i want all to be functional, not to be greyed out").

- Their rows come from Desktop's own sources on the Mac, which the daemon never saw. Desktop
  now puts each of the three feeds on its daemon with `_yi/feed_put` when its table changes,
  and the daemon keeps the newest set. Every other client hears `_yi/feed`, and a client reads
  the newest set with `_yi/feed_get`. The daemon never reads the rows: they are Desktop's own
  list rows, carried as JSON.
- Only the host's own clients may put. A paired device's put is refused by name, as `_yi/open`
  is. A set over `MAX_FEED_ROWS` (500) is cut, and the cut is a row in the phone's panel:
  "[… 500 of 501 rows (MAX_FEED_ROWS 500); the rest are in Desktop on the host]". A second put of
  one feed inside `FEED_PUT_EVERY_MS` (250 ms) is refused; Desktop waits that long between puts
  and puts the newest set when the wait ends.
- The phone lists the three among the panels its host serves and reads them as Desktop shows
  them. A host whose Desktop is not running, or never opened a panel, has put nothing, and the
  panel is empty.
- The daemon's frame helpers moved beside the client code they answer, so the daemon's main
  file stays under its ceiling.
