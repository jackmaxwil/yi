---
name: yi-tui-verify
description: Verify a Yi TUI change against the rendered UI — headless drive mode, frame assertions, and the PTY harness for the true-terminal path
match_phrases: |
  ask: test the tui | verify tui | verify tui change | headless drive
  ask: drive script | frame dump | frame assertion | pty harness | wait frame
  ask: prove tui works | drive the tui | drive and prove it | tui test
  ask: check tui renders | open ghostty window | test live in ghostty
  ask: true terminal path | dogfood tui
near_miss: |
  Which colours does the TUI use?
  Drive me to the station.
  Write a plan for the TUI redesign.
  What does TUI stand for?
---

# Verifying TUI changes

1. Build, then drive the real binary headless:
   `./target/debug/yi tui --headless --model faux/faux-1 --session-dir <tmp> \
      --keys <script> --frames <dir> "<prompt>"`
   Script grammar, one step per line: `key <spec>` (keymap grammar: `enter`,
   `ctrl-t`, `alt-down`), `type <text>`, `wait <ms>`, `wait-idle <ms>`
   (times out red), `quit`. Frames land as plain-text screens, one file per
   changed frame — grep them for the contract, don't eyeball only.
2. The drive loop is the real loop: same App, reduce, and draw path; only
   the terminal is in-memory and the keyboard is the script. What it cannot
   exercise: raw mode, CPR, kitty flags, kitty graphics.
