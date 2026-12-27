---
version: 0.1491.0
issue: Refs #2951
shares: #2975 the justfile: this branch edits the test recipe, #2975 the publish recipe
shares: #2954 the justfile: this branch edits the test recipe, #2954 the guardrails recipe
shares: #2823 the justfile: this branch edits the test recipe, #2823 the publish recipe
shares: #2943 desktop/justfile: this branch edits the gate recipe, #2943 the ios-check recipe
shares: #2986 scripts/lane_scope.py: this branch merges #2986's pass reuse and folds the test and desktop crate set into its fingerprint
shares: #2990 scripts/lane_scope.py, pr.yml and candidate.yml: this branch adds the crate narrowing, the reuse budget and the 30-minute gate limit, #2990 the draft hold beside scope(), PR_DRAFT and the hold job
shares: #2991 scripts/lane_scope.py: this branch adds the crate narrowing and reuse budget, #2991 narrows desktop_inputs; they merge cleanly
cut: .forgejo/workflows/pr.yml | timeout-minutes: ${{ matrix.lane == 'desktop' && 30 || 20 }} | every gate lane gets 30 minutes; 20 killed finished test runs under load
cut: .forgejo/workflows/candidate.yml | timeout-minutes: ${{ matrix.lane == 'desktop' && 30 || 20 }} | the candidate's gate gives every lane pr.yml's 30 minutes
cut: none .forgejo/workflows/postmerge.yml
cut: scripts/pr_autofix.py | LANE_LIMITS = {"desktop": 1800, "guardrails": 1500} | with LANE_SECS at the gate job's 1,800 s no lane needs more
cut: scripts/pr_autofix.py | DESKTOP_JOB = "    timeout-minutes: ${{ matrix.lane == 'desktop' && 30 || 20 }}\n" | the fixer reads the gate job's limit from the workflows (gate_minutes)
---
A pull request's test lane now tests only the crates it changed and every workspace crate that depends on them, instead of all 17 crates and their 6,123 tests. The desktop lane does the same inside the app's own 7-crate workspace.

`scripts/lane_scope.py --crates <lane>` prints cargo's package arguments, `-p` per crate or `--workspace`. `just test` and the desktop `gate` recipe pass them to `cargo nextest run` and `cargo test`. The crate set comes from `cargo metadata --no-deps`. A changed path under a member's directory picks that member. A path under docs/, scripts/ or another place the Rust does not read picks the members whose Rust names it, such as an `include_str!` or a fixture path. Then every member that depends on a picked one is added, following path dependencies until nothing new is found.

The whole workspace runs when the PR changes the gate's wiring or any workflow file, a script the test recipe runs, or any path outside a member that the root build may read: Cargo.toml, Cargo.lock, rust-toolchain.toml, .cargo/, .config/, python/, vendor/, evals/ or skills/. python/ is the reason that last rule exists: yi-runtime's Rust names it, but yi-kernel's build script reads it through a joined path that no string scan finds. In the desktop workspace, anything the app builds from outside its own members, such as crates/types, desktop/Cargo.toml or desktop/tools, runs every desktop crate. Anything the script cannot read prints `--workspace`.

Main and the merge queue's candidate still test everything. Neither carries a PR base, so both print `--workspace`. postmerge's `warm` job runs the full test lane on every main commit, and the candidate runs it on every merged result before it lands.

This branch carries #2986's pass reuse, and a narrowed run's crate set is part of its test or desktop fingerprint. A pass recorded over `-p yi-tui -p yi-console -p yi-cli` is reused only by a run that would test those same crates. It never stands for a `--workspace` run, and the candidate and main are always `--workspace` runs. So the merged result is still tested whole before it lands. A `--workspace` fingerprint is the same as it was in #2986.

Two calls that reach the network now give up and run the lane instead of waiting. #2986's pass lookup read up to 40 commit statuses at a 20 s timeout each, so a slow forge could hold the scope step for 13 minutes. It now has a 30 s total budget and a 5 s timeout per call, and past either it runs the lane. `check_deny.py` now gives `cargo deny` 300 s. Its advisory-database clone is the one remote the guardrails lane reaches, and it has no timeout of its own. A run that goes past 300 s now reads as an unreachable database: a skip row locally, and a failure that says why under CI. On 2026-12-13, two guardrails runs printed nothing for 19.5 minutes after the git-filter-repo install and then hit the 20-minute job limit. One was #2986's run (task 78328), and the other was #2984's (task 78282), which does not contain #2986. Every guardrails check's output is held until all of them finish, so the hung check never printed anything. The deny fetch is the likeliest cause but not a proven one. If it is the cause, the lane now fails at 300 s and says so, instead of being killed without a word.

Every gate lane's job limit is now 30 minutes, not only the desktop lane's, in pr.yml, candidate.yml and postmerge's `warm` job. Under today's load the 20-minute limit was killing work that had already finished: #2991's test lane passed all 6,206 tests and was then killed at 20 minutes while copying its summary. #2986's test lane on a runner with cold caches was killed at test 4,826 of 6,206. The fixer's selfcheck requires that a fix give each lane at least what the gate job gives it, after #2879's box job lost a lane that the gate had run in 818 s. So `pr_autofix.LANE_SECS` goes from 1,200 to 1,800 s, and the per-lane overrides, desktop at 1,800 and guardrails at 1,500, are no longer needed. That selfcheck now reads the gate job's limit from pr.yml and candidate.yml rather than matching a pinned line.

Examples: a change in yi-tui tests yi-tui, yi-console and yi-cli; one in yi-kernel tests 6 crates; one in yi-types tests all 17. In the app, a yd-ui change tests yd-ui, yd-panes, yi-desktop and yi-phone.

The rules are proven by `lane_scope.py --selfcheck`, which runs in guardrails. A leaf crate tests only itself, yi-types tests every crate, and Cargo.lock, a workflow, a lane script and python/ each test everything. A doc that only yi-oauth's Rust reads picks yi-oauth and its dependents but not yi-types. A pass over `-p yi-cli` must not match a `--workspace` run's fingerprint, and with the crate set left out of the fingerprint that check must fail. Each of the six rules (the whole-run list, ownership, the dependents walk, the shared-path rule, naming, and the not-Rust places) is disabled in turn, and the selfcheck must then fail on that rule's own case.
