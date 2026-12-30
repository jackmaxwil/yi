#!/usr/bin/env bash
# Aggregator = the gate entrypoint itself (D31; a surveyed aggregator was referenced by
# nothing). Ordered most-legible-failure-first. Prints one debt total at the end.
# `--fast` drops the gates that need a build (dist binary, startup, rustdoc, the two
# cargo tools) so pre-commit stays quick; pre-push runs the whole thing. `--quiet` prints only
# the failing gates' output, the `skip` rows (a skip is announced, never silent) and the summary line.
# Off CI a gate that judges a tool, or that builds, runs when the branch reaches what it reads (scripts/local_scope.py);
# the forge runs them all, and `GATE_ALL=1` does so here.
set -u
cd "$(dirname "$0")/../.."
FAST=0 QUIET=0
for arg in "$@"; do
  case "$arg" in --fast) FAST=1 ;; --quiet) QUIET=1 ;; esac
done
PY=$(scripts/py.sh) || exit 1
FAILED=0
# Every gate reads the tree and none writes it, so they all run at once; `drain` prints each
# one's output in launch order, so the report still reads most-legible-failure-first.
OUT=$(mktemp -d)
trap 'rm -rf "$OUT"' EXIT
# Incident: a selfcheck that reached the real fgj made a live forge call on a Mac and passed, then
# failed on the runner, which has no fgj; no gate here may reach the forge, so fgj refuses.
mkdir "$OUT/bin" && printf '#!/bin/sh\necho "fgj $*" >> "%s/reached"\nexit 97\n' "$OUT" > "$OUT/bin/fgj" && chmod +x "$OUT/bin/fgj"
export PATH="$OUT/bin:$PATH"
# Incident: a selfcheck fetched a PR from the real forge over git, passing on a Mac's credential and failing on the
# runner; no gate reaches a remote over git either, so git takes local paths alone (check_deny.py lifts it for deny's advisory clone).
export GIT_ALLOW_PROTOCOL=file
N=0
run() { N=$((N + 1)); printf '%s\n' "$*" > "$OUT/$N.cmd"; { "$@"; echo $? > "$OUT/$N.rc"; } > "$OUT/$N.out" 2>&1 & }
# A gate that failed without printing a FAIL row is named, with its own output indented under the row: that
# tail is the detail scripts/pr_autofix.py failures() hands the repair turn beside it.
named() {
  printf 'FAIL %s (exit %s, printed no FAIL line)\n' "$3" "$2"
  sed 's/^/  /' "$1"
}
drain() {
  wait
  local i rc
  for i in $(seq 1 "$N"); do
    rc=$(cat "$OUT/$i.rc")
    if [ "$rc" = 0 ]; then
      if [ "$QUIET" = 1 ]; then grep '^skip ' "$OUT/$i.out"; else cat "$OUT/$i.out"; fi
    else
      if grep -q '^FAIL' "$OUT/$i.out"; then
        cat "$OUT/$i.out"
      else
        named "$OUT/$i.out" "$rc" "$(cat "$OUT/$i.cmd")"
      fi
      FAILED=$((FAILED + 1))
    fi
  done
}
# The dist gate runs after drain, on a quiet tree, so it collects like drain's and reports through it.
after() {
  N=$((N + 1))
  printf '%s\n' "$*" > "$OUT/$N.cmd"
  { "$@"; echo $? > "$OUT/$N.rc"; } > "$OUT/$N.out" 2>&1
  local rc
  rc=$(cat "$OUT/$N.rc")
  if [ "$rc" = 0 ]; then
    [ "$QUIET" = 1 ] || cat "$OUT/$N.out"
  elif grep -q '^FAIL' "$OUT/$N.out"; then
    cat "$OUT/$N.out"
  else
    named "$OUT/$N.out" "$rc" "$*"
  fi
  return "$rc"
}
# `tool <key> <command...>`: a gate the branch may leave alone. KEYS is every key below, REACHED those it changed.
# A developer's commit hook reaches none of them: the check that follows judges the tools. The fixer's hook, in CI, is its only check.
SCOPED=0 SKIPPED=0 REACHED=
if [ -n "${CI:-}${GATE_ALL:-}" ]; then
  :
