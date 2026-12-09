#!/bin/sh
# sccache is a dev dependency: one install a machine, by Homebrew where there is one. Prints nothing, so `just` reads an empty value.
command -v sccache >/dev/null 2>&1 && exit 0
[ -z "${CI:-}" ] || exit 0
if command -v brew >/dev/null 2>&1 && HOMEBREW_NO_AUTO_UPDATE=1 brew install --quiet sccache >&2; then
  exit 0
fi
echo "sccache: not installed, so builds here compile every crate themselves (brew install sccache, or cargo install sccache --locked)" >&2
