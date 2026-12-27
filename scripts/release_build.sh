#!/usr/bin/env bash
# Every signed release archive this host can build, through `just package` where the host can run
# it: the Mac one on a Mac; on x86_64 Linux the static x86_64 Linux one (zig-linked, smoked and
# ELF-checked), the Mac one, then the static arm64 Linux one through `just package-musl`; the
# last two are cross-linked through zig and packaged unrun, since this host can run neither.
# Yi Desktop for Apple silicon follows on either host, through scripts/package_desktop.sh.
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
  scripts/package_desktop.sh "$version" "$mac"
  exit 0
fi
: "${SDKROOT:?set SDKROOT to a macOS SDK; zig links the Mac binary against it}"
# Invariant: each target ships or drops alone. A dropped one leaves no unsigned half for `just publish`,
# and is named in $RELEASE_MISSING so the job can fail after the rest are published.
dropped=0
drop() {
  # package.sh seals the yi-host copy before the smoke test and the ELF check can fail the target.
  rm -f "target/package/$1".tar.gz* "target/package/yi-host-${1#yi-}"*
  dropped=$((dropped + 1))
  echo "release_build: the $1 archive failed to build; publishing without it" >&2
  echo "$1" >> "${RELEASE_MISSING:-/dev/null}"
}
{ just package "$version" "$linux" && python3 scripts/check_elf.py "target/$linux/dist/yi" "$linux"; } || drop "yi-$version-$linux"
{ scripts/build_dist.sh --target "$mac" && scripts/package.sh "$version" "$mac"; } || drop "yi-$version-$mac"
just package-musl "$version" "$arm" || drop "yi-$version-$arm"
# Invariant: a night with no yi archive publishes nothing, since a release holding only the app is one `yi update` cannot read.
[ "$dropped" -lt 3 ]
scripts/package_desktop.sh "$version" "$mac" || drop "yi-desktop-$version-$mac"
