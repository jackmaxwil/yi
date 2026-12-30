set positional-arguments

default: check

fmt:
    cargo fmt --all

fmt-check:
    cargo fmt --all --check

# Opt-in fast local build: nightly Cranelift codegen on the dev profile, into target/dev-fast so the
# stable target/debug stays untouched. CI and the pinned toolchain never run it. Needs
# `rustup component add rustc-codegen-cranelift-preview --toolchain nightly`. sccache wraps rustc when
# it is on PATH. mold links on Linux when installed; mold has no Mach-O support, so macOS keeps ld-prime.
dev-fast *args='-p yi-cli':
    #!/usr/bin/env bash
    set -euo pipefail
    rustup component list --toolchain nightly --installed 2>/dev/null | grep -q rustc-codegen-cranelift \
      || { echo "dev-fast: run: rustup component add rustc-codegen-cranelift-preview --toolchain nightly" >&2; exit 1; }
    ! command -v sccache >/dev/null || export RUSTC_WRAPPER=sccache
    if [ "$(uname -s)" = Linux ] && command -v mold >/dev/null; then
      export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-fuse-ld=mold"
    fi
    CARGO_TARGET_DIR=target/dev-fast CARGO_PROFILE_DEV_CODEGEN_BACKEND=cranelift exec cargo +nightly -Zcodegen-backend build {{args}}

# Off CI, the crates this branch changed; the forge lints the workspace (scripts/local_scope.py).
clippy:
    #!/usr/bin/env bash
    set -euo pipefail
    crates=$({{py}} scripts/local_scope.py crates)
    if [ -z "$crates" ]; then echo "skip clippy (this branch changes no Rust)"; exit 0; fi
    cargo clippy $crates --all-targets -- -D warnings
    # What a changed crate exports can break a crate no picked test builds, so those are built, their tests left to the forge.
    users=$({{py}} scripts/local_scope.py dependents)
    [ -z "$users" ] || cargo clippy $users -- -D warnings

# A second compile of yi-cli and all under it, so it runs on the forge and under GATE_ALL=1. The `cfg(not(feature = "tui"))` arms build in no other lane: six dead items had rotted there unseen.
clippy-no-tui:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -z "${CI:-}${GATE_ALL:-}" ]; then echo "skip clippy-no-tui (the forge's lint lane runs it)"; exit 0; fi
    cargo clippy -p yi-cli --no-default-features -- -D warnings

# nextest when it is on PATH, cargo when it is not, so a fresh clone still
# runs the suite. Many tests set HOME or poke the process's own registries and say
# "nextest runs each test in its own process"; plain `cargo test` threads them into
# one, and 15 of them failed by racing, so the fallback runs one test at a time.
# `cargo test` runs the test binaries one after another
# and five of them are 96 % of the wall clock; nextest pools every test from
# every binary, and .config/nextest.toml's slow-timeout kills a hang in 60s
# instead of letting it hold a runner. nextest cannot run doctests and the workspace
# has none: `cargo test --doc` was 15 rustdoc spawns and 0 tests, 2.5-8 s a run.
# A frame's paint cost on the dist profile: fails past 1.55x the measured baseline.
frame-budget:
    scripts/wt_home.sh cargo nextest run -p yi-tui --cargo-profile dist -E 'test(a_frame_paints_within_the_budget)' -- --ignored

# What a painted scene cost in colour: `just colour-report <frames-dir>` reads paint.json.
colour-report path:
    {{py}} scripts/colour_report.py {{path}}