elif [ "$FAST" -eq 1 ]; then
  SCOPED=1
else
  SCOPED=1
  REACHED=$(sed -nE 's/^ *(tool|elif ! reaches) ([^ ;]*).*/\2/p' "$0" | sort -u | xargs "$PY" scripts/local_scope.py reached) || SCOPED=0
fi
reaches() { [ "$SCOPED" -eq 0 ] || grep -qxF -- "$1" <<<"$REACHED"; }
tool() {
  local key=$1
  shift
  if reaches "$key"; then run "$@"; else SKIPPED=$((SKIPPED + 1)); fi
}
public_mirror() { [ -z "${CI:-}" ] && [ ! -d "$1/scripts/mirror" ]; }

# Only this flag proves --quiet keeps a green gate's skip row while dropping the rest of its output.
if [ "${1:-}" = --selfcheck ]; then
  N=3 QUIET=1
  mkdir -p "$OUT/source/scripts/mirror"
  if ! (unset CI; public_mirror "$OUT/public") || public_mirror "$OUT/source" || CI=1 public_mirror "$OUT/public"; then
    echo "FAIL public mirror detection"
    exit 1
  fi
  printf 'skip deny (advisory database unreachable)\nnoise\n' > "$OUT/1.out"; echo 0 > "$OUT/1.rc"
  printf 'only noise\n' > "$OUT/2.out"; echo 0 > "$OUT/2.rc"
  printf 'FAIL x\nwhy\n' > "$OUT/3.out"; echo 1 > "$OUT/3.rc"; echo 'check_x.py' > "$OUT/3.cmd"
  [ "$(drain)" = "$(printf 'skip deny (advisory database unreachable)\nFAIL x\nwhy')" ] || { echo "FAIL quiet drain keeps skip rows and failures only"; exit 1; }
  N=4
  : > "$OUT/4.out"; echo 137 > "$OUT/4.rc"; echo 'check_y.py --selfcheck' > "$OUT/4.cmd"
  [ "$(drain)" = "$(printf 'skip deny (advisory database unreachable)\nFAIL x\nwhy\nFAIL check_y.py --selfcheck (exit 137, printed no FAIL line)')" ] || { echo "FAIL a gate killed before it printed is named"; exit 1; }
  N=1
  printf 'a traceback\nerror: boom\n' > "$OUT/1.out"; echo 1 > "$OUT/1.rc"; echo 'check_z.py' > "$OUT/1.cmd"
  [ "$(drain)" = "$(printf 'FAIL check_z.py (exit 1, printed no FAIL line)\n  a traceback\n  error: boom')" ] || { echo "FAIL a gate with no FAIL row is named and keeps its output under the row"; exit 1; }
  N=0 SCOPED=1 SKIPPED=0 REACHED=scripts/a.py
  tool scripts/a.py true; tool scripts/b.py false; wait
  [ "$N $SKIPPED" = "1 1" ] || { echo "FAIL a gate the branch does not reach ran, or a reached one did not"; exit 1; }
  SCOPED=0
  tool scripts/b.py true; wait
  [ "$N $SKIPPED" = "2 1" ] || { echo "FAIL an unscoped run left a gate out"; exit 1; }
  N=0
  [ "$(after false)" = "FAIL false (exit 1, printed no FAIL line)" ] || { echo "FAIL a gate after drain that printed nothing is named"; exit 1; }
  git ls-remote http://127.0.0.1:9/x 2>&1 | grep -q "transport 'http' not allowed" || { echo "FAIL a gate's git can reach a remote"; exit 1; }
  echo "ok guardrails quiet selfcheck"; exit 0
fi

