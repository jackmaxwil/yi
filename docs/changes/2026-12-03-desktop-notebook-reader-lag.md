---
version: 0.1279.0
issue: Closes #2617
cut: none desktop/crates/panes/src/ipython/pane/cell.rs
---
The Desktop IPython pane and code viewer no longer lag on large input.

- A notebook cell's input is kept between view runs until its code, its state or the theme
  changes, and draws its first 500 lines with a notice that copies the whole cell.
- The code surface (code viewer, language server and debugger panes) draws the first 2,000
  characters of a line, then a faint notice of how many more there are; the notice is never
  hit, a selection that reaches into it copies the whole line, and the view scrolls sideways
  only as far as a cut line is drawn.
- Only texts under 64 KiB are coloured on the UI thread (was 512 KiB); longer ones colour on a
  worker.

Three budget rows hold the timings: `notebook_long_cells_rerun_ms`, `code_long_lines_open_ms`
and `colour_on_ui_thread_ms`. `tests/budgets/run.py --only NAME` judges one row.
