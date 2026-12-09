---
issue: Closes #2836
---
The phone app keeps the last state of each opened session and shows it with no link, read only,
and a far host is asked only for what the app lacks.

- `yi-phone::cache` saves each session's `_yi/replay` and `_yi/committed` lines, as the host
  sent them, to `Library/Caches/yi-phone/<session>.jsonl` in the app's own folder, in the
  recording shape `fixtures/wire` uses. A whole replay starts the file again. At launch each file
  is played with `wire::replay::play_line`; one that does not play is deleted and its session
  comes whole with the next resume. A line a crash cut short is cut off before the next append.
- Bounds: 8 MiB a session, the most one resume replays, and 32 MiB in all. A session past its
  bound, or the oldest past the total, is dropped whole, and the line under the header says how
  many and which bound.
- A link says whether it reaches another machine: `Link::far` names the host, none for this
  machine's daemon, and the model keeps it as `Wire::far`. Resume sends the thread's cursor, the
  store offset its own replays reached, to a far host and `replayFrom: 0` to the local daemon,
  so the Mac app is unchanged. An appended replay lets go of the copy of a reply the link cut
  off mid-stream, as a whole replay's rebuild does.
- Offline (a far host that has not answered): a line under the header says which host is
  unreachable and how old the saved view is; the chat pane draws no composer, approval card or
  question card; a wire command other than opening or closing a view is refused; and asks held
  when a far link falls are let go, so no answer given before the gap is sent after it (the
  daemon asks a client that attaches again).
