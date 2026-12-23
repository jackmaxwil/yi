---
version: 0.1576.0
decisions: D918
issue: Refs #1719
decision: The console plays one short embedded chime when a turn it prompted ends, on by default, watched or not, and `console.sound: false` silences it; it plays on the root session's `AgentEnd` whose messages carry a prompt or steer typed in this console, never on a run that ended aborted, and the OSC 9 and OSC 99 notifications stay on their one-second away path | a turn that ends while you are elsewhere is the one moment a terminal cannot show you, an embedded WAV handed to the platform's own player costs one small module where a terminal bell costs the choice of voice, and `AgentEnd` is the event the transcript and the title mark already run on while the note queue and the session-status pair stayed silent for the watched pane | set `console.sound` to false
growth: +318 chime and tab mark; weighed for deletion: the note-queue change file and the one-use chime predicate, both removed
raise: crate cli +6, crate console +301, crate types +1, comments +9, tests +165
ledger=: finished-turn chime | 17.4 | core | M | S | the console plays one short embedded chime when a root session's run that carries a prompt or steer typed here ends without being aborted, through the first of afplay, pw-play, paplay or aplay that starts, with the previous clip cut; silent under --headless and when `console.sound` is false; OSC 9 and OSC 99 notifications are unchanged
---
The console now says a run finished out loud. `crates/console/src/sound.rs` carries one embedded WAV and hands it to the first player that will start on this machine, cutting whatever the last chime left playing. The file is written once to `~/.yi/cache` and reused, so an installed Yi needs nothing beside it.

The chat reducer asks for the chime on a root session's `AgentEvent::AgentEnd` that carries a prompt or a steer typed in this console, and the terminal loop plays it. A run that ended aborted is silent; the run that answers the message sent with Esc chimes. A steer taken back waits for nothing, and a message two finished runs did not carry is forgotten. A scheduled tick, a goal step, another console's turn and a subagent's end are silent, as is a headless run or a console with `console.sound` false.
