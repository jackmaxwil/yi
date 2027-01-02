---
name: bash
description: >
  How a shell command is priced before it runs, how to carry work past one
  call, how to mine a cut output without rerunning it, and what to do after
  each refusal, timeout or failing exit a bash result can carry. Use before
  a build, a test suite, a server or anything that may outlive its call, and
  when a bash result ends in a `next:` or `[…]` row. Do NOT use to read,
  search or change files: read, grep, edit and write do that, and the
  kernel (the ipython skill) holds anything with state.
covers: tool:bash
match_phrases: |
  ask: run this command | run shell command | run in background
  ask: background job | command timed out | command timeout | bash timeout
  ask: command was refused | exit code | long running command
  ask: start dev server | start the server | output was cut | kill the process
  ask: job still running | shell script | bash call failed
near_miss: |
  Give me the command to run it myself.
  Who is in command of the project?
  The output of this function is wrong.
  What is the background colour of the pane?
---

# bash

`bash` → price the command → split reads from execs → background the long run → mine the cut → recover by notice

## What a call costs

Two separate judgments read every command before it runs.

The bash tool sorts it into a read or an exec. A read is a command whose
every segment (split on `|`, `;`, `&&`, newlines) is an inspection verb
(`ls`, `cat`, `grep`, `rg`, `find`, the reporting half of git, a ripwire
query) with no `>` redirect (`2>/dev/null` excepted), backtick or `$(`.
Reads run beside the other reads in the same message; an exec runs alone,
in transcript order.

The permission check decides whether it runs, and how. In auto mode no call
asks: where a sandbox exists a command runs contained, with any public host
in reach. One that must leave whole (git's network, a global install, a
credential store) runs outside it and its result says so; a compound mixing
that with other work is refused, so split it. In ask mode every command asks,
and so does an unlisted host. A session with
a wall or a write scope runs every command inside the sandbox, whatever a
rule or an approval says; one needing a credential store is refused.

In ask mode, "always" on a refusal that names no path passes that exact command outside for the session. A
container child's commands have its image's network.

So keep inspection pure and separate from work:

- `ls src/x` and `git log -- src/x` are reads; `cd src/x && ls`
  and `git -C src/x log` are execs, since `cd` and `-C` are not
  inspection verbs.
- A pipe into `sort`, `uniq`, `awk`, `jq`, `sed` or `xargs` makes the whole
  call an exec. `sed -n 10,40p f` is an exec where `read` with a range is not.
- A plain view of exactly one file (`cat`, `head`, `tail`, `sed`, `grep`,
  `rg`, no pipe or redirect) comes back under a `[path#TAG]` header, but only
  `read` numbers the lines an edit anchors on. Converters (`pdftotext`,
  `pandoc`, `textutil`, `soffice`) earn a pointer back to `read`, which does
  that conversion itself.

## Work longer than one call

Size the call before the first run, not after a timeout: a cold build or a
whole suite gets `timeout_secs` near 600 and a `wait` of 30-60, so it turns
into a job and the turn is yours for reads in the meantime. Every timeout
spends its whole limit and returns the output captured so far, so read it
before rerunning anything.

A job's result reaches you on its own only if it exits while your turn is still running. Before you
end the turn, collect it: `job=N` and `wait` with no command returns when it exits or `wait` passes.

Past 600 s, or for anything meant to keep running (a dev server, a multi-hour
job), detach it and arm a durable watcher (the `watch` skill) or read its log in later calls:

```
nohup ./serve --port 8123 > serve.log 2>&1 & echo $!
```

A command still running in a call, or as a job, ends with Yi however Yi is stopped: a signal, a
closed terminal, or a program that stopped reading `yi rpc`.

Bind it to 127.0.0.1 explicitly: the sandbox lets a wildcard listener face
the LAN. Keep the printed pid to stop it. It outlives the call, Yi's own exit, an upgrade and a
restart, and ends when the user closes or deletes the chat or `yi sessions rm` removes it. Only a
program that leaves its process group (`setsid`, one that daemonizes itself) is never ended for
you. A plain command or job that still runs when Yi is killed is ended by the next Yi.

