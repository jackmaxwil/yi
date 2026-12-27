---
name: plugins
description: Install and manage pinned plugins: the Plugins tab, /plugins, yi plugin
match_phrases: |
  ask: install plugin | install the plugin | add plugin | remove plugin
  ask: update plugin | update plugins | uninstall plugin | list plugins
  ask: yi plugin | plugin add | plugins tab | manage plugins
  ask: plugin out of date | plugin not installed | plugin fails to install
  ask: which plugins installed | pin plugin
near_miss: |
  Critique the plugin system proposal.
  Write a VS Code extension for this.
  How does the plugin loader verify a hash in code?
  Plug the numbers into the formula.
---

# Plugins

A plugin is a pinned program (ripwire, chrome, agent-desktop, agent-browser) that yi downloads, checks against a sha256 and installs under `~/.yi/plugins/<name>/<version>/`. The Plugins tab of settings (console ← → to the Plugins tab, desktop settings tab, solo TUI `/plugins`) lists each with its state: installed, out of date, on PATH but not pinned, not installed, or not built for this machine.

`/plugins list | add <name> | remove <name> | update [name]` runs in chat. `yi plugin list [--json] | add <name>|--all | remove <name> | update [name] | sync` runs in bash. `update` with no name brings every installed plugin to this yi's pin.

## Keys on the tab

`i` install, `u` update, `x` remove (asks), `R` refresh, enter does the row's main action. Installing a plugin that drives this Mac or a browser asks first, and `add --all` never installs one: only an explicit add does.

## Taking effect

A plugin works from the next spawned command or session: installed programs go first on PATH at spawn, and the card attaches per session. A download can take a minute; the row shows work in progress and a failure stays on the row.
