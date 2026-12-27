---
name: verify
description: >
  Drive a change live and capture its text and a picture: how to run the program
  a change touches the way its user would, for a web page, terminal program, Mac
  or phone app, CLI, HTTP service or agent. Use when the drive row starts, before
  claiming a goal, or when asked to check, try or prove that something works. Do
  NOT use to debug a failure (that is the debug skill).
match_phrases: |
  ask: dogfood | test it live | try it live | open ghostty window
  ask: drive the app | prove it works | drive and prove | try all tools
  ask: verify it works | check it works | does it actually work
  ask: test the new feature | show it working | take a screenshot of app
  ask: test it end to end | run it and see | confirm fix works
  ask: make sure it works | open a window to test | build it and open
near_miss: |
  Verify the claim in paragraph two with a source.
  Does Tuesday suit you for a call?
  Why does the test fail on Linux?
  Write a unit test for the parser.
---

# verify

A passing suite proves the tests pass. It does not prove the change does what the request
asked. After an edit the runtime adds a drive row to the todo list. It closes when its
evidence quotes the program's own output and a picture of the program reached the session,
or when it is dropped with the reason the change has no surface (a comment, a rename the
compiler checks).

## First, this project's check

Run the project's own gate before driving, and judge it by its exit code:

1. `check.gate` in the project's config, when it is set.
2. Otherwise the repository's own entry point: a `justfile` recipe, a `Makefile` target,
   `package.json` scripts, `pyproject.toml` or `tox.ini`, `cargo test`, `go test ./...`.
   Its README or contributing guide names the one the maintainers run.

Pipe nothing after it: `cmd | tail` reports `tail`'s exit, not the check's.

## Then, drive the surface

| Surface | Run it | Text to quote | Picture |
|---|---|---|---|
| web page | start the dev server in the background, open it with `yi.browser` (the browser skill) | `await page.read()` or `await page.tree()` | `await page.shot(width=1024, path="shot.png")`, then `read` the file |
| terminal program or TUI | in `tmux new -d -s drive '<program>'`, send keys with `tmux send-keys` | `tmux capture-pane -p -t drive` | a screenshot of the terminal window (`screencapture -l <window id>` on a Mac, the desktop skill) |
| Mac app | build and launch it | the agent-desktop snapshot | `screencapture -x shot.png` or agent-desktop's screenshot |
| phone app | build for the simulator, `xcrun simctl install booted` and `launch` | the launch output and `xcrun simctl spawn booted log show --last 1m` | `xcrun simctl io booted screenshot shot.png` |
| CLI | the built binary from a fresh shell, on a real input | its output and exit code | none: `no picture: CLI` |
| HTTP service | start it, then `curl -sS -i` the changed route | status line and body | none: `no picture: HTTP` |
| agent or model behaviour | one run on the cheapest real model the project uses | the run's own output or event stream | none: `no picture: agent run` |

Drive the path the request named, with the input it named. A happy path the request did
not ask about proves nothing about the one it did.

## Recovering

- No display, no simulator, a sandbox denial: `block` the drive row on the user and say what
  would unblock it (an install, a device, a permission). Never close it on a guess.
- A server that will not start: its first error line is the finding. Quote it and fix the
  change, not the drive.
- A model that cannot see images still records the picture for the user: name its path in
  the answer so they can look.
- A capture that shows something other than the request: the row stays open. Fix, then
  drive again.

## The regression, seen red

A fix carries a test that fails on the unfixed code for the fix's own reason: revert the
fix, run the test, watch it fail, restore, run it green. Say in the report that you saw it
red. The test is the fix's guard; the drive is its proof.

## Closing the row

`done` with the captured line in backticks as evidence, after the picture was read. A
surface with no picture says `no picture: <surface>` in the evidence. "3 of 4 behaved" is
not done.
