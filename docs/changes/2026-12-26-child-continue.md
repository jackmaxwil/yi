---
version: 0.1629.0
issue: Closes #3256
growth: +767 one rebuild path for an ended child, its new limits and its recut checkout; the service's private rebuild is deleted into it, and spawn shares its admission and record with it
raise: tests +697, comments +57, crate runtime +767
cut: none python/yi_runtime/src/rlm/__init__.py
cut: none crates/runtime/src/lane/fork.rs
ledger~: kernel + ipython + rlm() subagents | any of them with an answer `schema` checked once and repaired once | any of them with an answer `schema` checked once and repaired once, and every one continued by a follow-up however it ended
---
A follow-up reaches a child however its run ended.

`rlm.send(name, text, followup=True)` used to start a child again only while its session was held
in memory with time and tokens left. A child that ran out of either, that stopped saving, that was
deleted, or that was running when Yi was closed was gone: its parent briefed a new child, which
read everything again. Now the child is built again from its own transcript, with the role, tools,
walls and model it was given, and the message is its next turn. After a restart nothing starts by
itself; the parent's follow-up does it.

`tokens=` and `deadline_s=` on that call give the child new limits out of the parent's own. The
line a parent reads when a child runs out names the call.

A child with its own worktree gets it back, cut from the repository as it is now. Work the
repository does not have yet is in it as uncommitted changes, and where that work conflicts the
files carry git's conflict markers and the child is told which. Its earlier work is also kept
whole on a ref, so a conflict in a binary file or a crash half way loses none of it. A child
that switched branch or detached its head has its own branch moved to its work first. Where the two
parted, its checkout stays, and the follow-up, the merge or a plan's `done` is refused with the
command that joins them.

A message to a name no child has now also lists the children that ended and can be continued.
