---
name: desktop-panes
description: >
  Yi Desktop plugin pane: a live dashboard written as pane.js. Two files the Mac app loads on
  save. Use when the user asks for a pane, dashboard or status view in Yi Desktop (a queue, a
  job, a service, a list of their threads), or to fix a pane that shows an error.
match_phrases: |
  ask: pane in yi desktop | desktop pane | add desktop pane
  ask: build pane for desktop | make a pane showing | dashboard in yi desktop
  ask: dashboard pane | status pane | live dashboard pane | queue pane
  ask: pane js | pane shows error | pane not loading | fix my pane
  ask: pane listing threads | custom pane | monitor pane
near_miss: |
  Close the left pane.
  The highlight around a pane is the wrong colour.
  Install Yi Desktop on this Mac.
  Design a dashboard page for our web app.
---

# Plugin panes in Yi Desktop

    ~/Library/Application Support/yi-desktop/panes/<name>/
      plugin.json   {"name": "<name>", "title": "<tab title>", "icon": "chart",
                     "reach": ["host:port", ...], "every": <seconds, 1 to 86400, optional>}
      pane.js       module.exports = { view(ctx) { return [piece, ...]; },
                                       press(id, ctx) {} }      press is optional
      status.json   the app writes it: {"version": 2, "error": null, "pieces": 5,
                                        "waiting": [url, ...], "ungranted": ["host:port", ...]}
      store.json    the app writes it: the pane's own store

A pane is for something the user wants to keep in view: it stays open across sessions, refetches on
its own, and runs with no agent running. A chart or a table for this conversation belongs in a
notebook cell instead; it needs no pane. `<name>` is the folder's name, lower case with dashes.

## pane.js

    const pane = require("@yi/pane");
    module.exports = {
      view(ctx) {
        const q = ctx.http.get("http://ci-host:9100/queue");
        if (!q) return [pane.stat("Waiting", "-")];
        return [
          pane.stat("Waiting", q.waiting),
          pane.stat("Retrying", q.retrying, { tone: "needs_you" }),
          pane.spark(q.history, { label: "last 10 minutes" }),
          pane.table(q.files, { columns: ["name", "state", "tries"], title: "Files" }),
        ];
      },
    };

`view` returns an array of pieces, which the app draws in its own theme:

    pane.stat(label, value, { tone })        tone: "needs_you" | "ok" | "bad" | "warn" | "accent"
    pane.spark(numbers, { label })
    pane.table(rows, { columns, title, note })   a cell may be { text, tone }
    pane.list(items, { title })
    pane.tree(nodes)                         a node is { label, children: [...] }
    pane.button(title, { id })               a press calls press(id, ctx), then view again
    pane.code(text)
    pane.log(lines)

`ctx` is the only way out of the sandbox:

    ctx.http.get(url)             a JSON answer as an object, any other as text, null until it comes
    ctx.store.get(key)            the pane's own store, 256 KiB, kept across reloads and restarts
    ctx.store.set(key, value)
    ctx.feed("threads")           the app's rows, read only, newest 200: threads have id, title,
                                  status; "findings" have title, stage; "logs" have their cells

## How a view runs

`view` is a plain function the app calls again and again; it never waits.

- `ctx.http.get` does not fetch. It returns the answer the app already holds, or null, and notes
  the address; the app fetches it and calls `view` again when the answer lands. So handle null
  first, and never `await`, loop or retry: there is no `fetch`, no timer and no clock (`Date` is
  taken away), and a view that runs 250 ms is stopped.
- `every` in plugin.json is how often the app fetches again while the pane is shown. Leave it out
  for a pane that only reads `ctx.feed` or its store.
- Keep what must outlive a reload in `ctx.store`; a module-level variable is lost when the file
  is saved.
- One load may reach 32 addresses, 8 waiting at once. Build an address from data only when you
  must.

## Reach is the user's to grant

`reach` lists every `host:port` the pane fetches from, the port written even when it is 80 or
443. Each one is off until the user switches it on in the Plugin kit pane, and until then
`ctx.http.get` for it stays null. You cannot switch it on: say which hosts to turn on and where.
Never write the app's settings file to grant one.

## Write, then read status.json

1. Make the folder and write both files. The app looks every second and loads the pane; a save
   to either file reloads it and keeps its store.
2. A second or two later, read `status.json` in the folder. `version` rises on every reload that
   took. `error` null with `pieces` above 0 means it drew.
3. `error` names the line, as `pane.js:6: TypeError: Cannot read properties of null (reading
   'count')`: fix that line and save. An error over a pane that drew before leaves its last
   picture up, so the user is not looking at nothing.
4. `ungranted` lists hosts still off: tell the user to switch them on in Plugin kit. `waiting`
   lists addresses asked and not yet answered; one that stays there is a host that does not
   answer.
5. Tell the user where it is: the Script pane, on the tab with the pane's title. The Plugins pane
   lists every plugin with Reload, Open source and Remove.

No `status.json` after a few seconds means the app is not running, or it is an older Yi Desktop
that loads `pane.luau`: say so instead of guessing. `plugin.json` that does not parse, or with no
`name`, shows as `error` too.

## Failures

- `view must return an array of pieces, not an object`: `view` returned one piece or a wrapper;
  return the array.
- `piece 3 is not one of stat, spark, table, ...`: the third item was not made by a `pane.`
  function.
- `The program ran longer than 250ms without awaiting.`: a loop that does not end, or work that
  belongs on the server the pane reads from.
- `the store is full: it holds at most 262144 bytes`: store less, or a summary of it.
- `[…] kept 8 of 20 web asks ...`: the view asks more addresses than one load may; the rest are
  asked as answers come.
