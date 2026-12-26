---
name: ship
description: >
  Commit, push, open the pull request, get it green, answer its review.
  For GitHub, GitLab and Forgejo. Use when the user asks to commit, push,
  open a pull or merge request, fix failing CI, resolve a merge conflict,
  answer review comments, or merge. Do NOT commit, push or post anything
  the user did not ask for; a project with its own landing skill uses that.
trigger: git push, gh pr, glab mr, commit and push, commit this, ship it, open a pull request, create a pull request, merge request, ci is failing, ci is red, checks are failing, merge conflict, review comments
match_phrases: |
  action.publish: ship it | ship this | commit and push | commit this | put up a pr
  observation.ci: ci is red | ci is failing | checks are failing | pipeline failed
  action.answer-review: answer the review comments | reviewer asked
---

# ship

`ship` → what was asked → check → commit by name → push → pull request → read CI → answer review → merge if asked

## How far to go

Do the step the user named, and stop there. "Commit" is not "push", "open a
pull request" is not "merge it". Force-pushing, rewriting pushed history,
skipping hooks, marking a draft ready and merging each need their own words
from the user. One exception: a fix for a blocker goes up as a draft
(`yi://skills/unblock`).

Read the contributing guide and `git log --oneline -15` first: the
project's branch names, message style and sign-off rules win over anything
here. On the main branch, make a branch before committing, unless the
history shows this project commits straight to it.

## Commit

1. Run the project's own check and judge it by its exit code.
2. `git status`, then stage by name: `git add src/a.py tests/test_a.py`.
   Never `git add -A`: it takes files somebody else left in the tree.
3. Read `git diff --cached` as a stranger would. Out go debug prints,
   secrets, generated files, and edits that belong to another change.
4. One commit, one purpose. The subject says what the change does; the body
   says why, when the diff cannot. Pass a message with backticks or `$(` on
   standard input, since the shell would run it inside quotes:

        git commit -F - <<'EOM'
        Stop retrying a refused payment

        A refusal is final, so each retry charged a fee.
        EOM

A hook that fails has found something: fix it, then commit again. It made no
commit, so there is nothing to amend.

## Push and open

`git remote -v` names the host, and the host picks the tool:

| | GitHub `gh` | GitLab `glab` | Forgejo `fgj` |
|---|---|---|---|
| open | `gh pr create --draft --title T --body-file b.md` | `glab mr create --draft --title T --description-file b.md --yes` | `fgj pr create --title "WIP: T" --base BRANCH --body-file b.md` |
| checks | `gh pr checks` | `glab ci status` | `fgj actions run list` |
| failed log | `gh run view ID --log-failed` | `glab ci trace JOB` | `fgj actions run view ID --log-failed` |
| comments | `gh pr view --comments` | `glab mr view --unresolved` | `fgj api repos/OWNER/REPO/issues/N/comments` |

`WIP:` is how Forgejo marks a draft. Push with `git push -u origin HEAD`.
Look for an open pull request on this branch before making one. Use the
project's template; without one, write for somebody who has not seen the
conversation: what changes for a user, why, how you know it works, what is
risky. Paste the real result of the check, and a picture when the change is
visible. A command missing here, or not signed in, is the user's to install:
give them the one line, and the pushed branch's address so they can open it
by hand.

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

## Merge

Only when asked. Check that it is approved, green on its last commit and up
to date, then use the method the project uses. Confirm it from the host's
own answer, not from the command returning.

## Report

The commits, the pull request's link, each check's state, and what still
needs a person. Never say "pushed" without the push's own output.
