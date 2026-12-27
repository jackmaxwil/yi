---
version: 0.1628.0
decisions: D953
issue: Closes #3258
growth: +192 the retry and the one automatic continue both end in the rebuild path stage three added, so neither has machinery of its own
raise: tests +132, comments +10, crate runtime +70
decision: Yi itself continues a child whose connection dropped after it had worked, again only after another tool call | the right next step never differs, and leaving it to the parent cost a turn or lost the work; every other ending stays the parent's to judge | leave every dropped connection to the parent again
---
A child whose connection dropped carries on by itself.

When the connection to a child's model dropped or timed out, or the provider's server failed, the
child ended and its parent had to notice and act. Now, if the child had made at least one tool
call, it goes on from its own transcript, on what is left of its tokens and time. It can happen
again only after another tool call; a drop with none since ends the child, and its parent is told as
before, so a provider that never answers is given up on.

The parent finds one line about it in its next turn. The line does not start a turn. Yi never does
this after a spent quota, a missing key, a request the provider refused, or a stop.
