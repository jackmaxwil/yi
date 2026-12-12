---
issue: Refs #1719
cut: none scripts/intake/bridge.py
cut: none .forgejo/workflows/intake.yml
ledger~: GitHub-to-forge intake | gated manual | live
ledger~: GitHub-to-forge intake | is inert (cron commented) | runs every 20 minutes as yi-bot
---
The GitHub intake now runs on its own. Every 20 minutes the `intake` workflow polls the public GitHub repository and, as yi-bot, imports each open pull request from a named, signed contributor as a draft forge PR labelled `external` and `autofix:hold`, or comments the refusal on GitHub; a forge PR that merged is answered `landed as <sha>` and its GitHub PR closed. The poll clones and pushes the forge over HTTPS with the bot's token carried in git's environment for the forge host alone, since the runner has no SSH key. Max's allowlist entry follows his GitHub rename from `max-ludwick-fox` to `mludwick8`; the account id and signing key are unchanged. An imported PR's CI still waits for the owner's `run-ci` and the `external` runner, which is not yet registered. An imported PR, one labelled `external`, no longer has to cite a forge issue in its body: its contributor works on GitHub and cannot see the forge's register. Max's own GitHub account `Madmaxme` joins the list beside it, pinned to its account id, its GitHub no-reply address and the one SSH key that account publishes.
