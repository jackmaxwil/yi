---
issue: Closes #2839
raise: comments +3
raise: crate acp +2
raise: crate runtime +24
raise: crate types +12
raise: tests +30
shares: #2869 one line of the `_yi/branch_diff` arm moves into review.rs, apart from the far link's arms
shares: #2868 one line of the `_yi/branch_diff` arm moves into review.rs, apart from that PR's arms
shares: #2866 one line of the `_yi/branch_diff` arm moves into review.rs, apart from that PR's arms
shares: #2865 one line of the `_yi/branch_diff` arm moves into review.rs, apart from that PR's arms
shares: #2861 one line of the `_yi/branch_diff` arm moves into review.rs, apart from that PR's arms
shares: #2823 one line of the `_yi/branch_diff` arm moves into review.rs, apart from that PR's arms
shares: #2822 one line of the `_yi/branch_diff` arm moves into review.rs, apart from that PR's arms
shares: #2817 one line of the `_yi/branch_diff` arm moves into review.rs, apart from that PR's arms
---
Joined to a far host, the phone's Files, Code and Changes are the host's: each feed is filled by
asking the host over the wire, and the panes are unchanged.

- `yi-phone::far` holds a source for `FILES` and one for `CHANGES` that answer the asks
  `yd-sources`'s `fs` and `git` answer from disk. Files walks the session's folder with
  `_yi/read`, a level of folders at a time and 32 reads in flight, leaves out what the root
  `.gitignore` names plainly (globs and negations are not read), and stops at `fs`'s own caps;
  a `tree` row says where it stopped and repeats the host's own rows for entries it hid or a
  listing it cut. A file is read in 51,200-byte pages, the host's cut row dropped from each, up to
  `fs`'s 2 MiB. Changes is `_yi/branch_diff`: the committed branch against its base, with the
  host's `git diff --numstat` counts and each file's patch; a revert is refused in words, since a
  far client only reads. OPEN_FILES needs no source: the model fills it from FILES.
- Both are read again when the shown folder moves, when the window shows another session, and
  when the shown session's turn ends. They start only when `Wire::far` names a host; on a link to
  this machine's daemon the phone refuses every feed as before, and the Mac app is untouched.
- The wire client gains `Client::asker`: a source sends a call with a text id and waits on its
  own answer, which the reader hands it before the inbox; a call given up drops a late answer,
  a call the writer could not send is told so, and a lost link fails every call still waiting.
