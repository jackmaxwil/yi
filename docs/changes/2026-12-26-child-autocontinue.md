---
issue: Closes #3258
growth: +193 the retry and the one automatic continue both end in the rebuild path stage three added, so neither has machinery of its own
raise: tests +113, comments +10, crate runtime +71
decision: Yi itself continues a child whose connection dropped after it had worked, once in 10 minutes | the right next step never differs, and leaving it to the parent cost a turn or lost the work; every other ending stays the parent's to judge | leave every dropped connection to the parent again
---
A child whose connection dropped carries on by itself.

When the connection to a child's model dropped or timed out, or the provider's server failed, the
child ended and its parent had to notice and act. Now, if the child had made at least one tool
call, it goes on from its own transcript, on what is left of its tokens and time. This happens once in ten
minutes; a second drop ends it, and its parent is told as before.

The parent finds one line about it in its next turn. The line does not start a turn. Yi never does
this after a spent quota, a missing key, a request the provider refused, a provider that stayed
silent for the whole read deadline, or a stop.
