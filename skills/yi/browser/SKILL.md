---
name: browser
description: >
  Where the browser pane gets its page engine (Moli, or Chrome), the settings that choose it,
  and what to tell a user whose pane shows an error row. Use when the user asks about the
  browser pane, `browser.engine`, `yi browser install`, a `[browser: …]` or `[installing …]`
  row, or `yi plugin add chrome`. You cannot drive the pane: it shows the user a page.
covers: plugin:chrome
---

# The browser pane's engine

`browser.engine` in `~/.yi/config.json` (the Browser engine row on the settings page's Tools
tab) picks the engine; unset is `moli`.

- `moli`: Yi's own pin, fetched and verified by `yi browser install` (about 45 MB, under
  `~/.yi/plugins/moli/`). With no pin the pane runs that install itself and says so in its
  row; a `moli` on PATH stands in only when no pin is installed. `yi plugin` never lists it.
- `chrome`: an installed Google Chrome or Chromium (the macOS app, or `google-chrome`,
  `chromium`, `chrome` on PATH), then the headless shell `yi plugin add chrome` pins (about
  100 MB), which the pane installs itself when none is found.

`browser.path` overrides either engine, and a missing one is never replaced by a download.
`browser.automation` (`moli` or `agent-browser`) is saved but read by nothing yet.

## Recovering

| The pane says | Tell the user |
|---|---|
| `couldn't download moli …` or `… chrome …` | the network refused it; `yi browser install` (or `yi plugin add chrome`) in a terminal retries with the full error |
| `… has sha256 …, yi pins …` | the file on disk is not the pinned build: delete that version's folder under `~/.yi/plugins/<engine>/`, then install again |
| `yi pins no chrome build for …` | no headless shell exists for that machine (Linux on arm64): use `browser.engine` `moli`, install Chromium, or set `browser.path` |
| `Chrome closed its pipe` on Linux | the engine is missing system libraries: `ldd <program> \| grep 'not found'` names them; Moli needs `fontconfig` and freetype |
| `page not drawn: … kitty graphics …` | the terminal cannot show images: open the console in Ghostty or kitty |

## Driving a page from a cell: `yi.browser`

`yi.browser.open(url, width=, height=, scale=, engine=, path=, flags=)` starts a page and
returns a `Page`; every engine lever stays reachable through `page.cdp(method, **params)`,
which sends any Chrome DevTools Protocol command the engine answers and returns its result.
The rest are shortcuts over it: `goto`, `eval` (promises awaited), `wait_for(expr)`,
`resize(w, h, scale)`, `read` (visible text), `tree` (accessibility tree with `@e` refs),
`click(ref_or_selector)`, `type(target, text)`, `press(key)`, `shot(width=, format=, quality=,
clip=, full=, path=)`, `pdf(path, **printToPDF options)`, `events()`, `errors()`, `close()`.

- `flags` go to the engine after Yi's own: `moli serve --help` lists proxies, cookies, user
  agent, `--block-private-networks`, resource families and `--realtime`.
- A `file://` page under Moli is served from its folder over loopback; Moli refuses `file://`.
- Measured on Moli 1.1.28: `shot(format="webp")` is refused; canvas charts (Chart.js) draw
  blank, SVG ones (d3) draw; live screencast frames ignore the device scale, screenshots honour it.
- A session holds 8 pages at once and each keeps its last 200 events; both caps are named in
  the refusal or as a `dropped` event. Close pages you are done with.
- Prefer `read()` or `tree()` over screenshots for what a page says: text is cheaper than pixels.
