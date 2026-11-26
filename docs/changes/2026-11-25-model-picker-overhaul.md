---
issue: Closes #2398
growth: +818 Zero-dep fuzzy scorer, keyboard and mouse navigation, and loud-cap metadata for the /model picker; weighed adding a fuzzy crate (rejected per dependency budget) and kept the inline bottom view rather than adding a second modal surface.
raise: tests +312, crate console +102, crate tui +716
cut: none crates/tui/src/model.rs
cut: none crates/tui/src/render.rs
---
Overhaul the `/model` picker with multi-token fuzzy search across `provider/id` and display name, matched-character highlighting, full keyboard navigation (`Ctrl+P`/`Ctrl+N`, `PgUp`/`PgDn`, `Home`/`End`, `Space`, `Ctrl+U`, `Ctrl+W`, and `Esc`/`Left` back from the effort stage), loud-cap match and scroll counts with compact context/cost/reasoning metadata, and mouse navigation (hover, click, wheel scroll, and click-outside close) in both console and solo TUI via scoped mouse capture.