run "$PY" scripts/guardrails/check_manifests.py
run "$PY" scripts/guardrails/check_boundaries.py
run "$PY" scripts/guardrails/check_filenames.py
run "$PY" scripts/guardrails/check_workflows.py
run "$PY" scripts/guardrails/check_agents_md.py
run "$PY" scripts/guardrails/check_skills_sync.py
tool scripts/guardrails/check_skills_sync.py "$PY" scripts/guardrails/check_skills_sync.py --selfcheck
run "$PY" scripts/guardrails/check_commit_style.py
run "$PY" scripts/guardrails/check_glob_reexport.py
run "$PY" scripts/guardrails/check_orphans.py
run "$PY" scripts/guardrails/check_panic.py
run "$PY" scripts/guardrails/check_host_git.py
tool scripts/mirror bash scripts/mirror/publish_test.sh
run "$PY" scripts/guardrails/check_changes.py
run "$PY" scripts/guardrails/check_intent.py
run "$PY" scripts/guardrails/check_docs_reference.py
run "$PY" scripts/guardrails/check_comments.py
run "$PY" scripts/guardrails/check_file_size.py
run "$PY" scripts/guardrails/check_crate_size.py
run "$PY" scripts/guardrails/check_fn_size.py
run "$PY" scripts/guardrails/check_schemas_lock.py
run "$PY" scripts/guardrails/check_env_surface.py
run "$PY" scripts/guardrails/check_duplication.py
run "$PY" scripts/guardrails/check_test_size.py
run "$PY" scripts/guardrails/check_test_tiers.py
run "$PY" scripts/guardrails/check_test_home.py
tool scripts/guardrails/check_test_home.py "$PY" scripts/guardrails/check_test_home.py --selfcheck
run "$PY" scripts/guardrails/check_ledger_journeys.py
tool scripts/guardrails/check_ledger_journeys.py "$PY" scripts/guardrails/check_ledger_journeys.py --selfcheck
run "$PY" scripts/guardrails/check_blob_size.py
run "$PY" scripts/guardrails/check_public_surface.py
run "$PY" scripts/guardrails/check_deps_budget.py
# Both compile the runtime's tests, so the commit hook leaves them to the check.
if [ "$FAST" -eq 1 ]; then
  run echo "skip request_budget and behavior (--fast: each builds the runtime's tests)"
else
  tool crates,skills,python,Cargo.lock "$PY" scripts/guardrails/check_request_budget.py
  tool crates,Cargo.lock "$PY" scripts/guardrails/check_behavior.py
fi
if [ "$FAST" -eq 1 ]; then
  run "$PY" scripts/guardrails/check_scan.py --changed
  run echo "skip scan gitleaks, zizmor and the scan selfcheck (--fast: run python3 scripts/guardrails/check_scan.py)"
else
  run "$PY" scripts/guardrails/check_scan.py
  tool scripts/guardrails/check_scan.py,scripts/scan "$PY" scripts/guardrails/check_scan.py --selfcheck
