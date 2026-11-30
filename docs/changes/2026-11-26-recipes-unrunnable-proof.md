---
version: 0.1167.0
issue: Refs #2416
cut: none python/yi_runtime/src/yi/recipes/atoms.py
---
A proof the shell cannot run is no verdict (#2416). The first run of `yi.recipes.fix` by a real model (`openrouter/deepseek/deepseek-v4.1-flash-1017`, on a four-function Python fixture) planned `python tests/test_calc.py …` on a machine that has only `python3`: the test edit landed because exit 127 read as the red it wanted, and the change then failed on the same missing command. `atoms.unrunnable` reads a check as unrunnable when it exits 127 and the shell says `command not found`, which leaves a script the edit has yet to create an honest red; `_land` takes such an edit back out whatever colour was wanted and says the proof could not run. `fix` checks the planned proof on the fork before any writer is spawned, plans once more with the shell's words as data, and stops with `asked` when the second plan's proof cannot run either. The planner's instructions now say the proof runs from the repository's root with what is installed there. The same run, repeated on the fixed code, returned `1 proven, 0 left` with the test seen red and then green.
