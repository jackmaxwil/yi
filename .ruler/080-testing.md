# Testing doctrine

Before you write or change a test, read `.ruler/skills/yi-refute/SKILL.md`: the whole rule, with
the incident behind each line. What always holds:

- A test defends one observable contract; name the failure a consumer would see, or do not write it.
- Fixtures come from real producers in the production shape, never from Yi's own output, a user's
  file or a benchmark's answer key. A renderer or parser test has one life-sized recorded case and
  one degenerate case. Never assert on source text.
- Run a new test against the unfixed code and write that failure in the PR's `## Seen red`.
  Prove a new gate by disabling the gate, not the test.
- A limit is tested at the limit and one past it; a hinted remedy by running it; kept state with N
  threads on one new input and with changed content under an old timestamp; a confident transform
  against a second source.
- Tests return `Result`, never unwrap. A test names the module it defends, or `just test` skips it.
  A fake home never sits under `/home`.
- A test red in the suite and green alone is a race, not your diff: read that run's evidence first.
  Wait on state, never on a duration.
- T0 and T1 ride `just check`. A slow T2 journey is `#[ignore]`d with a `tier-2 journey` reason and
  runs in `just journeys`. T3 spends money: owner-run, never in a gate.
- A new or edited feature-ledger row adds its `feature | `test`` line to docs/ledger-journeys.txt.
