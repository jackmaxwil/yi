---
version: 0.1287.0
issue: Closes #2650
shares: #2636 both edit scripts/forge_pr.py: this branch changes two scratch-file lines in the selfcheck, #2636 edits other functions; whichever lands second merges main
shares: #2635 both edit scripts/forge_pr.py: this branch changes two scratch-file lines in the selfcheck, #2635 edits other functions; whichever lands second merges main
---

The forge_pr selfcheck writes its scratch pull request bodies to a temp file of its own on each run, so two gate runs on one machine no longer delete each other's file and fail with FileNotFoundError.
