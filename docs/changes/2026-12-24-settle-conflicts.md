---
issue: Closes #3206
growth: +1 the merge screen
raise: comments +56
raise: crate acp +117
raise: crate runtime +1111
raise: crate types +707
raise: tests +1136
cut: crates/runtime/src/environment/merge.rs |                     "The merge stopped on a conflict in {}; {} is left as git left it.", | the project folder is never left half merged now
cut: none crates/runtime/src/environment/merge.rs
cut: none crates/runtime/src/lane/stage.rs
cut: none crates/acp/src/lib.rs
decision: merges resolve in the session's copy, and the project folder is never left half merged: a merge that would clash is refused before anything is written, main is merged in git's object store, each clashing file is settled as a draft, and the session's branch takes the result in one fast-forward | plan section 4.7, approved by the owner 2026-12-23; `git merge` in the project folder left its markers there for a person to find | delete `_yi/settle` and `_yi/bring` with `runtime/src/draft/`, and give the changed-file bar its two-text comparison back
---
When a file changed under words typed into it, or main and a chat changed the same lines, one screen settles it.
