#!/usr/bin/env bash
# Every signed release archive this host can build, through `just package` where the host can run
# it: the Mac one on a Mac; on x86_64 Linux the static x86_64 Linux one (zig-linked, smoked and
# ELF-checked), the Mac one, then the static arm64 Linux one through `just package-musl`; the
# last two are cross-linked through zig and packaged unrun, since this host can run neither.
#
#   scripts/release_build.sh <version>
set -euo pipefail
cd "$(dirname "$0")/.."
version="${1:?usage: release_build.sh <version>}"
mac=aarch64-apple-darwin
linux=x86_64-unknown-linux-musl
arm=aarch64-unknown-linux-musl
if [ "$(uname -s)" = Darwin ]; then
  just package "$version" "$mac"
  exit 0
fi
: "${SDKROOT:?set SDKROOT to a macOS SDK; zig links the Mac binary against it}"
just package "$version" "$linux"
python3 scripts/check_elf.py "target/$linux/dist/yi" "$linux"
scripts/build_dist.sh --target "$mac"
scripts/package.sh "$version" "$mac"
# Invariant: the newest target ships last and alone; its failure must not hold back the archives
# that shipped before it, and a half-made archive with no signature would fail `just publish`.
just package-musl "$version" "$arm" || {
  rm -f "target/package/yi-$version-$arm".tar.gz*
  echo "release_build: the $arm archive failed to build; publishing without it" >&2
}
