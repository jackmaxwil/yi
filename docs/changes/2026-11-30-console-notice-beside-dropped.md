---
version: 0.1176.0
issue: Closes #2486
raise: tests +18, comments +1, crate console +16, crate runtime +1
---
The console's bottom row shows a notice ("the agent added Cargo.toml as a tab", "copied 3 lines")
beside the connection, banner and dropped-frame text, instead of only when that text is empty. One
unknown request from the worker used to set a dropped-frame count that held the row for the rest of
the session, so every later notice was hidden; it also made a console drive test fail on main.
