#!/usr/bin/env bash
# Yi Desktop's release archive: the app built for <target> (linked through zig against SDKROOT off
# a Mac), laid out by desktop/tools/package/package.py, signed by scripts/apple_sign.sh, and
# packed as a gzipped tar holding `Yi Desktop.app`, with its sha256 and ssh signature beside it.
# A tar, not a dmg: nothing off a Mac makes a dmg, and `yi update` unpacks a tar it has verified
# beside the installed app and swaps it in by two renames.
#
#   scripts/package_desktop.sh <version> <target>
set -euo pipefail
cd "$(dirname "$0")/.."
version="${1:?usage: package_desktop.sh <version> <target>}"
target="${2:?usage: package_desktop.sh <version> <target>}"
name="yi-desktop-${version}-${target}"
app="desktop/target/package/Yi Desktop.app"

binary="desktop/target/$target/dist/yi-desktop"
zig_once="$PWD/scripts/zig_once.py"
# Incident: a Mac-built app carried 2,891 of its builder's home paths, and the mirror refuses a release that names one.
(cd desktop && cargo fetch -q --locked)
remap=$(python3 scripts/guardrails/_common.py)
# Incident: rust-objcopy cannot load its library through scripts/rustc_cached.sh on a Mac, so the debug map kept
# std's paths under ~/.rustup, which no remap reaches; the linker leaves the map out instead.
export RUSTFLAGS="${RUSTFLAGS:-} $remap -C link-arg=-Wl,-S"
if [ "$(uname -s)" = Darwin ]; then
  (cd desktop && cargo build --locked --profile dist -p yi-desktop --target "$target")
else
  (cd desktop && CARGO_ZIGBUILD_ZIG_PATH="$zig_once" \
    cargo zigbuild --locked --profile dist -p yi-desktop --target "$target")
fi
python3 scripts/zig_once.py --check "$binary"
for home in "${CARGO_HOME:-$HOME/.cargo}/" "${RUSTUP_HOME:-$HOME/.rustup}/"; do
  if LC_ALL=C grep -aqF "$home" "$binary"; then echo "package_desktop: the app names $home"; exit 1; fi
done
python3 desktop/tools/package/package.py --binary "$binary"
# Invariant: `yi update` refuses an app whose bundle version is not the release's, so none ships.
said=$(python3 -c 'import pathlib, sys; sys.path.insert(0, "desktop/tools/package"); from install import version; print(version(pathlib.Path(sys.argv[1])))' \
  "$app")
[ "$said" = "$version" ] || { echo "package_desktop: the app says $said, not $version"; exit 1; }
scripts/apple_sign.sh "$app"

mkdir -p target/package
# Incident: a Mac's tar put AppleDouble `._` files inside the bundle, past its sealed file list.
COPYFILE_DISABLE=1 tar -C "$(dirname "$app")" -czf "target/package/${name}.tar.gz" "$(basename "$app")"
scripts/seal_archive.sh "target/package/${name}.tar.gz"
echo "target/package/${name}.tar.gz"