fi
run "$PY" scripts/guardrails/check_prompt_examples.py
tool python/yi_runtime env PYTHONPATH=python/yi_runtime/src "$PY" -m unittest discover -q -s python/yi_runtime/tests
# The SDK's event classes are generated from schemas.lock; a lock change that skips the
# generator would ship classes for a wire that no longer exists.
run "$PY" python/yi_sdk/gen_wire.py --check
tool python/yi_sdk,crates/types env PYTHONPATH=python/yi_sdk/src "$PY" -m unittest discover -q -s python/yi_sdk/tests
tool adapters "$PY" -m unittest discover -q -s adapters
tool evals "$PY" evals/selftest.py
# A prompt's rules are text, so a rewording that drops one passes every other gate; the
# scorer's cases are hand-counted, which is where it is proved to judge anything at all (#1862).
tool evals,crates/runtime/src/prompts "$PY" evals/prose.py --gate
tool evals/prose.py "$PY" evals/prose.py --selfcheck
# The mined artifacts carry session text, so §10's planted-fake redaction proof is a
# gate, not a habit: its only executable check is this flag.
tool skills/yi/session-mining/extract.py "$PY" skills/yi/session-mining/extract.py --selfcheck
# The PR narrative's net-src number is what the growth budget is argued against, and
# a path in the wrong bucket misprices it silently; only this flag exercises the split.
tool scripts/pr_body.py "$PY" scripts/pr_body.py --selfcheck
tool scripts/sdk_release.py "$PY" scripts/sdk_release.py --selfcheck
tool scripts/health_page.py "$PY" scripts/health_page.py --selfcheck
tool scripts/test_sign.py "$PY" scripts/test_sign.py
tool scripts/test_fgj_step.py,.forgejo "$PY" scripts/test_fgj_step.py
# A checked-in filter over test names rots silently, so only this flag proves a stale row is
# refused; it lists no workspace, so the fast lane runs it too.
tool scripts/slow_tests.py "$PY" scripts/slow_tests.py --selfcheck
# The snap diff an agent reads is parsed from casts, checked against Yi's own screen dumps.
tool scripts/tui_see.py "$PY" scripts/tui_see.py --selfcheck
# The monkey's seed must replay byte for byte or a failure it reports cannot be reproduced.
tool scripts/tui_monkey.py "$PY" scripts/tui_monkey.py --selfcheck
# The frame audit is only evidence if each of its checks can fail; only this flag trips them.
tool scripts/tui_pty.py "$PY" scripts/tui_pty.py --selfcheck
# A gate lane a PR skips is skipped on a derivation; each of its rules is disabled in turn and must be missed.
tool scripts/lane_scope.py,justfile,.forgejo "$PY" scripts/lane_scope.py --selfcheck
tool scripts/local_scope.py "$PY" scripts/local_scope.py --selfcheck
tool scripts/rustc_slot_test.py,scripts/rustc_slot.pl "$PY" scripts/rustc_slot_test.py
tool scripts/warm_worktree.py "$PY" scripts/warm_worktree.py --selfcheck
# Only this flag proves the skip row cannot swallow a real advisory.
tool scripts/guardrails/check_deny.py "$PY" scripts/guardrails/check_deny.py --selfcheck
tool scripts/guardrails/check_guardrails.sh bash "$0" --selfcheck
# The tool-surface lock is equality over hashes, so a comparison that drifted would
# pass every change or refuse every run; only this flag walks the delta cases.
tool scripts/guardrails/check_request_budget.py "$PY" scripts/guardrails/check_request_budget.py --selfcheck
tool scripts/guardrails/check_fn_size.py "$PY" scripts/guardrails/check_fn_size.py --selfcheck
# Which src lines are test code decides the production gates and the test budget alike.
tool scripts/guardrails/check_test_size.py "$PY" scripts/guardrails/check_test_size.py --selfcheck
tool scripts/guardrails/check_file_size.py "$PY" scripts/guardrails/check_file_size.py --selfcheck
# Both read the real tree, which holds no defect of either kind, so only these flags plant one.
tool scripts/guardrails/check_boundaries.py "$PY" scripts/guardrails/check_boundaries.py --selfcheck
tool scripts/guardrails/check_env_surface.py "$PY" scripts/guardrails/check_env_surface.py --selfcheck
# The prose windows scan zero hits today, so only this flag proves a planted copy still fails.
tool scripts/guardrails/check_duplication.py "$PY" scripts/guardrails/check_duplication.py --selfcheck
# The size-report comment is upserted by marker, and a marker that stops matching
# posts a duplicate rather than failing; only this flag exercises the routing.
tool scripts/forgejo_pr_comment.py "$PY" scripts/forgejo_pr_comment.py --selfcheck
tool scripts/guardrails/check_workflows.py "$PY" scripts/guardrails/check_workflows.py --selfcheck
tool scripts/live_report.py "$PY" scripts/live_report.py --selfcheck
tool scripts/live_ledger.py "$PY" scripts/live_ledger.py --selfcheck
tool scripts/merge_baseline.py "$PY" scripts/merge_baseline.py --selfcheck
tool scripts/catalog_drift.py "$PY" scripts/catalog_drift.py --selfcheck
# Milestone dates are written from this script's arithmetic, and a rate that
# divides wrong writes a plausible date nobody can catch by eye; only this flag
# exercises the window, the weighting and the PATCH routing.
tool scripts/forge_tracking.py "$PY" scripts/forge_tracking.py --selfcheck
# Every bot reaches the forge through python/yi_sdk/src/yi_sdk/kit/forge.py; only this flag reruns their selfchecks with each call's
# timeout recorded, so a call with none, or a stand-in a selfcheck no longer intercepts, fails here.
tool python/yi_sdk/src/yi_sdk/kit/forge.py "$PY" python/yi_sdk/src/yi_sdk/kit/forge.py --selfcheck
tool python/yi_sdk/src/yi_sdk/kit/ledger.py "$PY" python/yi_sdk/src/yi_sdk/kit/ledger.py --selfcheck
tool python/yi_sdk/src/yi_sdk/kit/gitrun.py "$PY" python/yi_sdk/src/yi_sdk/kit/gitrun.py --selfcheck
# The PR metadata gate only ever runs in CI (040), so the tree's own check of it
# is this flag: a fake transport walks every branch — each issue defect, each fgj
# fix line, and the exempt path that must ask the forge nothing at all.
tool scripts/guardrails/check_pr_metadata.py "$PY" scripts/guardrails/check_pr_metadata.py --selfcheck
# Change files are the one place a branch records a change; the format and the view-edit
# refusals are rules over text, so only this flag proves each refusal fires.
tool scripts/guardrails/check_changes.py "$PY" scripts/guardrails/check_changes.py --selfcheck
tool scripts/guardrails/check_intent.py "$PY" scripts/guardrails/check_intent.py --selfcheck
tool scripts/guardrails/check_docs_reference.py "$PY" scripts/guardrails/check_docs_reference.py --selfcheck
# The recorder numbers versions and decisions on main, where a wrong order is a renumbering
# nobody can undo; only this flag runs it over real change files in their real landing order.
if [ "$FAST" -eq 1 ]; then
  run echo "skip record selfcheck (--fast: replays two record branches and ten gate runs)"