test:
    #!/usr/bin/env bash
    set -euo pipefail
    [ -n "${GATE_SLOT:-}" ] || exec scripts/gate_slot.py just test
    . scripts/suite_home.sh test
    scripts=$({{py}} scripts/local_scope.py reached scripts/test_tmp_test.py scripts/suite_home_test.py scripts/baseline_test.py)
    for script in $scripts; do
      {{py}} "$script"
    done
    if ! command -v cargo-nextest >/dev/null; then
      scripts/test_tmp.pl cargo test $({{py}} scripts/lane_scope.py --crates test) -- --test-threads=1 --skip linked_tables
    elif [ -n "${CI:-}${GATE_ALL:-}" ]; then
      # A pull request tests the crates it changed and their dependents; main and the candidate test the workspace.
      crates=$({{py}} scripts/lane_scope.py --crates test)
      # CI runners are three or four cores; a dev machine is not, and `local` widens the subprocess group.
      profile=local
      [ -z "${CI:-}" ] || profile=default
      cargo nextest run $crates --profile "$profile" -- --skip linked_tables
    else
      # Here, the tests that reach the change; the whole suite is `just test-all`, and the forge's.
      {{py}} scripts/local_scope.py test
    fi
    # A workspace build unifies proptest's regex-syntax, which links every Unicode table, so the
    # table guards see only what the binary ships when yi-cli's graph resolves the features alone.
    tables=Cargo.toml,Cargo.lock,vendor,crates/cli/Cargo.toml,crates/tui/Cargo.toml,crates/tools/Cargo.toml,crates/tools/tests/tools.rs,crates/tui/tests/highlight.rs,crates/tui/src/highlight.rs
    tables=$({{py}} scripts/local_scope.py reached "$tables")
    if [ -n "$tables" ]; then
      scripts/test_tmp.pl cargo test -p yi-cli -p yi-tui -p yi-tools --test integration linked_tables
    else
      echo "skip linked_tables (a second build of three crates; no dependency or grammar changed)"
    fi

# The whole suite on this machine, whatever the branch changed.
test-all:
    GATE_ALL=1 just test

# No forge runner is a Mac, so this is what runs the Mac's own tests and times startup.
# The whole gate on this machine, whatever the branch changed.
check-all:
    GATE_ALL=1 just check --quiet

# The worktree keeps its build, so it is also what a new worktree starts from (scripts/warm_worktree.py).
# origin/main through the whole gate, in a worktree beside this repository; for a schedule or a person to run.
nightly:
    #!/usr/bin/env bash
    set -euo pipefail
    git fetch -q origin main
    tree="$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")-nightly"
    if [ -d "$tree" ]; then git -C "$tree" checkout -q --detach origin/main; else git worktree add -q --detach "$tree" origin/main; fi
    cd "$tree" && just check-all
py := `scripts/py.sh`
# Installs sccache where a package manager can; scripts/rustc_cached.sh is what uses it.
_sccache := `[ ! -x scripts/sccache_setup.sh ] || scripts/sccache_setup.sh`

# Does a test fail without this branch's change? Runs the nextest filterset on the fork point in a
# throwaway worktree (a cold build in a temp dir, deleted after), then on HEAD, and prints both exits. It reports and never gates.
baseline expr:
    python3 scripts/baseline.py '{{expr}}'

# A local inner loop, never a gate: the generated quick profiles omit tests measured at 5 s or more.
test-quick:
    #!/usr/bin/env bash
    set -euo pipefail
    . scripts/suite_home.sh test-quick
    {{py}} scripts/slow_tests.py --check
    profile=quick
    [ -z "${CI:-}" ] || profile=quick-ci
    cargo nextest run --workspace --profile "$profile"

# Record fresh JUnit timings, then regenerate the checked-in quick filter; this runs every test once.
slow-tests:
    #!/usr/bin/env bash
    set -euo pipefail
    . scripts/suite_home.sh slow-tests
    cargo nextest run --workspace --profile timing
    {{py}} scripts/slow_tests.py target/nextest/timing/timing.xml

# Frees what an edit loop leaves behind in target/: artifacts of superseded units and
# incremental caches beyond the newest each live unit needs. Builds the gate resolutions first, so run it idle.
sweep:
    python3 scripts/sweep_target.py

# The lanes `check` runs, named so CI can run them as separate jobs.
lint: fmt-check clippy clippy-no-tui

# The dev loop: rebuild, then swap the running worker for that build while the daemon and an
# open console stay up; the sessions resume from the ledger. A daemon older than the verb says
# so in its own refusal, which stays on screen.
dev:
    cargo build -p yi-cli
    ./target/debug/yi worker replace --binary ./target/debug/yi --if-running || true
    ./target/debug/yi

build-dist:
    scripts/build_dist.sh

