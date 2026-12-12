---
version: 0.1438.0
issue: Refs #1719
cut: scripts/intake/bridge.py | emails = set(case.contributor["emails"]) | the exact-string comparison refused a commit address that differed from the pinned one only in case
cut: scripts/intake/bridge.py | if commit.author not in emails or commit.committer not in emails | the same comparison, folded on both sides now
cut: scripts/intake/bridge.py | git(["clone", "--quiet", "--bare", "--single-branch", "--branch", "main", "--no-tags", self.source, str(self.source_repo)], secs=CLONE_SECS) | the clone, the mirror rewrite and the push now run with forge_pr.forge_env, so the forge is reached over HTTPS with the bot's token in git's environment
ledger~: GitHub-to-forge intake | is inert (cron commented) | admits Max's two logins, still a manual pass
---
The intake's allowlist now names Max Ludwick's two GitHub accounts: `mludwick8`, which is the renamed `max-ludwick-fox` and keeps its account id and signing key, and `Madmaxme`, pinned to its account id, its GitHub no-reply address and the one SSH key that account publishes. Without them the bridge refused every one of his pull requests at its first check, `intake: allowlist: GitHub login 'mludwick8' is not allowed`, and a refusal leaves nothing on the forge to look at.

The poll stays off. Switching it on was part of this change until the review round read it: the poll has no record of a head it has already refused, so every pass would re-clone, re-run the model lens and post the same refusal comment again; it runs that lens on every pass, which spends money on the same answers; and one token serves both the reads of untrusted pull-request text and the writes. Those three are the poll's own change, not this one, so the workflow keeps its commented cron and this change is the allowlist, the metadata exemption, the identity fix and the transport's environment.

An imported pull request, one labelled `external`, no longer has to cite a forge issue in its body: its contributor works on GitHub and cannot see the forge's register.

The identity check compared commit addresses as exact strings, so a commit authored `Contributor.Name@example.invalid` was refused against the pinned `contributor.name@example.invalid`. Addresses are not case-sensitive and GitHub does not preserve the case a contributor types, so both sides are folded now. The intake selfcheck carries the case: it fails on the old comparison and passes on this one.
