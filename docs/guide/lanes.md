# Lanes and copy-on-write forks

## Lanes

A lane is a git worktree that Yi lends to one session, so the session edits a checkout of its own
and your working directory is never touched. Open two sessions in one repository and each gets its
own lane and branch.

```bash
yi lanes                  # the repository's lanes: idle, held, or left over from a session
yi lanes reap 2           # wipe lane 2 and say how many paths that dropped
```

```text
~/.yi/lanes/<repo hash>/
    1/   ← session A, branch yi/a1b2
    2/   ← session B, branch yi/c3d4
    3/   ← idle, waiting
```

- **Claim.** Starting a session in a git repository takes a free lane, resets it to `origin/main`
  (else `main`, else `HEAD`) and checks out a branch `yi/<session>`. A branch that already holds
  commits is checked out as it stands, never reset.
- **Busy or free.** A lane is held while a process holds its lock file. A lane with uncommitted
  changes is never free, even when its session is gone; resuming a session gives it its own lane back.
- **Hand back.** `/discard` cleans the lane and deletes its branch. Otherwise the lane is
  released, and one with changes keeps its branch and waits for its session.
- **Land.** `/land <title>` merges `origin/main` into the branch, pushes, opens a pull request,
  and checks it every minute for up to two hours. It uses `gh` for a GitHub origin and `fgj` for a
  Forgejo one.
- **Opt out.** `--here` works in your own checkout. `lanes.enabled: false` turns lanes off, and a
  directory outside a repository has none.

Lanes are for root sessions. A subagent started with `isolation="worktree"` gets a copy of its
own, described next, and hands its work back through `rlm.merge_worktree` (optionally with a
`check` command that must pass) or `rlm.discard_worktree`. Design: [YI_DESIGN.md §14](../YI_DESIGN.md).

### Copy-on-write forks

A worktree subagent starts from a copy of your repository under `~/.yi/forks`. On a Mac the copy
is free: Yi asks APFS for a clone of each file, and a clone shares the original's disk blocks
until one side writes. Only the blocks a write touches are copied, so a fork of a large repository
takes about no extra disk and a moment of time, and the child's edits never reach your files.

```text
your checkout      fork under ~/.yi/forks
 src/parser.rs ──┐
                 ├── one set of blocks on disk      (clone: no bytes copied)
 src/parser.rs ◀─┘
        child edits parser.rs ──▶ the child gets its own copy of the changed blocks
        everything it did not touch stays shared
```

- **What the child has.** The tracked files at your `HEAD`. Uncommitted changes are left behind,
  and the child is told how many; pass them in its prompt as `local://` addresses. Ignored files
  such as `.env` are left behind too: `carry=[".env"]` on `rlm.run`, or a `.worktreeinclude` file,
  copies the ones you name.
- **Warm builds.** The child's first command that writes also clones in the cargo build units that
  do not depend on files outside the tree, so it does not start from a cold `target/`, then runs a
  committed `.yi/setup` script if there is one.
- **Elsewhere.** Linux has no clone call. There the fork is a plain git checkout, and cargo
  artifacts are hard-linked rather than cloned.
