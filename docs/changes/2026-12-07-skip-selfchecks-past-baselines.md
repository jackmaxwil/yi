---
issue: Closes #2725
cut: none scripts/guardrails/check_guardrails.sh
---
A pull request whose only changes under scripts/ are ratchet baselines or TUI proof drives now skips the bot programs' selfcheck rounds in its guardrails lane, as a pull request with no script changes already did. No bot reads those files from the tree, and main and the queue candidate still run every round. In the day after the skip landed, 11 of 23 pull-request guardrails runs paid about five and a half minutes of selfchecks for a baseline change alone.
