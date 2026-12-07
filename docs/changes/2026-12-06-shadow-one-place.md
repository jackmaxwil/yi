---
version: 0.1324.0
decisions: D809, D810
issue: Closes #2546
cut: none scripts/queue_shadow.py
shares: #2708 it adds a clause to the `BOT_ASK` paragraph of docs/FORGE.md; this edits the queue shadow's paragraph, far below it
decision: The three shadows' comparison is summed in the body of the one differences issue, rewritten by the report step when a bot's day comment is new | #2546 asks that the comparison be "readable in one place", and a week of three bots is twenty-one day comments to add up by hand before the owner can weigh a swap; the report step already lists the issue's comments each tick, so the sum costs one more write a day per bot and no read | drop the `forge_pr.alarm` line in `queue_shadow.say`
decision: #2546 closes with the fixer's shadow shipped and `FIXER_SHADOW` still to be set to `on` on the forge, and with the swap left out | the queue's and the review bot's shadows have run on the forge since 2026-12-03 and 2026-12-04, the fixer's merged on 2026-12-06 behind its variable, and the issue itself says "the swap is a separate change the owner approves" | reopen the issue
---

The issue that holds the bot programs' shadow comparisons (#2571, "Queue program shadow differences") now sums them in its own body. Under the paragraph saying what the shadows are, a table has one row for each bot, the merge queue, the review bot and the fixer: the first day it ran in shadow, how many days have finished, and over those days how many ticks were compared, matched, explained, unread and differed, then the days on which anything differed or went unread. It is the count the week in shadow is judged by before a program is swapped in, and until now it meant adding up one comment per bot per day by hand.

The step that already folds each tick into a bot's day comment writes the table, only when that bot's comment for a new day is first posted and the forge took it, so it is one more write a day per bot and none per tick. It reads only the bots' own day comments, which the step lists anyway, and counts only days that had finished at that tick, so a row can trail a late report by up to a day. The day's comment is written first and a refused body is said in the log, so it can cost neither a tick's row nor the job. The live queue, review bot and fixer do nothing differently.
