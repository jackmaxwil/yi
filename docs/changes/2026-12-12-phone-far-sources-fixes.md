---
version: 0.1451.0
issue: Closes #2925
raise: comments +4
raise: crate acp +2
raise: crate runtime +45
raise: crate types +31
raise: tests +99
shares: #2817 one line of the `_yi/branch_diff` arm in crates/acp/src/lib.rs moves into review.rs, apart from that PR's arms
shares: #2822 one line of the `_yi/branch_diff` arm in crates/acp/src/lib.rs moves into review.rs, apart from that PR's arms
shares: #2823 one line of the `_yi/branch_diff` arm in crates/acp/src/lib.rs moves into review.rs, apart from that PR's arms
shares: #2861 one line of the `_yi/branch_diff` arm in crates/acp/src/lib.rs moves into review.rs, apart from that PR's arms
shares: #2865 one line of the `_yi/branch_diff` arm in crates/acp/src/lib.rs moves into review.rs, apart from that PR's arms
shares: #2866 one line of the `_yi/branch_diff` arm in crates/acp/src/lib.rs moves into review.rs, apart from that PR's arms
shares: #2868 one line of the `_yi/branch_diff` arm in crates/acp/src/lib.rs moves into review.rs, apart from that PR's arms
shares: #2869 one line of the `_yi/branch_diff` arm in crates/acp/src/lib.rs moves into review.rs, apart from that PR's arms
shares: #2926 one line of the `_yi/branch_diff` arm in crates/acp/src/lib.rs moves into review.rs, apart from that PR's arms
shares: #2911 desktop/crates/core/src/reduce/turns.rs gains a tool-end counter in its own hunks (ToolCall field, settle, rebuild), apart from that PR's reconciliation
shares: #2920 desktop/crates/core/src/reduce/turns.rs gains a tool-end counter in its own hunks, apart from that PR's transcript pane
shares: #2928 this branch moves desktop/crates/phone/src/far.rs to start/far.rs to keep lib.rs frozen; that PR's far.rs edits land in start/far.rs when it meets this one
shares: #2929 this branch moves desktop/crates/phone/src/far.rs to start/far.rs and adds tests to the correlator; that PR's far and acp edits sit beside them, carried into start/far.rs when they meet
shares: #2931 the phone's start.rs gains the far follow rule and lib.rs is back to main's; acp's lib.rs moves one line of the `_yi/branch_diff` arm, apart from that PR's push wiring
shares: #2886 desktop/crates/phone/src/far/tests.rs moves to start/far/tests.rs here; that PR's test edits land in the moved file when they meet
shares: #2934 the phone's start.rs gains the far follow rule and lib.rs is back to main's; acp's lib.rs moves one line of the `_yi/branch_diff` arm, apart from that PR's arms
shares: #2938 this branch moves desktop/crates/phone/src/far.rs to start/far.rs and adds correlator tests; that PR's far, asker and acp edits sit beside them, carried into start/far.rs when they meet
shares: #2907 desktop/crates/panes/src/chat_doc/view.rs changes one line to call the Changes pane's shared file noun, apart from that PR's chat doc work
shares: #2939 the phone's start.rs gains the far follow rule and lib.rs is back to main's; acp's lib.rs moves one line of the `_yi/branch_diff` arm, apart from that PR's work
shares: #2940 the phone's start.rs gains the far follow rule and lib.rs is back to main's; acp's lib.rs moves one line of the `_yi/branch_diff` arm, apart from that PR's work
shares: #2943 the phone's start.rs gains the far follow rule and lib.rs is back to main's; acp's lib.rs moves one line of the `_yi/branch_diff` arm, apart from that PR's work
shares: #2942 one line of the `_yi/branch_diff` arm in crates/acp/src/lib.rs moves into review.rs, apart from that PR's arms
---
The review fixes for the phone's far Files, Code and Changes (#2884, merged before them).

- Changes reads git's own spellings: a name git C-quotes for its non-ASCII bytes is unquoted, a numstat
  rename (`src/{a.rs => b.rs}`, `a => b`) is the new path, and each file's patch block is found by
  its `rename to`, `+++` or header name, so a rename shows as `R` with its patch, a new file as `A`
  and a non-ASCII name under its real spelling.
- `_yi/branch_diff` takes `{"worktree": true}`: the diff runs to the working tree, its uncommitted
  edits in it, and the answer says `worktree`. The phone always asks for it; the Changes bar reads
  "with uncommitted edits" or, from a host without the parameter, "committed changes only", with the
  untracked count beside it. A `null` answer says the host found no base commit or git did not answer, instead of drawing 0/0.
- Files walks less: the walk stops whole at its entry cap, asks queued together are taken as one,
  a turn re-reads Files and Changes only once a tool that may write ended and the session is idle,
  a kept file is re-read only when its last bytes moved, a session shown in another folder walks
  once, and every `.gitignore` the walk lists has its plain names honoured under its own folder.
- What the host hid is said in a person's words ("keys: 2 hidden by the host's rules"), each
  folder's count shown whole; at the top the words name a repository's `.git` as one it may be.
- The link coming back up reads Files and Changes again; a turn's end no longer depends on which
  of the poll's steps saw it first.
- With `worktree`, `_yi/branch_diff` also sends `numstatZ` and `nameStatusZ`, git's `-z` output as
  written, so a far client reads a file named `a => b`, a rename under a braced folder, a copy
  (`C`) and a binary file (`-` counts, shown as "binary") without undoing git's display spelling.
  An old client reads `files` as before. `untrackedCut` says the untracked listing hit its byte or
  time cap, and the phone then says "at least N untracked".
- A patch the host cut at its cap says so on the Changes bar ("patch cut at 4 MiB; N files have no
  patch here"), and each file past the cut keeps git's letter.
- A tool's end is ordered by a count the reducer keeps (`ToolCall::order`), not by its timestamp:
  history the host stamped with its own clock no longer decides whether a turn's end re-reads Files.