From the kernel, `rlm.bash` overlaps a long command with Python work instead (the ipython skill).

## A cut output

A cut names `[full output: path]`. Point the `grep` tool's `path` at that
file for the failing lines, or `read` a range of it; never rerun a
five-minute build to see its middle. A log you will query more than once goes into the
kernel: open the path in a cell and filter it there.

## Hand it to the user

Some commands only the user can finish: an interactive program (a TUI, an
editor, a REPL), a login, a password or passphrase prompt, anything that needs
their keychain, their browser session or their hands. Do not script around
them; pass `handoff: true` with the command. Nothing runs: the user's client
opens a shell pane of theirs with `<command>; exit` typed at the prompt, and it
runs on their Enter, outside the sandbox. Write the command they would type,
with no trailing `&` or comment, since `; exit` follows it.

The call ends your turn; say in the reply what the command is for and what to
do in the pane. When that shell exits you are woken with
`<async_result handoff="N">hand-off N ended (exit C): <command>` and the
pane's last 40 lines, secrets redacted, fenced as untrusted output; a longer
pane ends in a `[… 40 of M lines (HANDOFF_TAIL 40); the rest: read("<path>")]`
row, and that file holds every line, redacted. `ended with no exit code` means
the shell was killed or the pane closed: ask before handing it over again.

Refused before anything is sent, saying why: a child session, a walled,
scoped, contained or unattended one, a run that ends once idle, a program's
call, or a client that cannot open a pane. A gate rule that denies the command
as plain bash denies the hand-off too. Then give the user the command in the
reply instead.

## What ends a job

A job ends when its session is closed, and not before: a kernel that restarts or sleeps, or a
changed permission mode, leaves it running, and a session with a job running is not unloaded to free
memory. An `rlm.bash` job is the kernel's: it ends with the kernel, and a stricter mode ends both.

## Recovery, by what the result says

| The result carries | Do |
|---|---|
| `[exit N inside a && chain: …]` | rerun from the failing segment; the ones after it never ran |
| `[timed out after Ns; pass timeout_secs …]` | raise it once and pass `wait`, or narrow the command |
| `[N of the last 4 bash calls hit their time limit; …]` | stop raising limits: shrink the input, sample, or `nohup` it |
| `[refused: … walks …]` | search from the cwd or name the directory; it never ran |
| `next: the sandbox refused writing …` | the code is not at fault; auto mode: write under the working tree or tmp, then retry once. Ask mode: a call that names that path asks, and approval widens that run |
| `next: the sandbox refused this (…)`, naming a program that now needs permission | ask mode: the next call using that program asks. Auto mode: follow the remedy in the result. Never rewrite it to dodge the network |
| `… nobody to answer refuses it` (no one at the keyboard) | report what needed the write or the network; do not retry |
| `[this output shows the sandbox refusing the network … though the command exited 0 …]` | exit 0 is not success here; nothing will ask, so tell the user what needs the network |
| `The user denied this call.` | take another approach; never reissue it |
| `… targets a protected path …; this is denied in every mode.` | no mode or approval passes it; drop that path |
| `Unable to create '…/index.lock': File exists.` after a command of yours was killed | `yi lanes unlock` removes the lock once no git holds it, or names the git that does; never `rm` under `.git` |
| `Denied by the reviewer wall: …` | report the mismatch; the wall is fixed for the run |
| `the command was not started: …` or `the command was ended, as nothing could follow it: …` | the machine has no thread or process left: end jobs you no longer need, then try once more |
| `[command aborted]` | Esc or the deadline stopped it; do not rerun it unasked |

A test that fails with PermissionDenied inside the sandbox is a fact about
where it ran, not about the code: the gate skill lists those tests.
