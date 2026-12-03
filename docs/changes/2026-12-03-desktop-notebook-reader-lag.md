---
issue: Closes #2617
---
The Desktop IPython pane and code viewer no longer lag on large input.

- A notebook cell's input is kept between view runs until its code, its state or the theme
  changes, and draws its first 500 lines with a notice that copies the whole cell. A view run
  over cells of 2,000 lines went from 21 to 42 ms to 5.1 ms.
- The code surface (code viewer, language server and debugger panes) draws the first 2,000
  characters of a line, then a faint notice of how many more there are; the notice is never
  copied or hit. A file of 40 lines of 50,000 characters opened in 214 to 245 ms, now 7.3 ms.
- Only texts under 64 KiB are coloured on the UI thread (was 512 KiB, which took 18.6 ms there);
  longer ones colour on a worker. The colouring at that limit now takes 0.7 ms.

Three budget rows hold these numbers: `notebook_long_cells_rerun_ms`, `code_long_lines_open_ms`
and `colour_on_ui_thread_ms`. `tests/budgets/run.py --only NAME` judges one row.
