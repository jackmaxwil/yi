---
version: 0.1383.0
decisions: D831
issue: Refs #1908
decision: use unique temporary files for forge selfcheck fixtures | parallel environment variants must not unlink each other's fixtures | restore fixed names only if the selfcheck is serialized
---

Use unique temporary files for the forge selfcheck's edit fixtures. Parallel environment variants previously shared fixed filenames, so one variant could unlink another's body and fail with `FileNotFoundError` before the edit ran.
