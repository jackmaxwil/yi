---
version: 0.1412.0
issue: Closes #2827
shares: #2801 disjoint hunks: it hands a terminal feed off in Running and rewords the Time bullet; this moves the wire Config and the Client bullet
cut: desktop/crates/core/src/wire/client.rs | .set_read_timeout(Some(left)) | the handshake deadline is a channel wait now, since a link's boxed reader has no socket to time out
---
Yi Desktop's wire client now opens its connection through a `Link`, so the same client can run
over any byte stream, not only the Mac's Unix socket. The Mac app behaves as before.

- A `Link` makes one attempt to open a stream and returns its read half, its write half and a
  `close` that ends both and wakes a reader parked in `read`. `UnixLink` carries today's connect,
  stop marker and `yi serve` starter.
- The `initialize` deadline no longer sets a read timeout on the socket: the reader starts first
  and hands the answer back over a channel, and the client waits on that with the same ten
  seconds. A peer that takes the connection and says nothing is closed and reported down.
- `initialize` gives the name the app configures and sends `_meta.yi { revisions }` in
  the shape of Yi's `AcpHello` (#2811); a daemon from before revisions ignores it.
