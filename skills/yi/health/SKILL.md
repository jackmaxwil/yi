---
name: health
description: >
  Yi's own failures: rank them, fix the setup, report a bug. Use when
  the user asks why Yi keeps failing or refusing, what is wrong with Yi,
  whether an update fixes it, how to report a bug in Yi, or mentions a
  "Yi health" line. Do NOT use for a failing command, test or build of
  the project's own (debug).
trigger: yi stats --by failures, yi debug report, yi health, health.notice, known-fixes.json
match_phrases: |
  why.health: yi keeps failing | why does yi keep | what is wrong with yi
  why.health: yi keeps refusing | yi is broken | yi acting up
  rank.health: yi failures | failures in yi | errors in yi
  report.health: report a yi bug | bug in yi | tell the yi developers
  fix.health: did the yi update fix | too many open files
near_miss: |
  Why does this test keep failing?
  Fix the bug in the login form.
  Add a health check endpoint to the server.
  Report the failures in the build.
  Update yi to the newest version.
---

# health

count → is it Yi, the setup or the project → check one session → update, sign in, report, or fix

```
yi stats --by failures [--since 30d] [--top N] [--json]
yi debug report <id> [with-text]
```

The first prints one row for each failure, most calls lost first:

```
  lost sessions  whose  what / next
    87        8  Yi     bash: failed to spawn: Too many open files (os error 24)
                        yi debug report uncategorised/ea5be773da09
```

An id is `<kind>/<12 hex>`, or `<provider>/<class>` for a sign-in, a limit or
the network. The same refusal is one row whatever tool, path or number it named.

## Read a row before you believe it

- **lost** counts at most 25 a session, so one runaway cannot hide the rest.
  `--json` has `total` and `worst` (the most in one session).
- **whose** is `Yi` (Yi refused, skipped or broke) or `setup` (a login, a limit,
  the network). The project's own failing commands are one total under the
  table and never a row.
- A row is a count, not a verdict. A permission refusal, a held answer or
  a stale edit may be Yi doing its job. Before you call one a bug, open two of
  its sessions (`session_search` with the row's words) and say what the user
  lost. If the next call worked first time, it cost one call; say that.
- `kind` `held` is an answer Yi sent back to the model to correct.
- Bot runs are a second table. Never add the two together.

## The next step, by what the row says

| It says | Do |
|---|---|
| `fixed in X: yi update` | offer the update; the row stops after it |
| `fixed in X, which you run` | nothing: these happened before the update |
| `came back in X` | the fix did not hold; report it and say so |
| `yi login <provider>` | the user signs in (`login`) |
| `is limiting you` | wait, or pick another model (`models`) |
| `yi debug report <id>` | no known fix: report it, below |

A session older than the version stamp counts as `unknown`, and a fix cannot be
checked against it; the report says how many.

## Report one

`yi debug report <id>` prints counts, dates, versions, models and the system,
and the page to file it on. It sends nothing. The error's words are left out
because they can hold a path or a line of the user's code; `with-text` adds
them with keys masked. Show the user the text and let them send it.

## Fix one

With a `Yi source:` line in your prompt, take the id and two of its sessions to
`yi://skills/self-repair`. The change that fixes it carries one line in its
change file, `fixes: <id>`: the release that holds it then tells everyone who
has the row that an update ends it. Without that line nobody is told.

## The line at the start of a session

Once a day Yi counts, and if one session hit the same failure of Yi's 25 times
the next session opens with one line, once a failure and version. `health.notice`
in `~/.yi/config.json` (true or false, default true) turns it off; the report
works either way.
