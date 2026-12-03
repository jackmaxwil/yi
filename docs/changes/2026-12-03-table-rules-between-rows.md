---
version: 0.1257.0
issue: Closes #2610
shares: #2599 edits other rows of the same recorded fixture and nearby assertions
shares: #2596 edits other rows of the same recorded fixture and nearby assertions
shares: #2594 edits other assertions in the same test file
raise: tests +12, crate tui +2
---
A markdown table in the terminal UI draws a rule between every body row, not only under the header. The box, the header rule and the bottom edge were already drawn, but the rows between ran together, so a table with wrapped cells was hard to read. The rows of `task-card-rows.json` that hold a table are re-recorded with the new rules.
