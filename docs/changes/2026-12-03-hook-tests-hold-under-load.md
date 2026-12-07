---
version: 0.1273.0
issue: Refs #2535
cut: none python/yi_runtime/tests/test_recipes_write.py
---
Three kernel-side Python tests that the commit hook runs no longer fail on a busy machine, which turned away builders' commits and the fixer's (#2609: "the commit hook refused the fix … FAILED (errors=2)"). Each waited a fixed time for something that only takes that long on a quiet machine; each now waits on the state it needs. No product code changes: in each case the code under test does what it says, and the test's clock was the fault.

- `test_recipes_write`'s two tests of a recipe that outlives its cell gave the recipe 0.08 s or 0.05 s of work and then slept 0.15 s or 0.12 s before reading the wake the recipe sends when it ends. The wake goes out from the run's done callback one loop turn later, so a slow loop read an empty list (`Lists differ: [] != [{'name': 'run7', …}]`, `IndexError: list index out of range`). The recipe now ends when the test releases it, and the test waits until the wake has arrived.
- `test_yi_resume`'s test of a live child being reconnected gave its first run a 0.2 s budget and expected the build done and the deploy child started inside it (`('unresolved', [], 0) != ('unresolved', ['build'], 1)`). The first run now goes until the deploy child is up and is then stopped.
