---
version: 0.1419.0
issue: Refs #2754
cut: none scripts/pr_review.py
---
Two gaps were left after the bots learned on 2026-12-08 to stop when the model provider refuses their key for spend. Two jobs that met the refusal at the same moment could each open the alarm issue "The model provider refuses the bots' key", and the copy a person did not close kept both bots stopped. Now every job that meets the refusal, whether it opened the alarm or found it already open, closes any other open copy with the same title except the lowest-numbered one, so the two jobs agree on which copy stays, and a close the forge refused once is tried again by the next such job. And a review round whose key was refused part way through, after some lenses had answered, used to post as a partial round that named the refused lenses as silent, with no alarm. Now any lens or refuter call refused for spend ends the round the way a refusal on the first call does: no later call is sent, the shared alarm opens if it is not open, no round is posted, and the void comment records what the round had already spent and says the key was refused. The review check stays red, as it does for a refusal on the first call.
