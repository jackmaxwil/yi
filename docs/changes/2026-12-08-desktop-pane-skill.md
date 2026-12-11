---
version: 0.1375.0
issue: Refs #2789
ledger+: desktop app | ; beside a plugin pane's two files the app writes `status.json` (the loaded version, the error with its `pane.js` line, the pieces drawn, addresses never yet answered, hosts not switched on), which the `desktop-panes` skill has a Yi session read after it writes a pane, and a headless run told `--files <folder>` reads that folder as the user's own (`script_pane::pane::tests::a_plugins_folder_says_how_it_stands_and_names_a_failing_line`, `script_pane::pane::tests::a_timed_refresh_of_an_answered_address_is_not_waited_on`, journey `plugin-pane`, T2)
---
Yi can now build a Yi Desktop pane from a plain request and check its own work.

- A new bundled skill, `desktop-panes` (`skills/yi/desktop-panes/SKILL.md`), teaches a session the
  plugin pane: the folder and its two files, the pieces, `ctx`, how a view runs (it never waits;
  `ctx.http.get` returns what the app already holds), that reach is the user's to switch on, and
  the loop of writing the files and reading `status.json`.
- Yi Desktop writes `status.json` beside each plugin's files whenever how it stands changes:
  `{"version", "error", "pieces", "waiting", "ungranted"}`. A session has no eyes on the app; this
  is how it learns its pane loaded, which line failed, and which hosts the user still has to
  switch on. A timed refresh of an address already answered does not rewrite it.
- "Build a pane…" tells Yi about `status.json` too.
- A stat's value and label are cut with an ellipsis inside their tile; in a pane 190 points wide
  RETRYING ran over the DONE tile.
- A headless run of the app reads a folder of user files when told `--files <folder>`, so a
  journey can cover settings, themes and plugin panes; the `plugin-pane` journey loads a pane
  from such a folder and sees it drawn.

Proved live on 2026-12-08: a session on `anthropic/claude-sonnet-5-5` (the owner's default; the
OpenRouter key was over its weekly limit and the Kimi subscription refused, so GLM 5.3 flash and
Kimi K3.1 could not run) was asked in Desktop's chat for a CI queue pane. It read the skill, wrote
`plugin.json` and `pane.js`, read `status.json`, and said which host to switch on; switched on,
the pane drew the queue and refreshed every five seconds.
