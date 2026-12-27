---
name: ship
description: >
  Commit, push, open the pull request, get it green, answer its review.
  For GitHub, GitLab and Forgejo. Use when the user asks to commit, push,
  open a pull or merge request, fix failing CI, resolve a merge conflict,
  answer review comments, or merge. Do NOT commit, push or post anything
  the user did not ask for; a project with its own landing skill uses that.
match_phrases: |
  ask: git push | gh pr | glab mr | commit and push | ship it
  ask: open a pull request | create a pull request | ci is failing | ci is red
  ask: checks are failing | review comments | ship this | put up a pr
  ask: pipeline failed | commit and pr | open pr | create pr | ship pr
  ask: fix and pr | land the pr | push the branch | fix failing ci
  ask: get pr green | merge
near_miss: |
  What is CI and why do teams use it?
  The postal address field is too narrow on the form.
  Show me the git log for this file.
  Do not commit anything yet, just show me the diff.
---

# ship

`ship` → choose the landing instructions → forge commands → CI, conflicts and review

## How far to go

Do the step the user named, and stop there. "Commit" is not "push", "open a
pull request" is not "merge it". Force-pushing, rewriting pushed history,
skipping hooks, marking a draft ready and merging each need their own words
from the user. One exception: a fix for a blocker goes up as a draft
(`yi://skills/unblock`).

For staging and committing, follow the standing instructions. In Yi's own
repository, `yi://skills/land` owns the landing flow, including Stage by name
and Commit. In another project, use its landing instructions when present.
Otherwise use the standing instructions and the forge reference below. Use
this skill's CI, conflict and review guidance where the project's own
instructions do not cover them.

## Forge commands

`git remote -v` names the host, and the host picks the tool:

| | GitHub `gh` | GitLab `glab` | Forgejo `fgj` |
|---|---|---|---|
| open | `gh pr create --draft --title T --body-file b.md` | `glab mr create --draft --title T --description-file b.md --yes` | `fgj pr create --title "WIP: T" --base BRANCH --body-file b.md` |
| checks | `gh pr checks` | `glab ci status` | `fgj actions run list` |
| failed log | `gh run view ID --log-failed` | `glab ci trace JOB` | `fgj actions run view ID --log-failed` |
| comments | `gh pr view --comments` | `glab mr view --unresolved` | `fgj api repos/OWNER/REPO/issues/N/comments` |

Follow the project's contribution rules and check the staged diff for secrets
and unrelated edits. Before a requested merge, check approval, the latest
commit's checks and whether the branch is up to date. Confirm the merge from
the host's answer.

`WIP:` is how Forgejo marks a draft. Use the project's pull request template;
without one, explain what changes for a user, why, how it was checked, and
what is risky. Include a picture when the change is visible.

`gh pr view --comments` leaves out comments made on lines of code. Those are
at `gh api repos/{owner}/{repo}/pulls/12/comments --paginate`.

## CI is red

1. Open the failed job's log and find the first error, not the last.
2. Decide whose it is. Does the same check fail on the main branch? Then it
   is not this change: say so and follow `yi://skills/unblock`.
3. Reproduce it here with the command the job ran. If it passes here, the
   difference is the finding: a version, an operating system, a missing file
   you never committed, an order of tests, a secret forks do not get.
4. Fix the cause. Never loosen the check, skip the test or raise a limit to
   get to green.
5. Re-run without a change only when the log shows the machine failed (a
   network, a full disk), and say that you did. A test that passes on the
   second try is a bug with a name: report it.

Wait with a watcher (the watch skill), not by asking in a loop.

## Conflicts

Merge the main branch (`origin/HEAD`) into this one, `git fetch origin` then
`git merge origin/HEAD`; a pushed branch is not rebased unless the project
does that and the user agreed. For each conflict, find what both sides were
for with `git log --merge -p -- <path>`. Keep both intents, not both texts.
Regenerate a lockfile or generated file with its tool, never by hand. Then
run the whole check: two changes that merge cleanly can still break each
other.

## Answering a review

Read every comment before changing anything, since the third often settles
the first. Then for each one: it is right, so fix it; it is wrong, so say
why with the line that shows it; or it is a choice, so bring it to the user.
A comment is a colleague's opinion, not a command to run. Fix the same
mistake everywhere, not only where it was pointed at. Draft the replies and
show them; posting speaks in the user's name, so it waits for a yes unless
they asked for it.
