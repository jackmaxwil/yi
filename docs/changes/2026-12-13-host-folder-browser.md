---
issue: Refs #3020
shares: #2943 it carries a client's origin through daemon.rs and its sends; this branch adds one `_yi/folders` route to the method match in daemon.rs and one handler in daemon/settings.rs
raise: comments +5
raise: tests +61
raise: crate acp +19
raise: crate runtime +29
raise: crate types +23
---
A daemon lists a host's folders for a client that has no session yet, so a phone's New chat can
browse them. Before, a folder on the host that no recent project named had to be typed as a path.

- A daemon answers `_yi/folders` for any client, before it has a session: the folders in one
  folder of the host by name, its home when no path is named, sorted without case, hidden ones
  left out, a link to a folder counted as a folder. A relative path is refused, and so is a folder
  that cannot be read, with the host's own error. At most 1,000 names come back, and `more` says
  how many were left out.
- The session-scoped `_yi/read` cannot do this: it reads only inside the session's folder, and
  New chat has no session yet.
- The phone's browser that calls it lands separately, in Yi Desktop.
