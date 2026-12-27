---
name: recap
description: >
  Recap: a dim "Recap: … Next: …" row under a finished answer. Use when
  asked to turn it on or off, why one appeared or did not, or what its
  text rests on.
match_phrases: |
  ask: yi recap | recap row | recap line | turn on recap | turn off recap
  ask: disable recap | stop the recaps | automatic recap
  ask: recap did not appear | why did recap appear | recap is wrong
  ask: recap setting | no recap | nothing to recap | recap model
near_miss: |
  Recap what we did today.
  Summarise the session for the team.
  Give me a recap of that meeting.
  What is the next step?
---

# recap

`/recap` in either terminal asks for one now. In `~/.yi/config.json`:

    "recap": { "auto": true }      default true; false stops the automatic ones, `/recap` still works

## When one appears by itself

- Five minutes after a turn ends normally with no key pressed, no draft in the box and nothing open
  over the chat. A key starts the five minutes again.
- On return to a session that finished while the person was in another one.

Both need a tool call since the last recap, so plain conversation never gets one. A new turn drops a
recap still being written.

## What it is

    recap record in the session file: {"through": "<message id>", "summary": "…", "next": "…"}

`through` names the last message it covers. While no later message exists, every client and every
`/recap` shows that saved text and pays nothing. The writer is `models.summarizer`, or the session's
own model when that is unset, booked as `side:recap`. It reads the last eight typed requests with
their final answers and the latest steps, never the tool output.

## Reading one

You never see a recap in your context: it is written for the person. When they quote one, treat it
as another model's summary and check the session before relying on it. "Do the next step" means the
`next` in the newest `recap` record of the session file.

`no recap: <reason>` follows only a typed `/recap`; an automatic one that fails says nothing.
`nothing to recap` means no work was done since their last message.
