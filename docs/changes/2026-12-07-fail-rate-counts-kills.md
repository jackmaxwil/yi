---
issue: Closes #2747
cut: none scripts/pr_autofix.py
shares: #2727 it changes how the fixer's worker calls a model and prices it; this changes the daily report's counts, in other functions
---
The fixer's daily report counted only attempts that ended missed or failed in its seven-day fail rate, and left out attempts it cut off at their time limit after paying a model: on 2026-12-07 it read 27 of 182 rows, 14.8%, while 15 such rows that day went uncounted, and over the week before 16 of them cost $29 of the $45 spent on attempts that pushed nothing. A paid attempt cut off at its limit now counts as a failure under its own class, `cut off`, while one cut off before any model was asked stays out; and a new line under the classes says how much of the week's spend went on attempts that pushed nothing, with a recorded decline counted as an answer. The rate is now taken over the rows that paid a model or ended missed or failed, where it was taken over every fixer row, reruns and deferrals included; and a capped row that pushed what it had finished counts as a push, as the fixer's own miss count reads it.
