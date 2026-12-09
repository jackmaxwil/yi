---
version: 0.1353.0
ledger~: console settings pane | a tab per group of every `config.json` leaf served by the daemon | that tab now edits a list or a json row in place (a comma list or JSON, refused on save) except keys, which stays redacted, and every engine leaf (model, port, args) has its own row
raise: crate console +72, crate runtime +39, crate types +26, tests +116, comments +1
cut: none crates/console/src/settings.rs
cut: none crates/runtime/src/settings.rs
cut: none crates/types/src/settings.json
---

Settings edit where they sit, and an engine's port and flags have rows of their own.

A list or a json setting drew a value nobody could change from the TUI: the daemon redacted it to
its entry count, and the pane pointed at config.json. The sixteen rows whose value is not a secret
now carry it and edit in place, as a comma list or as JSON, refused on save when it does not
parse. `keys` stays redacted and still points at config.json.

Each local engine gains `model`, `port` and `args` rows, so a port or a flag is set in the page
instead of by hand-writing json. The block row stays, because the engine control installs, starts
and stops the engine.

Sixty-one rows carry a default, taken from the code's own fallback or from the help sentence that
already stated it, so the value column reads `0.9 (default)` rather than `unset`. The daemon fills
the three role rows from the primary model, so a row nobody set shows the model that will run.

The editor a person opens on a row they never set starts from that default, not from an empty box.