else
  tool scripts/record_changes.py "$PY" scripts/record_changes.py --selfcheck
fi
# A baseline edit that rides beside code is how growth hid before the ratchets had their own
# commits; the deletion carve-out is a rule over file statuses, so only this flag proves it.
tool scripts/guardrails/check_commit_style.py "$PY" scripts/guardrails/check_commit_style.py --selfcheck
tool scripts/intake/bridge.py "$PY" scripts/intake/bridge.py --selfcheck
# Incident: the journey ran only after merge, so it sat broken on main for weeks and then took a
# broken change no pull-request check could see. It runs here as a root container does: no identity.
mkdir -p "$OUT/bare-home"
tool scripts/intake env -u GIT_AUTHOR_NAME -u GIT_AUTHOR_EMAIL -u GIT_COMMITTER_NAME -u GIT_COMMITTER_EMAIL \
  HOME="$OUT/bare-home" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null \
  GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=user.useConfigOnly GIT_CONFIG_VALUE_0=true "$PY" scripts/intake/journey.py
tool scripts/owners.py "$PY" scripts/owners.py --selfcheck
tool scripts/checkout_guard.py "$PY" scripts/checkout_guard.py --selfcheck
tool scripts/gate_slot.py env -u GATE_SLOT -u CI "$PY" scripts/gate_slot.py --selfcheck
# Incident: FIXER_STOPS=shadow on the forge reached the fixer's commit hook and its selfcheck refused every fix for a day.
# Each round sets every switch the forge can set to one documented value, the last misspells them all (forge.switched).
KIT='import sys; sys.path.insert(0, "python/yi_sdk/src/yi_sdk/kit"); import forge'
# Incident: the fixer's selfcheck alone took 388 s and stretched every pull request's guardrails lane from four minutes to ten.
# A pull request that changes no script, workflow or kit cannot change a bot, so it skips their selfchecks; main and the candidate run them.
# Baselines and proof drives sit under scripts/ but no bot reads them from the tree: 11 of 23 PR runs paid the rounds for a ratchet alone.
# Off CI each bot's key decides, in one round: three rounds of every bot were 49 CPU-minutes a check on the machine all agents share.
BOTS=1 ROUNDS=1
if [ "$SCOPED" -eq 0 ] && [ "$FAST" -eq 0 ]; then ROUNDS=$("$PY" -c "$KIT; print(forge.ROUNDS)"); fi
if [ "$SCOPED" -eq 0 ] && { [ "${GITHUB_EVENT_NAME:-}" = pull_request ] || [ "$FAST" -eq 1 ]; } && base=$(git merge-base HEAD origin/main) \
    && git diff --quiet "$base" -- scripts ':!scripts/guardrails/baselines' ':!scripts/proof' \
      python/yi_sdk/src/yi_sdk/kit .forgejo justfile rust-toolchain.toml; then
  BOTS=0
  run echo "skip the bot programs' selfchecks (this branch changes no script, workflow or kit since ${base:0:10}; main and the candidate run them)"