3. For those, run `scripts/tui_pty.py` — it forks the binary under a real
   PTY, answers ESC[6n cursor queries like an emulator, sets TIOCSWINSZ, and
   injects bytes. `script(1)` alone cannot verify the TUI: nothing answers
   the CPR and the winsize is 0×0. For a picture of a
   scene, `just tui-see run <scene> --host term` plays it in Ghostty in the yi-term
   image. For any other command, such as a live session in the Ghostty installed on
   this Mac, `python3 scripts/ghostty_shot.py --out <png> -- <command>` opens a
   window, captures it by id and closes it.
4. In-process tests use `VT100Backend` (tests/common) for escape-level
   assertions and `App::new` + `reduce_agent`/`take_commits` for reduction
   contracts. Any viewport-geometry test pre-scrolls the parser to a nonzero
   cursor row first. Assert a row with `VT100Backend::row_text(row)`, never a
   substring over the whole screen: the screen proved "python" was somewhere
   while the row it sat on said something else. `common::replay_stream` drives
   a recorded session from crates/tui/tests/fixtures/sessions/ through the same
   reducer.
5. Animation and orb changes: the engine is pinned by the golden-vector
   parity test; a rendering change is verified by frame dumps or the PTY
   harness, never by re-deriving geometry.
6. A UI change that a person has to look at gets a proof artifact from
   `just tui-see run <scene>` (step 7): each `snap` is a still, and `--video` keeps the
   whole run as motion (`run.gif` from agg headless, `run.webp` from Ghostty on
   `--host term`). Attach them to the PR, or let the forge's `tui` job post them —
   frame dumps prove the contract held, they do not show whether it looks right. Render
   with a terminal emulator, which draws the cell grid the TUI actually painted.
   `freeze` was tried and dropped — it re-renders text in its own font and chrome, so
   the still was not 1:1 (the composer border ran off the edge) and `-c full` wrote a
   0-byte file while exiting 0. Pace the typing with `type-ms <n>` (0 by default, so
   assertion scripts stay instant), and put `--deadline <secs>` in the scene's `#!` line
   when the beats outlast the 60 s default. A wide layout is `#! console --size 254x40`.
   `scripts/proof/demo.drive` is the worked example.
7. To see what a change did, diff snaps rather than eyeballing whole frames:
   `just tui-see run <scene> --label base`, edit, `just tui-see run <scene>`, then
   `just tui-see diff target/see/<scene>/base target/see/<scene>/head`. The summary lists every
   changed row with its text and style changes (`cols 25-25: plain → reverse`), the changed
   regions, and crops of each region before and after (agg pads its stills, so a crop is within
   half a row of exact); Read the crops, not the whole frame.
   Scenes live beside the proofs: `#! solo|console <flags>` on top, `snap <name>` where a frame
   matters, `--seed <session.jsonl>` in the `#!` line to start from a real session (without one,
   a solo scene starts from an empty session under a fixed id, so its badge colour is stable).
   `--host term` replays the scene in real Ghostty inside the yi-term container (Xvfb, software
   GL) and swaps in its grabs, so kitty images, the orb and true colour are in the crops. Build it
   once with `just yi-term`; it matches the host's architecture, because Ghostty under emulation
   took 30 s to map a window.
   `--terminal kitty|wezterm` plays it in that terminal instead; `just tui-see terminals <scene>`
   plays all three onto one sheet with what each advertised, Yi's colour tier and kitty ids placed.
8. Motion and in-flight states: put `--faux <cassette.jsonl>` in the `#!` line, `hold
   text_delta 2` before the prompt, snap while it is held, `release`, then `snap-strip reveal 6
   80`. Any `tick` freezes the clock for the whole scene: `wait-idle` does not move it, so `tick`
   past the reveal before waiting, and a `tick` waits (5 s at most) for an armed hold to be
   reached. Hold is solo only; the console's model lives in the daemon. A `--faux` cassette cut
   from a recorded session file streams each reply over the time it took, and a `tick` moves that
   clock (`paced.drive`). On the term host the proxy sends these steps and `wait-idle` over the
   real binary's `--control <socket>`, which plays them on the drive's engine and answers `ok` or
   `error: …`, so a frozen scene's Ghostty grabs land on its headless frames; a snap whose words
   part from the headless one is named.
9. Iterating: `just tui-see watch <scene> [--host term]` keeps a `base` run and, on every save
   under crates/tui, crates/console or crates/orb, rebuilds, reruns as `head`, diffs and rewrites
   `target/see/gallery.html`. `just tui-see gallery [root] [page]` builds that page on its own:
   each scene, each snap by label side by side, the head's cell diff beside it, pictures inlined,
   so it can be published as one page for the owner to comment on. `--video` with `--host term`
   keeps the whole run as `run.webp` (cropped to the window, under the 512 KB blob cap for a
   README); it needs at least one `snap` to find the window. On that host `wait-idle` is the
   binary's own answer, so a turn still finishing its checkpoint is waited out, not read as idle;
   the binary runs in a small cwd there, because a checkpoint of the mounted repo took minutes.
   Harvest a scene from a recorded session instead of writing one:
   `just tui-see harvest crates/tui/tests/fixtures/sessions/<id>.jsonl --name N [--view
   end|tool|long]` writes `harvest-N-<view>` into scripts/proof/tui_see. A solo screen has no
   scroll, so each view is its own seed cut where it matters: `end` the whole session, `tool`
   through the largest tool result, `long` through the longest reply (the cut is named on the
   way out). The scrub masks ids the store refuses, so the seed gets unique ids and a chain. The
   `end` scene also retypes the last prompt and plays the last recorded reply as its cassette;
   that turn freezes the clock, because its elapsed seconds read the wall clock.
   `tui_see.py` sets `YI_FIXED_IDS=1` for the serve it starts, so console sessions count ids up
   from 1 and two runs draw the same avatar colours.
10. Fuzzing: `just tui-see monkey --runs 20 --seed 7 [--surface solo|console]` plays seeded random key
   runs through the headless loops and reports only a crash, a hang or a control character in a
   cell; the seed's script is `target/see/monkey/<seed>/<surface>.drive`, replayed by `tui_see.py run`.

# The terminal UI rules

Verification (the phase-7 lessons, paid for once):

- Any TUI behavior change runs the headless drive mode before it is claimed
  done: `yi tui --headless --keys <script> --frames <dir>` drives the real
  loop over an in-memory screen with scripted keys and dumps text frames.
  Visual changes include a frame dump in the report.
- A change a person has to look at ships a proof artifact, made by `just tui-see run <scene>`
  (below): its snaps are the stills and `--video` keeps the whole run as motion. Frame dumps
  prove the contract held; they cannot show whether the result looks right, which is the half a
  model judges worst. Render with a terminal emulator (agg, or Ghostty on `--host term`), never
  a text-screenshot tool: `freeze` re-renders in its own font and chrome, so its output is not
  the grid Yi painted. Pace typing with `type-ms <n>`.
- Look before claiming a TUI change: `just tui-see run <scene>` before the edit with
  `--label base`, again after, then `just tui-see diff <base run> <head run>`. Read the cell diff
  first, then the region crops it names. A scene is a drive script whose `#!` line carries its
  setup (`#! solo --size 80x24`, `#! console --size 120x34`) and whose `snap <name>` steps mark
  the frames worth seeing. A scene with a `tick <ms>` step runs on a frozen clock: `hold
  <event type> [n]` keeps a turn on screen mid-stream until `release`, `tick` moves time a frame
  at a time, and `snap-strip <name> <n> <ms>` keeps a filmstrip, so a spinner or a reveal lands on
  the same frame every run. Agg stills have no kitty images and headless draws the 16-colour tier:
  for the orb, avatars and true colour add `--host term`, which plays the scene in real Ghostty in
  the yi-term image (`just yi-term` builds it) and uses its grabs, frozen scenes included: the
  proxy types the keys and sends `tick`, `hold`, `release` and `wait-idle` over the binary's
  `--control <socket>`, where the interactive binary plays them on the drive's own engine and
  answers each once done, and any snap whose words part from the headless one is named; `--video`
  there also keeps the run as `run.webp`. `just tui-see watch <scene>` reruns and rediffs a scene on every save under
  the TUI crates, and `just tui-see gallery` puts every scene and label on one page for the owner
  to look at and comment on. A pull request that touches crates/tui, crates/console or crates/orb
  gets the same on the forge: the `tui` workflow plays every scene under scripts/proof/tui_see on
  the base and the head binary and posts one comment with each changed snap's cell diff and
  crops; a scene added there is a scene every TUI pull request is shown. The review bot reads
  that cell diff before anyone looks, when it was made for the head it reads. No picture gates a build.
- vt100 tests for viewport code must include a nonzero-offset case: an
  inline viewport at row 0 hides every coordinate-origin bug (the blank-frame
  draw-offset bug shipped exactly this way).
- Terminal protocol features (kitty graphics, OSC titles, DEC modes) require
  reading the protocol's lifecycle semantics first, and the load-bearing fact
  goes into an incident comment (kitty placements scroll with the text under
  them; inline-viewport init blocks on a CPR reply stdin must answer).
- The true-terminal path (raw mode, CPR, kitty flags) is verified with
  `scripts/tui_pty.py` — a PTY harness that answers cursor-position queries
  and sets a real winsize; plain `script(1)` cannot, no emulator answers.
- A capability path is only exercised when the capability is actually
  advertised: the PTY harness pins the child's `TERM`, so every graphics-path
  run before `--term xterm-kitty` existed silently took the fallback and
  proved nothing. Check that the path under test ran — count the emitted
  escapes — rather than inferring it from a clean exit.
- The faux provider answers instantly, so no draw ever observes a turn in
  flight; anything scoped to a running turn (spinners, morphs, live regions)
  cannot be verified end-to-end with it. Test the state transition and the
  per-frame math directly instead of asserting on a run that never animated.
- Frame-paced animation reads its own elapsed clock, and a surface that stops
  repainting when it settles hands the next frame an unbounded gap. Clamp a
  step to one frame; the unclamped version consumed a whole animation in its
  first frame and looked like an instant snap.

Visual approach gate: rendering-medium and aesthetic decisions — a new
renderer, a layout paradigm, an animation system — get a one-screen proposal
or a static mock and user sign-off before implementation. A medium that
cannot carry the design's depth language (braille: binary dots, one color
per cell, vs radius + ink) is rejected on paper, not after two tuning
rounds.

Streaming renders commit by byte cursor over standalone slices, never by
line counts derived from re-rendering a growing prefix — renderers trim
trailing blanks and the counts drift (the duplicated-list bug).

- A frame assertion reads the row: `row_text` on the VT100 backend in-process, a whole-row
  needle in `wait-frame` in a drive script. A substring over the screen proved "python" was
  somewhere while the row it sat on said something else. The window title is an OSC sequence
  and never reaches a frame (capture.rs), so it is asserted on `App::pending_title`.
