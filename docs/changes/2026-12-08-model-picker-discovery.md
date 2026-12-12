---
version: 0.1439.0
issue: Refs #2902
raise: tests +94, comments +2, crate runtime +15, crate tui +57
ledger+: TUI | opening the model picker reads the catalog and any already-discovered custom models without waiting, then refreshes the open picker from one background discovery while preserving the typed filter and selected row (`model_picker::a_slow_provider_does_not_hold_the_picker_open`, T0)
---

The model picker no longer performs provider HTTP discovery on the input thread. It opens immediately with the models already known, and one background fetch fills in dynamic providers when they answer. A late result updates the same picker without clearing the filter or moving the row the user chose.

A provider that never answers no longer freezes the TUI: the input loop keeps handling keys, and the discovery result is discarded if the picker has closed. Repeated opens share one in-flight fetch.