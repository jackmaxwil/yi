# Tracking

The forge is the only register of planned work (D106), and an issue number is the identity of the
work. A pull request says `Closes #N` when its merge finishes the work and `Refs #N` when it is one
part. Nobody closes an issue by hand or types a milestone's due date. An issue carries exactly one
`size:` label, at least one `area:` label and a milestone, and at most one `priority:` label.

Nothing in the tree is a TODO list: no roadmap, no open-work heading. A `// TODO(#41)` beside code
names its issue; one that names nothing is not allowed. Offline, `just check` is green with the
register unreachable. Before filing or sorting work, read `.ruler/skills/yi-track/SKILL.md`.