# No build-dist dependency: the aggregator is the one place that knows whether
# startup will run at all, so it owns the LTO build startup reads (D91).
guardrails *flags:
    #!/usr/bin/env bash
    set -euo pipefail
    [ -n "${GATE_SLOT:-}" ] || exec scripts/gate_slot.py just guardrails "$@"
    bash scripts/guardrails/check_guardrails.sh "$@"

# The build-free subset, which is what keeps pre-commit under two seconds.
# Quiet: the fixer reads a hook's every `error` line as a refusal, and a green bot selfcheck's chatter was read as one.
guardrails-fast:
    bash scripts/guardrails/check_guardrails.sh --fast --quiet

# Serial on purpose: beside the dist build, nextest's first exec of 134 fresh test binaries
# queued behind Gatekeeper's per-binary scan, and the gate took 116-302s where serial took 135-151s.
# `--quiet` prints the guardrails lane's own quiet output when green (its skip rows, then its summary line),
# and only the failing lane's own output otherwise, with the same exit code, so an agent reads `$?`.
check *flags:
    #!/usr/bin/env bash
    set -uo pipefail
    [ -n "${GATE_SLOT:-}" ] || exec scripts/gate_slot.py just check "$@"
    case "${1:-}" in
      "") just lint && just guardrails && just test; exit ;;
      --quiet) ;;
      *) echo "check: unknown flag $1 (the one flag is --quiet)"; exit 2 ;;
    esac
    for lane in lint "guardrails --quiet" test; do
      out=$(just $lane 2>&1)
      rc=$?
      if [ "$rc" != 0 ]; then printf '%s\n' "$out"; exit "$rc"; fi
      case $lane in guardrails*) printf '%s\n' "$out" ;; *) printf '%s\n' "$out" | grep -E '^(skip |local_scope:)' || true ;; esac
    done
    echo "check: lint, guardrails and test green"

# --- Local CI: three tiers, run by the hooks in scripts/hooks ----------------

# Every worktree with its branch and dirt, and the stash they all share.
worktrees:
    #!/usr/bin/env bash
    set -euo pipefail
    git worktree list --porcelain | sed -n 's/^worktree //p' | while read -r path; do
      branch=$(git -C "$path" symbolic-ref --quiet --short HEAD || echo "(detached)")
      count=$(git -C "$path" status --porcelain | wc -l | tr -d ' ')
      [ "$count" = 0 ] && state=clean || state="$count dirty"
      printf '%-34s %-12s %s\n' "$branch" "$state" "$path"
    done
    # The stash stack is one stack for every worktree, which is why `git stash
    # pop` here can take a concurrent session's work.
    echo "stash: $(git stash list | wc -l | tr -d ' ') entries, shared by all of the above"

# Point git at the versioned hooks (per-repo, shared by every worktree).
install-hooks:
    git config core.hooksPath scripts/hooks
    @echo "hooks installed: scripts/hooks"

# Tier 1, every commit: source-only checks, no build and no suite. The three share nothing
# but cargo's lock, so they overlap: 6-7s on an unchanged tree became 1.7s.
[parallel]
precommit: rust-fast guardrails-fast

# Incident: clippy here compiled the changed crates on every commit, 148 CPU-seconds the check pays again; format is what a commit needs.
rust-fast:
    #!/usr/bin/env bash
    set -euo pipefail
    if base=$(git merge-base HEAD origin/main) && git diff --quiet "$base" -- crates Cargo.toml Cargo.lock rust-toolchain.toml clippy.toml rustfmt.toml .cargo; then
      echo "skip fmt-check (this branch changes no Rust since ${base:0:10}; the forge's lint lane runs it)"
    else
      just fmt-check
      # The fixer's commit hook, in CI, is the only compile between its edit and the push.
      [ -z "${CI:-}" ] || just clippy
    fi

# Tier 2, every push: the full gate, and nothing the gate itself regenerated.
prepush: (lane "check")

# One lane of the gate, carrying the invariant. `lint`, `guardrails` and
# `test` do not depend on each other, so CI runs them as parallel jobs and
# pays the longest rather than the sum; the invariant has to ride the lane
# rather than the whole gate, or a split run stops asserting it.
lane name:
    #!/usr/bin/env bash
    set -euo pipefail
    # Not "is the tree clean" — a push with unrelated WIP is normal. The
    # invariant is that the gate wrote nothing: the ratchet baselines are
    # generated files, and one left behind fails on the next machine.
    before=$(git status --porcelain)
    just {{name}}
    if [ "$before" != "$(git status --porcelain)" ]; then
      echo "the gate regenerated files — commit them:"
      git status --porcelain
      exit 1
    fi

