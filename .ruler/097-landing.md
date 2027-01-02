# Landing

A branch is finished when its pull request is merged on the forge, not when its tests pass here. The
steps are verbs: `just ratchet`, `just commit`, `just push`, `just pr open`, `just pr status`,
`just pr merge`, or `just land`. Before the first of them, read `.ruler/skills/yi-forge/SKILL.md`.

- A baseline moves in its own `Ratchet: …` commit, never beside code: a raised ceiling before the
  code, a shrunk one after.
- `just push` runs in the background with a long timeout, and its exit is read.
- A pull request cites an open issue, and its change file cites the same `#N`.
- A merge refusal is quoted and never retried blind. A head is reviewed once; only a new head or
  a lost lens earns a new round.
- A branch is never rebased after it is pushed.
