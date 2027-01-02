---
name: browser
description: >
  Drive, read and screenshot web pages with Moli from a cell, to check a web app you changed
  or read a page that needs a browser; plus where the browser pane gets its engine and what
  to tell a user whose pane shows an error row. Use before the first `yi.browser` call, or
  when the user asks about the pane, `browser.engine`, `yi browser install` or `yi plugin add
  chrome`. The pane itself only shows the user a page: drive pages through `yi.browser`.
covers: plugin:chrome
match_phrases: |
  ask: moli | yi browser | moli browser | use moli | browser pane
  ask: open browser pane | browser pane error | browser engine
  ask: yi browser install | install chrome plugin | drive web page
  ask: screenshot the page | screenshot the web page
  ask: check web app in browser | open in browser | read page in browser
  ask: browser not loading | test site in browser | page needs browser
near_miss: |
  Which browser do our users prefer?
  Write a landing page for the browser game.
  Search the web for the docs.
  The file browser column is too narrow.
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
- `open` and `goto` refuse `file://`: a page on disk is read by the host, outside the cell's
  sandbox. Serve its folder from a cell (`python -m http.server --bind 127.0.0.1`) and open that.
- Measured on Moli 1.1.28: `shot(format="webp")` is refused; canvas charts (Chart.js) draw
  blank, SVG ones (d3) draw; live screencast frames ignore the device scale, screenshots honour it.
- A session holds 8 pages at once and each keeps its last 200 events; both caps are named in
  the refusal or as a `dropped` event. Close pages you are done with.
- A page lives as long as its kernel. One that ended with the kernel is named in the next cell's
  result; open it again. A page whose engine died gives its place back at the next `open`.
- Prefer `read()` or `tree()` over screenshots for what a page says: text is cheaper than pixels.

## Moli's command line in bash

Once installed, `moli` is on the PATH of bash and the kernel. One-shot reads, flags checked
against `moli fetch --help` (1.1.28); a page on disk goes through `yi.browser`, since Moli
refuses `file://`:

    moli fetch --dump markdown --wait done https://docs.rs/serde
    moli fetch --dump semantic_tree_text --wait-selector main http://localhost:5173
    moli fetch --eval 'document.querySelector("form").checkValidity()' http://localhost:5173/signup
    moli fetch --layout --dump screenshot http://localhost:5173 > shot.png
    moli fetch --layout --dump pdf http://localhost:5173/report > report.pdf

A fetch asks once as any network read does. `import`, a `serve` bound off loopback, and flags
that weaken a page's guards or carry credentials (`--disable-web-security`, `--cookie-jar`,
`--profile-dir`, `--client-key` …) ask every time. Markdown is about a quarter the size of the
semantic tree for the same page: read markdown unless you need roles or refs.
