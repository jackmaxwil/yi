---
version: 0.1424.0
issue: Closes #2798
---

`python3 evals/blocker_census.py` counts what stops a session, over the session files of the last 21 days: how often Yi's wall refused a call, how many todos were blocked on you and how many on something else, how many of the blocks on you came right after a refusal, and how often the `unblock` and `self-repair` skills were read. It prints counts only, never a note or a path, so its output can be pasted anywhere.

Row 0089 of the eval ledger is the count taken before those two skills shipped: 86 todos blocked on the user in 26 sessions, 14 of them right after a wall refusal. Running the census again after two weeks of use says whether the skills moved either number.
