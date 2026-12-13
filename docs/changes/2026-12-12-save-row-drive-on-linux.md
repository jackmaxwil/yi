---
raise: tests +8
---
The failed-save drive test no longer waits for a sandbox escalation prompt on Linux. Only the macOS sandbox refuses the session-file swap and asks to run it outside; elsewhere the swap just runs, so the drive now goes straight from the first approval to the row that says the save failed. The macOS script is unchanged.