fi
for ROUND in $([ "$BOTS" -eq 1 ] && seq 0 $((ROUNDS - 1))); do
  SWITCHED=(env $("$PY" -c "$KIT; print(*forge.switched(int(sys.argv[1]), sys.argv[2]))" "$ROUND" "$OUT"))
  tool scripts/pr_queue.py "${SWITCHED[@]}" "$PY" scripts/pr_queue.py --selfcheck
  tool scripts/queue_program.py "${SWITCHED[@]}" "$PY" scripts/queue_program.py --selfcheck
  tool scripts/queue_shadow.py "${SWITCHED[@]}" "$PY" scripts/queue_shadow.py --selfcheck
  tool scripts/review_program.py "${SWITCHED[@]}" "$PY" scripts/review_program.py --selfcheck
  tool scripts/fixer_program.py "${SWITCHED[@]}" "$PY" scripts/fixer_program.py --selfcheck
  # The landing verbs decide from the forge's answers — behind, failed, ready — and a
  # decision read wrong retries a refusal forever; only this flag walks the table.
  tool scripts/forge_pr.py "${SWITCHED[@]}" "$PY" scripts/forge_pr.py --selfcheck
  # A review round is posted from model answers the script cannot trust, so the host's own
  # decisions are the gate: the quote check, the refute tally, the marker's author, the
  # delta range and the fixer's wall; only this flag walks them without a forge or a model.
  tool scripts/pr_review.py "${SWITCHED[@]}" "$PY" scripts/pr_review.py --selfcheck
  # The autofixer pushes to people's branches, so its table, its wall and its marker check are
  # proved here on a scratch merge with a stand-in model, never a forge.
  tool scripts/pr_autofix.py,scripts/pr_autofix_cases.py "${SWITCHED[@]}" "$PY" scripts/pr_autofix.py --selfcheck
  # Every bot comment's spend is read back from its meta line, so the parse and the totals are proved here.
  tool scripts/bot_meter.py "${SWITCHED[@]}" "$PY" scripts/bot_meter.py --selfcheck
done
tool scripts/apple_signature.py "$PY" scripts/apple_signature.py --selfcheck
tool scripts/apple_sign_check.py "$PY" scripts/apple_sign_check.py
# The orphan scans are heuristics over text, so the flag is where they are proved to
# judge anything at all: each scan is disabled in turn and the selfcheck must fail
# for that scan's own reason (D109).
tool scripts/guardrails/check_orphans.py "$PY" scripts/guardrails/check_orphans.py --selfcheck
tool scripts/guardrails/check_host_git.py "$PY" scripts/guardrails/check_host_git.py --selfcheck
# The public surface is what the mirror publishes, modelled on filter-repo's own
# exclusion and substitution; a model that drifts from it passes a leak (D172).
tool scripts/guardrails/check_public_surface.py "$PY" scripts/guardrails/check_public_surface.py --selfcheck
# The GitHub release's scan (scripts/mirror/publish.sh), refuted with each check off.
if public_mirror .; then
  run echo "skip mirror archive scan (public mirror omits scripts/mirror; run full check in unfiltered source checkout)"
