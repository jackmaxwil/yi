---
name: yi-drive
description: >
  Drive Yi itself in this repository: the agent loop offline, the TUI and console as frames and
  stills, the ACP server, a session's JSONL. Use when the drive row starts on a change to Yi, or
  to reproduce a Yi failure. The verify skill covers every other program.
match_phrases: |
  ask: drive yi | drive yi offline | run yi headless | headless frames
  ask: dump the frames | faux model | faux provider | reproduce a yi failure
  ask: reproduce the yi bug | read session jsonl | drive the acp server
  ask: scripted keys | see the event stream | proof that yi works | drive row
near_miss: |
  Drive the change through review.
  Which provider serves this model?
  What is in the last frame of the film?
  Is Yi open source?
---

# Driving Yi in its own repository

The verify skill's surfaces, as this repository drives them. Build first
(`cargo build -p yi-cli`); a hand-run drive goes through `scripts/wt_home.sh` so HOME is the
worktree's `target/yi-home`.

| Change | Text to quote | Picture |
|---|---|---|
| a tool, the loop, a prompt fragment | `./target/debug/yi ask --here --model faux/faux-1 "<prompt>" --json`, the event stream; a real model only when the change is about model behaviour | none: `no picture: agent run` |
| the TUI, the console, a card, the HUD | `yi tui --headless --keys <script> --frames <dir> --here`, a row of the frame dump | `just tui-see run <scene>`, then `read` the still it names; `--host term` for the orb, avatars and true colour |
| the ACP server, the daemon | the drive tests in `crates/console/tests/drive.rs`, or a scripted `yi serve` session | none: `no picture: ACP` |
| a session, todo or plan shape | the entry the run wrote in its JSONL; the store is the truth | none: `no picture: session file` |
| a guardrail or a gate | disable the gate (not the test) and quote the test failing for the gate's reason | none: `no picture: gate` |

## Reproducing a Yi failure

    cargo nextest run -p <crate> -E 'test(<name>)' --no-capture
    RUST_BACKTRACE=1 cargo nextest run -p <crate> -E 'test(<name>)' --no-capture

For a TUI failure read the frame dump the run wrote before the diff. For a runtime failure read
the session file the run wrote (`target/yi-home/.yi/sessions/…`). Tests that cannot pass inside
the sandbox are listed in the gate skill.
