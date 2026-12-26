---
version: 0.1606.0
issue: Closes #3228
shares: #3199 four files, different functions: this branch adds one module line in crates/types/src/lib.rs, edits the recap drive test, and the recap reply in the desktop reducer, so git merges them unaided
shares: #3141 three files, different functions: this branch adds the recap reply builder in crates/acp/src/method.rs, one module line in crates/types/src/lib.rs, and edits the recap drive test, so git merges them unaided
growth: +290 the request builder, reply parser and saved record; weighed sharing the suggester's exchange reader (it reads one exchange and skips the work between) and a JSON reply schema (more code, and a model without one would fail), and replaced the old digest cut and cleaner in place
raise: tests +108, comments +12, crate acp +15, crate console +3, crate runtime +227, crate types +45
cut: none crates/runtime/src/recap.rs
ledger~: console away recap | recap (`_yi/recap`), written by the summarizer over the span since the last user message and appended as a `Recap` cell | recap (`_yi/recap`): a summary and, when one is agreed, the next step, written by the summarizer over the last exchanges and saved in the session as a `recap` record, so every client shows one text for one stretch of work, appended as a cell
---

A recap now says how the work ended. The writer read the first 4,000 characters of the span since
the last user-role message, so a long run's final answer was dropped, and a host notice, which is
user-role too, could stand in for the request. It now reads up to eight exchanges, each typed
request with its last answer, newest first, and the latest steps instead of the earliest. The
summary may run to 500 characters, and a step the user and agent agreed on follows as `Next:`.

Each recap is saved as a `recap` record naming the last message it covers. A second client asking
about the same work gets the saved one, and two asking at once cost one call.

The desktop app asked for a recap and kept the answer as a quiet note, which its chat never draws.
It now shows it.