else
  tool scripts/mirror/scan.py "$PY" -I scripts/mirror/scan.py --selfcheck
fi
# Prose is not exempt: check_comments.py ratchets the comment volume and prints the count, and
# the design docs set the spelling. Config and the domain-word allowlist live in .codespellrc.
if command -v codespell >/dev/null; then run codespell; else run sh -c 'echo "FAIL codespell (uv tool install codespell)"; exit 1'; fi
# startup is the only reader of target/dist/yi, and the fat-LTO build that writes it is minutes,
# so this is where it is paid for (D91). CI never times startup on a shared runner (D68);
# --fast skips the build and hyperfine. The build runs beside the other gates, then startup
# runs after `drain` on a quiet tree. Skips are announced, never silent (9).
DIST=0
if [ "$FAST" -eq 1 ]; then
  run echo "skip startup (--fast: hyperfine is most of the run)"
elif [ -n "${CI:-}" ]; then
  run echo "skip startup (D68: a shared runner cannot measure a 5 ms budget)"
  run echo "skip build-dist (nothing on a CI host reads target/dist/yi)"
elif ! reaches Cargo.toml,Cargo.lock,rust-toolchain.toml,.cargo,scripts/build_dist.sh,scripts/guardrails/check_startup.py; then
  # Incident: every check paid ten CPU-minutes of fat LTO for a reading that only warns; `just nightly` takes it on main.
  run echo "skip startup and its dist build (no dependency or profile changed; just nightly times it)"
else
  run scripts/build_dist.sh
  DIST=$N
fi
# Growth is priced once per branch, in the change file a landing writes last,
# so asking it of every commit inside that landing only teaches people to ignore
# it; --fast is the pre-commit hook and the full run is the push.
if [ "$FAST" -eq 1 ]; then
  run echo "skip growth (--fast: a branch's growth is priced at the push, not per commit)"
else
  run "$PY" scripts/guardrails/check_growth.py
fi

if [ "$FAST" -eq 0 ]; then
  if [ "$SCOPED" -eq 0 ]; then
    run cargo doc --workspace --no-deps --document-private-items -q
  else
    run echo "skip doc (a second compile of every crate; the forge's guardrails lane builds it)"
  fi

  if command -v cargo-machete >/dev/null; then run cargo machete crates; else run sh -c 'echo "FAIL machete (cargo install cargo-machete)"; exit 1'; fi
  if command -v cargo-deny >/dev/null; then run "$PY" scripts/guardrails/check_deny.py; else run sh -c 'echo "FAIL deny (cargo install cargo-deny)"; exit 1'; fi
else
  run echo "skip doc/machete/deny (--fast)"
fi
[ "$SKIPPED" -eq 0 ] || run echo "skip $SKIPPED gates this branch does not reach (the forge runs them; GATE_ALL=1 runs them here)"
drain

if [ "$DIST" -gt 0 ]; then
  # A stand-in binary, so the startup gate is proved able to flag each entry before it judges.
  [ -n "${CI:-}" ] || after "$PY" scripts/guardrails/check_startup.py --selfcheck || FAILED=$((FAILED + 1))
  if [ "$(cat "$OUT/$DIST.rc")" = 0 ]; then
    [ -n "${CI:-}" ] || after "$PY" scripts/guardrails/check_startup.py || FAILED=$((FAILED + 1))
  else
    # A stale target/dist/yi from an earlier build would pass startup while
    # measuring code nobody wrote, so a failed build fails it instead.
    echo "FAIL dist build (startup has nothing to measure)"
  fi
fi

if [ -s "$OUT/reached" ]; then
  echo "FAIL forge ($(wc -l < "$OUT/reached" | tr -d ' ') call(s): a gate reached the forge, and none may)"
  sort -u "$OUT/reached" | head -5 | sed 's/^/  /'
  FAILED=$((FAILED + 1))
fi
[ "$QUIET" = 1 ] || echo "----"
if [ "$FAILED" -eq 0 ]; then echo "guardrails: all green"; else echo "guardrails: $FAILED failing"; exit 1; fi
