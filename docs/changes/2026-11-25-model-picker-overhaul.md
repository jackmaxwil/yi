---
version: 0.1141.0
issue: Closes #2398
growth: +794 Zero-dep fuzzy scorer, keyboard and mouse navigation, and loud-cap metadata for the /model picker; weighed adding a fuzzy crate (rejected per dependency budget) and kept the inline bottom view rather than adding a second modal surface.
cut: none crates/tui/src/model.rs
cut: none crates/tui/src/render.rs
shares: #2399 orthogonal model_picker.rs tests (Antigravity tier collapse vs fuzzy search and mouse tests)
shares: #2396 orthogonal mouse/input/render changes (trace spans vs BottomView mouse hit-testing)
raise: crate console +102, crate tui +692, tests +370
---
Overhaul the `/model` picker with multi-token fuzzy search across `provider/id` and display name, matched-character highlighting, full keyboard navigation (`Ctrl+P`/`Ctrl+N`, `PgUp`/`PgDn`, `Home`/`End`, `Space`, `Ctrl+U`, `Ctrl+W`, and `Esc`/`Left` back from the effort stage), loud-cap match and scroll counts with compact context/cost/reasoning metadata, and mouse navigation (hover, click, wheel scroll, and click-outside close) in both console and solo TUI via scoped mouse capture.
