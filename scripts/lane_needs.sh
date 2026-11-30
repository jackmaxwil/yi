#!/usr/bin/env bash
# What a gate lane needs of the machine before it can judge code, run from the tree it will judge:
# `lane_needs.sh <lane>`. Installs what is missing where it may; exits non-zero where it may not.
set -euo pipefail
case "${1:-}" in
  lint|guardrails|test) ;;
  desktop)
    # Incident: without xkbcommon the app's test binaries do not link, and with no system font to
    # find, the code view's tests measure nothing: ten failed in a bare Ubuntu 22.04.
    need="libxkbcommon-dev fontconfig fonts-dejavu-core"
    if command -v dpkg >/dev/null && ! dpkg -s $need >/dev/null 2>&1; then
      apt-get update -qq && apt-get install -y -qq --no-install-recommends $need
    fi
    cd desktop ;;
  *) echo "lane_needs: no lane named '${1:-}'; say here what it needs of the machine" >&2; exit 1 ;;
esac
# The rustup proxy installs the directory's pinned toolchain where installs are allowed and refuses where not.
rustc --version
