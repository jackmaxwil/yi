#!/bin/sh
# Incident: thirteen worktrees each compiled the same third-party crates cold, 3 to 12 GB apiece; sccache keeps one copy a machine.
# A CI job's disk is thrown away, so there sccache runs only when the runner names a cache that outlives the job.
if ! command -v sccache >/dev/null 2>&1 || { [ -n "${CI:-}" ] && [ -z "${SCCACHE_DIR:-}" ]; }; then
  exec "$@"
fi
# Invariant: the cache is named by the account's real home; HOME is redirected per worktree (suite_home.sh), which would split it.
[ -n "${SCCACHE_DIR:-}" ] || SCCACHE_DIR="$(eval echo "~$(id -un)")/.cache/yi-sccache"
export SCCACHE_DIR
# Incident: a test ran cargo under a TMPDIR it then deleted; the sccache server it spawned kept that TMPDIR and failed every later compile.
mkdir -p "$SCCACHE_DIR/tmp" && TMPDIR="$SCCACHE_DIR/tmp" exec sccache "$@"
