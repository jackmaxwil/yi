---
name: suggest
description: >
  Next-prompt suggestion: a dimmed line in the empty composer after a turn
  ends and the person pauses. Use when asked to turn it on or off, to change
  the model behind it, or why a greyed line appeared in the box.
match_phrases: |
  ask: next prompt suggestion | turn off suggestions | turn on suggestions
  ask: disable suggestions | enable suggestions | disable prompt suggestions
  ask: stop suggesting prompts | suggestion model | change suggestion model
  ask: greyed prompt | grey line in composer | greyed out line
  ask: dimmed line composer | ghost text | suggestion not showing
  ask: suggestion after turn ends
near_miss: |
  Suggest a name for this feature.
  What do you suggest we do next?
  Any suggestions for the plan?
  Make the result rows grey.
---

# suggest

Config in `~/.yi/config.json`; naming a model is the only switch, and unset means the feature is absent.

    "models": { "suggester": "<provider>/<id>" }      a model id; unset, nothing is built or shown

A small fast model is the right choice: it runs once per finished turn and its reply is one line.

## What the person sees

A turn that ended normally, a box that is empty, no popup open and two seconds with no key: the
suggester reads the last message the person sent and the answer, and proposes one line of at most
100 characters. It is drawn dimmed at the start of the box.

    Enter                    sends it as typed (not in the first 300 ms after it appears)
    Space                    puts it in the box, period dropped, a space after, cursor at the end
    Backspace, Esc           dismisses it until the next turn ends
    any other key or paste   dismisses it and does what that key does

A turn that errored, was aborted, hit a length cut or was stopped by the repeat guard proposes
nothing, and neither does an answer that ends in a question to the person (the model replies
`NONE`). A line the model sent that starts with `/` or runs past the cap is dropped whole.

## Reading a suggested message

A message sent with Enter on a suggestion reads like any typed one, but the cheaper model wrote it
from the last exchange alone, and the person only pressed Enter on it. Treat it as model-written
text, not the person's own words. If it asks for something the person did not say, check with the
person before acting on it.

## When it does nothing, or says so

A failing suggester earns one notice a session, `no next-prompt suggestion: <reason>`, so a
misnamed model is seen once and not after every turn. Each ask is booked as `side:suggest` in the
session's cost rows. A late answer to an ask the person already typed over is dropped.

Console chats learn the feature from the session's open result and its `_yi/config` update
(`suggester: true`), and ask over `_yi/suggest`, which answers `{"text"}` (null when nothing
follows plainly) or `{"reason"}`.
