#!/usr/bin/env bash
# Every signed release archive this host can build, through `just package` where the host can run
# it: the Mac one on a Mac; on x86_64 Linux the static x86_64 Linux one (zig-linked, smoked and
# ELF-checked), then the static arm64 Linux one and the Mac one, cross-linked through zig and
# packaged unrun, since this host can run neither; the arm64 one is ELF-checked.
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
scripts/build_dist.sh --target "$arm"
python3 scripts/check_elf.py "target/$arm/dist/yi" "$arm"
scripts/package.sh "$version" "$arm"
scripts/build_dist.sh --target "$mac"
scripts/package.sh "$version" "$mac"
