---
version: 0.1677.0
decisions: D1012, D1013, D1014, D1015, D1016
issue: #3347
decision: a draft goes only when its file says the same: 30 days idle and the two texts equal, and one whose file is gone is kept | drafts are unsaved work, and a missing file leaves the draft as the only copy | restore the old judge
decision: an unlocked pool slot no session took for 14 days is removed when `main` has its work and git ignores nothing in it but build folders (amends D203) | idle slots are most of the disk Yi uses, and the next claim builds a new one | drop the "lane slots" row
decision: a child's tree or a lane pool whose repository is not there is kept and named by `yi gc`; a child's tree went after 7 days | a renamed repository, an unmounted disk and a second machine all look like a deleted one, and the tree may hold the only copy of the work | remove the tree in `fork_fate`
decision: the retention table gains the stores that had no row, and the daemon asks for the sweep every ten minutes, which the sweep's own stamp makes once an hour (extends D401) | only a session's start swept, so an idle daemon never did, and most stores had no rule at all | drop the call in the daemon's loop, or a row
decision: transcripts and a session's spills never go by age | they have no other copy; `yi gc` says their total size instead | add a row
ledger~: `yi gc` and the retention sweep | hourly from session start behind a stamp | hourly from session start and from the daemon behind a stamp, with a row for every store Yi makes (children's trees, lane slots, a deleted session's folders, tool versions, caches, traces, exports, leftovers of dead processes), each asking first whether the entry is alive; it says and keeps `yi/<id>` branches, trees whose repository is not there, Docker images and the transcripts' total size
ledger+: `yi gc` and the retention sweep | a session deleted in the app and by `yi sessions rm` leaves the same nothing: children, kernel, board and spills, mail, telemetry, and clocks with the channel marks they held
cut: none crates/cli/src/sessions.rs
---
**Yi removes what nothing uses any more, and asks first whether it is alive.** The hourly sweep knew
a few stores; lanes, children's side files, a deleted session's folders, old tool versions, language
server caches, traces, exports and half-made installs stayed for good. Each now has a rule, and each
rule looks at a lock, a process or a transcript before it looks at the age. What cannot be read is
kept, a lane with a file git ignores (`.env`, a local database) is kept unless a build makes it, and what could not be removed is named with its reason in `yi gc`.

**Deleting a session is one function.** The app's Delete left the kernel, the board with its saved
output, the mail, the clocks and the daemon's own row. Now it and `yi sessions rm` do the same work,
and a channel the session listened to no longer holds its messages for a reader that is gone. A
board a running Yi still writes is kept, and the sweep takes it later.

**An idle daemon sweeps.** Only the start of a session did.

**Logs and locks stop piling up.** The worker's log and the secret log start over at 16 MB, with one
older file kept. A checkpoint lock no git of any running Yi holds is cleared, and a checkpoint that
fails is told once, since undo cannot bring that turn's files back. The list of sealed git files
drops dead entries before it refuses. An edit clears the temp file a killed edit left in the same folder.

**`yi gc` also says what it keeps**: each `yi/<id>` branch with what only it holds, each lane pool and
child's tree whose repository is not where it was, the Docker images where children run in
containers, and the total size of the transcripts.

Developer machines: a test run now clears the temp folders of runs that were killed.
