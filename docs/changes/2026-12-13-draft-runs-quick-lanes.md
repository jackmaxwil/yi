---
version: 0.1487.0
issue: Refs #2951
shares: #2986 lane_scope.py, pr.yml and candidate.yml: this branch adds the draft hold before scope() and the hold job, PR_DRAFT and the edited trigger; #2986 the pass reuse after scope() and the scope and record steps
shares: #2989 scripts/lane_scope.py: this branch adds the draft hold before scope() and one line in selfcheck(), #2989 the crate narrowing before CASES and under `__main__`
---
A draft pull request, one whose title starts with `WIP: `, now runs only the lint and guardrails lanes. Test and desktop wait until the title loses `WIP: `. The forge never merges a draft, and every PR opens as one and stays one through its review rounds, so until now every push to a draft paid for the full test and desktop lanes on a head that could not land.

`scripts/lane_scope.py` reads `PR_DRAFT`, which pr.yml sets from the event's `draft` flag, and answers `skip` for test and desktop on a draft. A skipped lane reports success under its context. On a draft, that would claim tests that never ran, and if a later run did not replace it, a draft could leave draft with a green test it never had. So a new `hold` job runs after the gate on a draft and sets `pr / gate (test) (pull_request)` and `pr / gate (desktop) (pull_request)` back to pending, with the description "a draft: runs when the title loses WIP:". The required test context therefore never reads green on a draft.

pr.yml now also listens for `edited`. Taking `WIP: ` off, whether by `just pr ready`, the queue's promotion of a clean draft, or a hand edit, is an edit event, and the new run is not a draft, so every lane runs. The forge's edit event carries no `changes` field, so a body edit reruns the gate too. On a draft that rerun is only the quick lanes. On a ready PR it is the full gate, which the pass-reuse work in #2951 makes near-free for an unchanged head. The paid `live` job never runs on an edit. candidate.yml carries the same `PR_DRAFT` line, because check_workflows.py holds its env equal to pr.yml's. A push has no PR, so the candidate is never held.

The merge queue promotes a clean draft only when its gate is green. With test pending on every draft, that gate could never be green, and no draft would ever be promoted. `pr_queue.facts` therefore leaves the held lanes out of a draft's gate. A draft whose lint, guardrails and title passed reads green, and once it is ready the same pending test reads pending.

Proofs: `lane_scope.py --selfcheck` holds test and desktop when `PR_DRAFT=true`, and holds no lane when it is false or unset. Its own refute empties the held list and must fail. It runs inside its own check, not through REFUTES, so this branch and #2991 no longer add lines at the same place. `pr_queue.py --selfcheck` reads a draft with test and desktop pending as green, and the same PR with no `WIP: ` as pending. It was seen red against the queue without the filter: "'WIP: t' with test and desktop held pending reads gate pending, not green".
