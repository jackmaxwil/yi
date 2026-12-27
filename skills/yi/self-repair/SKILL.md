---
name: self-repair
description: >
  Fix a fault in Yi itself, in Yi's own source on this machine: a side
  lane, a test seen red, the fix, a draft pull request. Use when the
  unblock skill sent you here: a refusal, limit, kill or crash from Yi's
  tools that the task does not explain, and your prompt has a Yi source
  line. Do NOT use to loosen a safety check so a refused call goes through.
needs: source
match_phrases: |
  ask: fix yi itself | yi bug | bug in yi | yi is broken | yi crashed
  ask: yi tool crashed | yi refused | yi limit hit | yi killed my command
  ask: fix yi source | patch yi source | yi config cannot load | no free lane
  ask: root cause in yi code | yi tool failed | yi regression | yi hangs
  ask: yi reporting error
near_miss: |
  Fix the bug in my web app.
  How good is Yi as a coding agent?
  Is the web tool broken again?
  Repair the broken link in the README.
---

# self-repair

Yi fault → quote it → cheapest layer → side lane → test red → fix → green → draft pull request → ask to run on it, or block on it

Your prompt's `Yi source:` line names a checkout of Yi's code. No such line:
this skill does not apply; go back to `yi://skills/unblock`, last row.

## 1. Is it Yi?

Quote the line. It is Yi's when Yi's own code produced it (the wall, a time
limit, a kill, a tool's error text) and neither the task nor the project's
code explains it. A wrong command, a missing file or a failing test of the
project's is not Yi's; that is the debug skill.

## 2. Pick the cheapest layer that fixes it

| The cause is in | The fix | Takes effect |
|---|---|---|
| A skill, a rule, a prompt sentence | edit the text | next session |
| Config | `~/.yi/config.json`, with the user's yes | next session |
| The kernel-side Python package | edit, with its unittest | next kernel start |
| Rust | edit, with its test | a build |

## 3. Fix the cause, never the wall

If the change you are about to write edits the code that refused you (the
permission rules, the sandbox, the wall, the egress proxy) so the refused
call goes through, stop. Find what made the call necessary and fix that. A
killed commit left a lock: the fix is in the kill, not in the rule that
protects `.git`.

## 4. Work in a side lane

The task's own tree is not touched.

This project is the Yi source (your `cwd` is that path, or a lane of it):
start one child in its own work tree and give it the quoted line, your
diagnosis and this skill. The source's instruction files load there, so the
child reads its commit rules, gates and test doctrine before it writes.

```python
h = await rlm.run("<the fault, the quote, the diagnosis; follow yi://skills/self-repair from step 5>",
                  name="yi-fix", role="root", isolation="worktree")
```

This project is another repository: a child cannot be rooted outside it.
Make the lane yourself, beside the source, and work in it by absolute path:

```
git -C <source> fetch origin
git -C <source> worktree add <source>-fix-<name> -b fix/<name> origin/main
```

Read that lane's `AGENTS.md` before the first edit; its rules bind the fix.
A write refused there means this session may not touch the source: stop, and
write the queue row the unblock skill describes, with your diagnosis.

## 5. Proof before anything is claimed

- A new test that fails on the unfixed code for the fault's own reason. Run
  it and keep the failing line.
- The fix. The same test green.
- The changed crate's tests green, and the build clean.

The repository's full check runs on its forge, not here.

## 6. Commit and open a draft pull request

In the lane, by the repository's own commit rules. The description names the
blocker, quotes its line, and gives the failing-then-passing test. Open it as
a draft. This is the one thing you put up without being asked. You never mark
it ready and never merge it.

Search open pull requests first: a second session meeting the same fault
waits on the first one's pull request.

## 7. Ask to run on it

Only when the task cannot go on without the fix, the fix is a build, you are
the root session and a person is attending:

```python
r = await rlm.host_request("image.trial", {"lane": "<the lane's path>"})
```

Yi's host checks that the lane is committed and clean, measures the change
against main itself, and asks the user one question. A yes builds that commit
and restarts this project on it once no turn is running: end the turn when
the call returns, and you are woken on the new build. A no, a refusal or a
failed build changes nothing; go on to step 8.

Never asked for a change to the safety code, from a child, or unattended:
those end at the pull request.

## 8. Carry on

Block the original todo `on external` with the pull request in its note, and
work the parts of the task that do not need the fix. On a trial build, say so
in your answer: `/reload project` returns to the installed build, and the
pull request is what makes the fix permanent. Say in your answer what
was blocked, that the cause was Yi, and which pull request fixes it.

If the fault also left something behind (a lock, a half-written file), the
fix does not undo it. Clean that up with the command made for it, or ask.

## Unattended, or as a child

The same steps. Nobody is there to answer, so nothing waits on a person: the
draft pull request and the `on external` block are the whole hand-off.

## Recover

| You see | Do |
|---|---|
| The source path is missing, or is not a git checkout | Treat it as no source: `yi://skills/unblock`, last row. |
| No Rust toolchain, or the build fails before your change | Not your fault to chase here. Write the queue row the unblock skill describes, with the diff as its `patch`. |
| The test passes on the unfixed code | It does not test the fault. Rewrite it until it fails for the fault's reason. |
| The fix needs the safety code changed | Draft pull request only, with the reason in its first line. Never run a build that carries it. |
