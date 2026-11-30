---
issue: Refs #2482
raise: crate browser +595, crate cli +36, crate console +385, crate permission +47, crate runtime +549, crate tools +46, crate tui +100, crate types +17, tests +515, comments +91
growth: +901 the engine choice and Moli pin (stage 1), a loopback page origin with its traversal checks and the file:// rewrite Moli needs (stage 2), the router's error listener and freeze, notebook html and svg displays in both clients (stage 3), and the view chip and link for reply fences (stage 4); the engine choice in yi-browser (each engine's search order and flags), the Moli pin row with four targets, `yi browser install`, the console and Desktop launch paths reading `browser.engine`, and two settings rows. Weighed and left out: a separate engine crate (the pin table and fetch already exist in yi-tools and yi-kernel), a Desktop WKWebView (the owner: "one engine final for desktop. no web view"), and compiling an engine in (Blitz and Boa added 188 crates to Yi's lock; the owner: "that sounds way too heavy to me")
decision: The page engine is a Yi primitive whose default is Moli, pinned per release with a sha256 for each archive and its program, fetched and verified on first use by `yi browser install`, and never listed, synced or removed by `yi plugin`; Chrome and agent-browser stay optional plugins chosen by `browser.engine` and `browser.automation` | the owner: "i dont want a core feature like this to be dependent on yi plugins like chrome or moli", "I am leaning towards a foundational Yi primitive, not optional plugin", "chrome would be demoted, but still optional alternative plugin for yi. "browser" would be a setting in settings page. same with agent-browser", "pinning releases is a good call" | set `browser.engine` to `chrome`, or drop `ENGINE` and the `browser` verb
ledger~: console browser pane | `yi-browser` runs the installed | `yi-browser` runs the engine `browser.engine` names, Moli unless set, whose pin `yi browser install` fetches and verifies on first use; with `chrome` it runs the installed
cut: none crates/console/src/app/mouse.rs
cut: none crates/console/src/browser.rs
cut: none crates/console/src/lib.rs
cut: none crates/tui/src/markdown/run.rs
cut: none crates/tui/tests/run_chip.rs
cut: none desktop/crates/sources/src/browser.rs
cut: none skills/yi/browser/SKILL.md
cut: none crates/browser/src/lib.rs
shares: #2449 both edit one row each in crates/types/src/config.rs and settings.json: that PR the node.slots row, this one the browser rows
shares: #2446 crates/types/src/config.rs: that PR the provider id check, this one BrowserConfig
shares: #2434 settings rows, config fields and console options: that PR adds the suggester, this one the browser engine; neither touches the other's lines
shares: #2489 crates/console/tests/drive.rs: this branch adds the browser engine there and leaves that pull request's lines alone
shares: #2487 crates/console/src/app/notebook.rs, crates/console/src/lib.rs: this branch adds the browser engine there and leaves that pull request's lines alone
shares: #2485 crates/console/tests/drive.rs: this branch adds the browser engine there and leaves that pull request's lines alone
shares: #2475 crates/cli/src/plugin.rs, crates/console/src/app/settings/mcp.rs, crates/console/src/model.rs, crates/console/tests/drive.rs: this branch adds the browser engine there and leaves that pull request's lines alone
shares: #2466 crates/tools/src/plugin.rs: this branch adds the browser engine there and leaves that pull request's lines alone
---
The browser pane in the console and the web pane in Yi Desktop now run Moli, a headless browser built for agents, unless `browser.engine` says `chrome`. Moli is pinned at 1.1.28 for macOS and Linux on arm64 and x86_64, each with the release's archive digest and the measured digest of the program inside it. The first page fetches it through `yi browser install` (about 45 MB; the console shows the install row, as it did for Chrome), and a later run re-verifies the pin before using it. A `moli` on PATH stands in only when no pin is installed; `browser.path` still overrides either engine. Chrome's search order and launch flags are unchanged. Moli runs as `moli serve --layout --remote-debugging-pipe --screencast-interval-ms 100 --profile-dir <dir>`, which speaks the same CDP over the same pipe the pane already drives. Two settings rows, Browser engine and Browser automation, sit on the Tools tab of both clients' settings pages. The automation setting is read by nothing yet; stage 7 of #2481 gives the model Moli's verbs.

On Linux, Moli needs `libfontconfig.so.1` and freetype, which a slim container lacks.

A page is served to Moli from a loopback origin that answers only under a random path token and only for files inside its one folder: `..`, an escaped `..` and a symlink out are refused. Moli refuses `file://`, so a `file://` address under Moli (Desktop's report pane, a written visual) is served from its folder this way. A watching router installs an error listener before the page's scripts and reports what it logs as a page error, since Moli sends no `Runtime.exceptionThrown`; a page can freeze on its last frame and thaw. A kernel cell's `text/html` and `image/svg+xml` displays now reach both notebooks: the newest is drawn by the page engine where the newest plot goes (console) or below its cell (Desktop's IPython pane, the browser source's third page), and older ones show a size row. A reply's `html` or `svg` fence gets a ◆ view chip in the console, beside the ▶ run chip, that opens it as a page in a browser pane; Desktop's chat shows a View the page link under a finished answer. A fence past 16,384 characters is not drawn and says so.

A cell drives pages with `yi.browser`: `open` takes the viewport, device scale, engine, a program path and extra engine flags, and `page.cdp(method, **params)` sends any DevTools Protocol command the engine answers, so no lever is out of reach. Shortcuts over it: `goto`, `eval`, `wait_for`, `resize`, `read`, `tree` (accessibility nodes with `@e` refs), `click`, `type`, `press`, `shot` (width, format, quality, clip, full page), `pdf`, `events`, `errors`, `close`. The host holds 8 pages a session and 200 events a page, each cap named where it cuts.

`moli` in bash is judged like `curl`: `--version` and `--help` run free, a fetch or a loopback server asks once as any network read does, and `import`, a server bound off loopback, or a flag that weakens a page's guards, carries credentials or writes a profile (`--disable-web-security`, `--insecure-disable-tls-host-verification`, `--client-cert`, `--client-key`, `--cookie-jar`, `--profile-dir`, `--web-bot-auth-key-file`, `--remote-allow-origins`) is destructive.

Before a final reply with `html` or `svg` fences ends a run, each fence is loaded in the installed Moli at 800x450 with the error listener in place before the page's scripts run. A fence that threw, or drew no visible text and no element with an area, comes back to the model once per run as a host notice naming the fence and the errors (capped at 2,048 characters). With no installed Moli nothing is checked and nothing is installed.

The console's browser key (⌘⇧B, ⌥w) opens the last local URL the session printed, else the newest `.html` file the session wrote, which makes it the console's twin of Desktop's report pane.

In the console, a reply's `html` or `svg` fence keeps 12 rows under its header, and the focused chat's newest such fence on screen runs live over them: one page a console, reopened only when the fence changes and dropped once it scrolls away. A press inside it, and the drag and release it begins, go to the page.

In Yi Desktop the focused chat draws the newest finished answer's `html` or `svg` fence live under it, 320 points tall, through the browser source's fourth page; presses and keys on it reach the page. The IPython pane and the chat share one live-page module (`yd_panes::live_page`).
