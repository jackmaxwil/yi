---
version: 0.1147.0
decisions: D627
issue: Refs #2391
shares: #2387 a frame span in render.rs and a key arm in input.rs, hunks apart from its quota rows
shares: #2388 a click arm at the top of mouse.rs's mouse_event, apart from its open-in-place hunks
cut: desktop/crates/app/tests/feel.rs | frames.push(start.elapsed().as_secs_f64() * 1000.0); | a frame's time is read from its client.frame span, never the test's own clock
decision: the file sink and the YI_TRACE read move from yi-cli to yi-browser, which yi-cli and Yi Desktop both call with their own wall-clock epoch (amends D461) | the desktop app reaches Yi only through crates/types and crates/browser, and yi-types may do no file IO or env read, so yi-browser is the one crate both processes can share a sink from | move trace_sink.rs back into crates/cli and give the desktop its own sink
raise: crate browser +32, crate console +3, crate tui +16, crate types +105, tests +127
---
The console, the solo TUI and Yi Desktop now time what a person feels through Yi's one trace span API, under one closed table of names in `yi_types::trace`: `client.frame` (the start of a draw to the picture handed over, with its work counts `laid_out`, `shaped` and `drawn` as arguments), `client.key_to_screen` (a key to the first frame handed over after it) and `client.click_to_open` (a click or command to the first frame after it). A burst of keys before one frame is timed from its first. With `YI_TRACE=<dir>` set, `yi console` and `yi tui` write them beside their other spans, so the console's frame cost is a number a script reads from `<dir>/<pid>.jsonl`; the desktop app installs its own file sink from the same variable and times each drawn frame of its windows from Rune's frame report, and with tracing off its windows get no frame hook at all. The desktop's `just feel` reads its frame times from these spans instead of its own timer.

A span was measured before any of this was wired (release, one frame span with three numeric arguments): 6 ns with tracing off; 1.2 µs with a sink that only receives the event, of which about 1.1 µs is building the argument map and its JSON; 3 to 4 µs with the file sink, whose synchronous write stalls 0.4 to 1 ms now and then. At 120 frames a second the map costs about 0.013 % of a frame, so frames take the existing span rather than a second path with fixed numeric slots; the stall is the file write, which keeping recent spans in memory (#2392) takes off the frame.
