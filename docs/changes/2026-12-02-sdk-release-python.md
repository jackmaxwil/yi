---
version: 0.1219.0
issue: Refs #2470
---
The SDK's release job runs its script with the interpreter the gates use (`scripts/py.sh`) instead of the runner's bare `python3`. The first tagged run, `yi-sdk-v0.1.0` on 2026-12-02, died before building anything with `ModuleNotFoundError: No module named 'tomllib'`: the runner's `python3` is 3.10 and the package's version reader needs 3.11. Nothing was uploaded. The tag is moved to the commit that carries this fix, since a tagged run uses the workflow of the commit it names.