# The desktop app's gate, a workspace of its own under desktop/ with its own toolchain and lock.
# Skipped, saying why, when the branch changed nothing the app's manifests build from (scripts/lane_scope.py);
# `just desktop always` runs it regardless, which is how the box job proves the fixer's worker can run it (pr_autofix.boxed).
desktop always="":
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -z "{{always}}" ] && [ "$({{py}} scripts/lane_scope.py desktop)" = skip ]; then
      exit 0
    fi
    # What the lane needs of the machine is a script of its own, which the fixer runs too (pr_autofix.unready).
    scripts/lane_needs.sh desktop
    cd desktop && just gate

# Tier 3, every version tag: check the tag against the version of record, then the artifact.
prerelease version:
    #!/usr/bin/env bash
    set -euo pipefail
    declared=$(python3 -c 'import sys; sys.path.insert(0, "scripts"); import forge_tracking; print(forge_tracking.version())')
    if [ "{{version}}" != "$declared" ]; then
      echo "tag {{version}} disagrees with docs/ARCHITECTURE.md $declared"
      exit 1
    fi
    just package "{{version}}"
    echo "prerelease {{version}}: ok"

# Real-binary journeys over the faux model: keyless, offline, and slow enough
# (a process tree or a kernel boot per assertion) to stay out of `just check`,
# where #[ignore] keeps them.
journeys:
    #!/usr/bin/env bash
    set -euo pipefail
    [ -n "${GATE_SLOT:-}" ] || exec scripts/gate_slot.py just journeys
    # Incident: cargo stops at the first failing test binary, so red terminal journeys hid the
    # ignored tests of every binary after them for as long as postmerge stayed red.
    scripts/test_tmp.pl cargo test --workspace --no-fail-fast -- --ignored
    # The true-terminal journey has no cargo home: no test can hand the binary
    # a pty that answers its cursor-position query, so the harness runs here.
    cargo build -p yi-cli
    home="$PWD/target/journeys"
    rm -rf "$home"
    mkdir -p "$home"
    # Incident: a drive run read the developer's own ~/.yi/config.json, so a
    # `keys` entry there decided whether it passed.
    HOME="$home" python3 scripts/tui_pty.py --send-quit --expect '┃' \
      --expect 'faux:' -- tui --model faux/faux-1 --session-dir "$home/sessions" ping

