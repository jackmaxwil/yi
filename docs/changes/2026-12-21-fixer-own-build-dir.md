---
version: 0.1553.0
issue: 3143
cut: none scripts/pr_autofix.py
---
The pull-request fixer builds its scratch copies in a build folder of their own. It checked main and a pull request in two trees that shared one `CARGO_TARGET_DIR`, and cargo took the other tree's artifacts for fresh, so a check could judge code the branch did not hold. `scratch_worktree` now points the build at `<target>-scratch` for as long as the scratch copy is open and hands the same folder to the confined run. `scratch_build_selfcheck` builds two copies that differ by one function and fails with `E0599` when they share a folder.
