---
version: 0.1598.0
issue: Closes #3230
cut: none crates/tools/src/hashline/messages.rs
raise: tests +39, comments +4, crate tools +33
---
A line the model was shown stays an anchor after something other than its own edit changes the file. A formatter, a shell command or another agent moved the file's tag, and the next partial read started that version with only its own window seen, so an edit to any other line was refused as never displayed: 110 of about 245 such refusals cited a line an earlier tag of the file had shown. `SnapshotStore::record` now carries the shown, clipped and program lines of the version before through the diff, with the code an edit's own reply already used. A line whose text changed maps to nothing and is still refused, as is one never shown, and a tag this session never minted is refused as before.