# The rail's avatars and the pane's orb are kitty images: a real console under a pty
# claiming xterm-kitty against a faux daemon must place at least one avatar (ids 8000+)
# per rail row and one orb (ids 7800+) for the chat pane.
console-pty out="target/proof":
    #!/usr/bin/env bash
    set -euo pipefail
    case "{{out}}" in /*|*..*) echo "out must be a relative path in the repo"; exit 1 ;; esac
    out="$PWD/{{out}}"
    rm -rf "$out"
    mkdir -p "$out/home/.yi"
    printf '{"kernel":{"prewarm":false}}' > "$out/home/.yi/config.json"
    cargo build -q -p yi-cli
    sock="$(mktemp -d /tmp/yi-pty.XXXXXX)/d.sock"
    HOME="$out/home" target/debug/yi serve --socket "$sock" --model faux/faux-1 \
      --session-dir "$out/sessions" >"$out/serve.log" 2>&1 &
    pid=$!
    trap 'kill $pid 2>/dev/null || true; rm -rf "$(dirname "$sock")"' EXIT
    for _ in $(seq 1 60); do [ -S "$sock" ] && break; sleep 0.05; done
    HOME="$out/home" python3 scripts/tui_pty.py --term xterm-kitty --seconds 6 \
      --raw "$out/pty.raw" --send-quit -- console --socket "$sock" --cwd "$PWD" >"$out/pty.txt"
    avatars=$(grep -ao $'\x1b_Ga=p,i=80[0-9][0-9],' "$out/pty.raw" | sort -u | wc -l | tr -d ' ')
    orbs=$(grep -ao $'\x1b_Ga=p,i=78[0-9][0-9],' "$out/pty.raw" | sort -u | wc -l | tr -d ' ')
    echo "avatars placed: $avatars   orbs placed: $orbs"
    [ "$avatars" -ge 1 ] && [ "$orbs" -ge 1 ]

# Snap a scene headless and diff two runs into crops an agent reads (scripts/tui_see.py):
# `just tui-see run <scene> --label base`, then `just tui-see diff <run a> <run b>`.
tui-see *args:
    cargo build -q -p yi-cli
    python3 scripts/tui_see.py {{args}}

# The term host `just tui-see run <scene> --host term` plays scenes on: real Ghostty in the
# yi-term image, and a static Linux yi built through zig for it to run.
yi-term: linux-yi
    docker build -t yi-term:dev -t "yi-term:$(shasum -a 256 scripts/yi-term/Dockerfile | cut -c1-12)" scripts/yi-term

# The remote-hosts design's first stage (#2760): a daemon in a Linux container behind sshd, joined
# over an OpenSSH socket forward, printing the transport numbers its §12 judges SSH by.
second-machine: linux-yi
    docker build -q -t yi-second-machine:dev scripts/second-machine
    scripts/test_tmp.pl cargo test -p yi-cli --test integration second_machine -- --ignored --nocapture

# A static Linux yi for this machine's architecture, built through zig, for a container to run.
linux-yi:
    #!/usr/bin/env bash
    set -euo pipefail
    arch=$(uname -m | sed 's/arm64/aarch64/')
    var=$(echo "$arch" | tr 'a-z' 'A-Z')
    export "CARGO_TARGET_${var}_UNKNOWN_LINUX_MUSL_LINKER=$PWD/scripts/zigcc.sh"
    export "CC_${arch}_unknown_linux_musl=$PWD/scripts/zigcc.sh" "AR_${arch}_unknown_linux_musl=$PWD/scripts/zigar.sh"
    export ZIG_TARGET="$arch-linux-musl" RUSTFLAGS="${RUSTFLAGS:-} -C link-self-contained=no"
    cargo build -q -p yi-cli --target "$arch-unknown-linux-musl"

# Tier 4, after a merge: the journeys. The dist-profile suite left this recipe for
# `dist-suite` (#304): a release build of the workspace and its tests that no cache
# warms was seven of the postmerge job's eight minutes, and it gates nothing.
postmerge: journeys

# The suite against the profile that ships, unwind forced, which nothing else
# covers because the shipping profile aborts. Nightly in CI (`dist-suite.yml`).
dist-suite:
    #!/usr/bin/env bash
    set -euo pipefail
    export CARGO_PROFILE_DIST_PANIC=unwind
    # Incident: plain threaded `cargo test` failed this lane every night with the same 8-15
    # tests, each racing another through HOME; the suite's runner is one process per test.
    if command -v cargo-nextest >/dev/null; then
      cargo nextest run --workspace --cargo-profile dist
    else
      scripts/test_tmp.pl cargo test --workspace --profile dist -- --test-threads=1
    fi

# Tier 4 sibling: the task-eval runner over its fixtures, faux only. Offline and
# keyless, but it wants a built binary, so it stays out of `just check`.
postmerge-evals:
    cargo build -p yi-cli
    python3 evals/run.py --dry --binary target/debug/yi --model faux/faux-1
    python3 evals/surface.py --dry --binary target/debug/yi --model faux/faux-1
    python3 evals/judge_replay.py all --dry --model faux/faux-1

# Prefill the PR narrative's counted sections from the diff against main.
pr-body:
    python3 scripts/pr_body.py

intake *args:
    python3 scripts/intake/bridge.py {{args}}

# Finishing a branch, as verbs that check first (the yi-forge skill is the procedure):
# ratchet the baselines alone, commit with a judged subject, push through the lane,
# open the PR with the title job's own judge, read the gate, merge with the reason.
ratchet *args:
    python3 scripts/forge_pr.py ratchet "$@"

# One owner-started refine round (evals/refine/round.py). `propose` asks yi in a container that
# sees only development-task data for up to three variants; `round` walks variants, given patches
# and the /learn queue through S0, the gate, screen, validate and transfer under --usd.
refine verb base binary *args:
    python3 evals/refine/round.py {{verb}} --base {{base}} --binary {{binary}} {{ if verb == "propose" { "--out \"$HOME/Development/yi-runs/refine/$(date +%Y%m%d-%H%M%S)\"" } else { "" } }} {{args}}

# Re-render every `yi:schema` block in the prompts and skills from the live tool schemas.
schema-blocks:
    YI_BLESS=1 cargo test -q -p yi-runtime --test integration prompt_drift::every_schema_block

# One ADR from its decision-log row, plus the index line.
adr number:
    python3 scripts/adr.py {{number}}

commit subject *args:
    python3 scripts/forge_pr.py commit "$@"

linux-clippy:
    python3 scripts/forge_pr.py linux-clippy
push:
    scripts/gate_slot.py python3 scripts/forge_pr.py push

pr *args:
    python3 scripts/forge_pr.py pr "$@"

# The whole landing: merge main where it conflicts (baselines merge themselves), re-ratchet, open; the draft
# merges after its review rounds.
land title *args:
    python3 scripts/forge_pr.py land "$@"

# Upload an already-built, signed release to Forgejo (release-scoped token).
publish version:
    #!/usr/bin/env bash
    set -euo pipefail
    : "${FORGEJO_URL:?set FORGEJO_URL (e.g. https://code.example.org)}"
    : "${FORGEJO_REPO:?set FORGEJO_REPO (e.g. jack/yi)}"
    : "${FORGEJO_TOKEN:?set FORGEJO_TOKEN (a release-scoped token)}"
    api="$FORGEJO_URL/api/v1/repos/$FORGEJO_REPO/releases"
    auth="$(mktemp)"
    trap 'rm -f "$auth"' EXIT
    printf 'Authorization: token %s\n' "$FORGEJO_TOKEN" > "$auth"
    # Yi Desktop's archive is optional: a night whose desktop build failed publishes without it.
    shopt -s nullglob
    assets=(target/package/yi-{{version}}-*.tar.gz* target/package/yi-desktop-{{version}}-*.tar.gz* target/package/yi-host-{{version}}-*)
    [ "${#assets[@]}" -gt 0 ] || { echo "nothing built for {{version}} -- run: just prerelease {{version}}"; exit 1; }
    for archive in target/package/yi-{{version}}-*.tar.gz target/package/yi-desktop-{{version}}-*.tar.gz; do
      [ -e "$archive.sig" ] || { echo "$archive has no .sig; run: just prerelease {{version}}"; exit 1; }
    done
    # scripts/install.sh finds the latest archive for its machine, and its digest, in this one file.
    { echo "# yi {{version}} forge build of commit $(git rev-parse HEAD)"; cat target/package/yi{,-desktop}-{{version}}-*.tar.gz.sha256 target/package/yi-host-{{version}}-*.sha256; } \
      > target/package/SHA256SUMS
    assets+=(target/package/SHA256SUMS docs/known-fixes.json)
    # A draft until every asset is up: a run that dies leaves nothing yi update reads, and the
    # next run deletes that draft and starts again.
    existing=$(curl -fsS -H @"$auth" "$api?limit=50" | python3 -c '
    import json, sys
    for r in json.load(sys.stdin):
        if r["tag_name"] == sys.argv[1]:
            print(r["id"], "draft" if r["draft"] else "live")' 'v{{version}}')
    case "$existing" in
      *live) echo "v{{version}} is already released"; exit 0 ;;
      *draft) curl -fsS -X DELETE -H @"$auth" "$api/${existing%% *}"; echo "deleted the unfinished draft of v{{version}}" ;;
    esac
    body=$(printf '{"tag_name":"v%s","name":"v%s","target_commitish":"%s","draft":true}' '{{version}}' '{{version}}' "$(git rev-parse HEAD)")
    # python3, not sed: the response carries several "id" keys -- the author's
    # among them -- and a greedy match takes the last one rather than the
    # release's. python3 is already a hard requirement for the guardrails.
    id=$(curl -fsS -X POST "$api" -H @"$auth" -H 'Content-Type: application/json' -d "$body" \
      | python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])')
    for asset in "${assets[@]}"; do
      curl -fsS -X POST "$api/$id/assets?name=$(basename "$asset")" -H @"$auth" \
        -F "attachment=@$asset" > /dev/null
      echo "uploaded $(basename "$asset")"
    done
    curl -fsS -X PATCH "$api/$id" -H @"$auth" -H 'Content-Type: application/json' -d '{"draft":false}' > /dev/null
    echo "released v{{version}}"

# One release tarball for the host, signed, then the smoke test on it.
package version target=`rustc -vV | sed -n 's|host: ||p'`:
    scripts/build_dist.sh --target {{target}}
    scripts/package.sh {{version}} {{target}}
    scripts/smoke.sh target/package/yi-{{version}}-{{target}}.tar.gz

# Cross-build + package a musl target via zig (no musl-gcc/cross needed).
# Fails closed by name when the rustup target or zig is missing (O1): a
# missing toolchain must never be reported as a packaged artifact. Cannot
# smoke-test the result -- the cross binary does not run on this host -- so
# that step is named skipped rather than silently omitted; the container's
# `yi --version` preflight (evals/README) is the real smoke.
package-musl version target='x86_64-unknown-linux-musl':
    #!/usr/bin/env bash
    set -euo pipefail
    target='{{target}}'
    rustup target list --installed | grep -qx "$target" || {
      echo "package-musl: rustup target '$target' not installed -- run: rustup target add $target"
      exit 1
    }
    # Off a Mac, build_dist.sh links through cargo-zigbuild, which finds its own zig; the release
    # runner has only python-zig. The shims below are the Mac's linker.
    if [ "$(uname -s)" = Darwin ]; then
      command -v zig >/dev/null || {
        echo "package-musl: zig not found -- install zig, or use musl-cross gcc / cargo-zigbuild instead"
        exit 1
      }
      cargo_var=CARGO_TARGET_$(echo "$target" | tr 'a-z-' 'A-Z_')_LINKER
      cc_var=CC_$(echo "$target" | tr '-' '_')
      ar_var=AR_$(echo "$target" | tr '-' '_')
      export "$cargo_var=$(pwd)/scripts/zigcc.sh"
      export "$cc_var=$(pwd)/scripts/zigcc.sh"
      export "$ar_var=$(pwd)/scripts/zigar.sh"
      export ZIG_TARGET="${target%-unknown*}-${target##*-unknown-}"
      # Incident: rustc's self-contained musl crt (rcrt1.o) and zig's crt1.o both
      # define _start_c; zig supplies the crt, so rustc must not.
      export RUSTFLAGS="${RUSTFLAGS:-} -C link-self-contained=no"
    fi
    scripts/build_dist.sh --target "$target"
    python3 scripts/check_elf.py "target/$target/dist/yi" "$target"
    scripts/package.sh {{version}} "$target"
    echo "package-musl: smoke.sh NOT run on this host (cross binary can't execute on darwin);"
    echo "package-musl: the container's 'yi --version' preflight (evals/README) is the real smoke."

# The har* skills are a copy; their canonical source is another checkout. Copy it in and move the
# lock in one breath, so check_skills_sync can tell a sync from a hand-edit (030-style).
sync-skills SRC:
    #!/usr/bin/env bash
    set -euo pipefail
    for f in har har-api har-async har-concurrent har-hot-path har-io har-layout har-supply har-target har-threat har-unsafe har-verify; do
        test -f "{{SRC}}/$f/SKILL.md" || { echo "sync-skills: no $f/SKILL.md under {{SRC}}"; exit 1; }
        cp "{{SRC}}/$f/SKILL.md" ".ruler/skills/$f/SKILL.md"
    done
    python3 scripts/guardrails/check_skills_sync.py --update

# Catalog skills (§7.8) install into the global root (`dest`), which the gate points at a temp dir.
# The fragments an extension attaches are compiled in.
install-skills dest="$HOME/.yi/skills":
    mkdir -p "{{dest}}"
    cp -R .ruler/skills/. "{{dest}}/"
    rm -rf "{{dest}}/yi"
    cp -R skills/yi "{{dest}}/yi"
    @for stale in caveman/caveman ponytail/ponytail superpowers diagram-design; do [ -d "{{dest}}/$stale" ] && echo "stale bundle, remove by hand: {{dest}}/$stale" || true; done
