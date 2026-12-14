---
version: 0.1490.0
issue: Refs #2951
cut: none scripts/lane_scope.py
---
A gate lane that already passed on the same inputs is not run again: a pull request's later pushes, the merge queue's candidate and its retries reuse the pass instead of rebuilding.

Each lane now has a fingerprint, a hash of what it reads at HEAD. For lint and test that is the root workspace's paths, the files its Rust names and the scripts its recipes run. For desktop it is the app's derived build inputs. For guardrails it is the whole tree plus the commits since main, because commit style and growth judge the range. Every lane also folds in the gate's own wiring (justfile, pr.yml, candidate.yml, lane_scope.py and the scripts beside it) and rust-toolchain.toml, so a change to CI itself runs everything. The lane's name is folded in too, so lint's pass never stands for test's.

When a lane passes in pr.yml, candidate.yml or postmerge's `warm` job, `scripts/lane_scope.py --record` writes a `pass/<lane>` commit status on the head, with the fingerprint as its description. Before a lane runs, its scope step reads the statuses of the 40 nearest commits: HEAD's ancestors, which are the PR's earlier heads or, on the candidate, every member PR's head, and main's recent commits. If one carries a `pass/<lane>` success with the same fingerprint, the lane skips its toolchain, cache and build, its job still turns the required context green, and a `pass/<lane>` status on the new head says which commit's pass it reused. Only a pass is ever written, so a failure is never reused, and a lane whose inputs changed always runs.

The merge queue's candidate is where this pays most. It used to rerun lint, guardrails and test on every merged result. Now a candidate whose lint, test or desktop inputs equal what a member PR's head already passed, which holds whenever main moved only in paths those lanes do not read, reuses that pass. Postmerge's `warm` job still runs every lane on main without reuse, so a file read that the path sets miss turns main red within one run.

An external PR's gate job gets no token. It cannot read a pass, so it always runs, and it cannot write one for a later run to trust.
