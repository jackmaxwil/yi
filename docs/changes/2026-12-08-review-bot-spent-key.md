---
version: 0.1350.0
issue: Refs #2754
shares: #2727 it changes how the review bot presents requests to subscription providers; this changes what the bot does when its key is refused for spend and touches none of that
cut: none scripts/pr_autofix.py
cut: none scripts/pr_review.py
---

On 2026-12-08 the bots' model provider key passed its spending limit, and every review job that followed sent each lens up to six calls the provider refused, posted a void comment saying a lens did not answer, and turned the review check red, again on every later job. Now a call that carries the provider's recorded refusal of the key for spend is sent once, with no repair and no retry, for the review bot and the fixer alike; a prose answer that only mentions such words is still repaired. A review run that meets the refusal opens the one shared alarm issue the fixer already uses, if it is not open. The void comment is no longer posted when nothing was spent; when the round had already spent money, its void records that spend and says the key was refused. While the alarm is open, a review run says so in one line and calls no model. In both cases the review check stays red, since it is what marks a head no round has read.
