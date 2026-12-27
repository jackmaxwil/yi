---
version: 0.1524.0
issue: Refs #3034
shares: #3000 it adds the resume route to crates/acp/src/lib.rs; this branch adds the `_yi/commits` method name and its route there
raise: comments +8
raise: crate acp +38
raise: crate runtime +62
raise: crate types +38
raise: tests +152
---
A chat's Changes can now list what was committed while the chat ran. The daemon answers `_yi/commits`: the commits on the session folder's HEAD since a time, newest first, fifty to a page with `more` saying older ones remain, or with `commit` named, that commit's patch, cut at 4 MiB with a row naming the rest. The call only reads, and a name that is not a hash is refused before git runs.
