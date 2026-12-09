#!/usr/bin/env bash
# Run the artifact the way a user gets it. The build tree is not the shipped
# tree: `python_root()` used to bake the build machine's absolute path into the
# binary, which every in-repo test passed straight through because the repo was
# still there. Unpacking under a directory with no checkout above it, against a
# throwaway HOME, is what makes that class of bug fail here rather than on
# someone's laptop.
#
#   scripts/smoke.sh <tarball>
set -euo pipefail
tarball="$(cd "$(dirname "${1:?usage: smoke.sh <tarball>}")" && pwd)/$(basename "$1")"

work="$(mktemp -d)"
# Incident: a lane process still writing into HOME made the last `rm -rf` fail "Directory not empty", and a
# failing EXIT trap replaces the exit status, so a passed smoke failed three nightly releases. Retry, then leave it.
cleanup() { for _ in 1 2 3 4 5; do rm -rf "$work" 2>/dev/null && return 0; sleep 1; done; echo "smoke: could not remove $work"; return 0; }
trap cleanup EXIT
export HOME="$work/home"
mkdir -p "$HOME"

tar -C "$work" -xzf "$tarball"
tree="$(find "$work" -maxdepth 1 -mindepth 1 -type d -not -name home)"

for f in LICENSE NOTICE; do
  [ -f "$tree/$f" ] || { echo "$(basename "$tarball") carries no $f"; exit 1; }
done

# A tag built from a stale tree packs a binary that reports another release and passes every
# check below: the artifact's own --version must be the version its name carries.
reported="$("$tree/bin/yi" --version < /dev/null)"
echo "$reported"
case "$(basename "$tarball")" in
  "yi-${reported#yi }-"*) ;;
  *) echo "$(basename "$tarball") holds a binary that reports: $reported"; exit 1 ;;
esac

# Unpacked in place: the sources are found by walking up from bin/yi.
"$tree/bin/yi" ask --json --model faux/faux-1 ping < /dev/null > "$work/unpacked.json"
grep -q '"text":"faux: ping"' "$work/unpacked.json" || {
  echo "unpacked binary produced no answer"; cat "$work/unpacked.json"; exit 1;
}

# Installed: the tree is gone, so only the ~/.yi fallback can carry the sources.
# A stale skill directory a past release shipped but this one dropped, beside
# a directory the user owns, is what the update loop in install.sh must judge.
mkdir -p "$HOME/.yi/skills/yi/grid" "$HOME/.yi/skills/mine"
printf 'dropped' > "$HOME/.yi/skills/yi/grid/SKILL.md"
printf 'mine' > "$HOME/.yi/skills/mine/SKILL.md"
( cd "$tree" && YI_PREFIX="$HOME/bin" ./install.sh )
rm -rf "$tree"
[ -d "$HOME/.yi/python/yi_runtime" ] || { echo "install.sh did not place the runtime"; exit 1; }
[ -d "$HOME/.yi/skills/yi" ] || { echo "install.sh did not place the skills"; exit 1; }
[ ! -e "$HOME/.yi/skills/yi/grid" ] || { echo "install.sh kept a skill the release dropped"; exit 1; }
[ -f "$HOME/.yi/skills/mine/SKILL.md" ] || { echo "install.sh removed a user skill"; exit 1; }

# An empty directory, not the repo and not `/`: nothing above it is a checkout,
# which is the property under test. (`/` would work too, but `yi` walks its cwd
# and takes minutes to do it there.)
mkdir -p "$work/elsewhere"
cd "$work/elsewhere"
"$HOME/bin/yi" --version < /dev/null
"$HOME/bin/yi" ask --json --model faux/faux-1 ping < /dev/null > "$work/installed.json"
grep -q '"text":"faux: ping"' "$work/installed.json" || {
  echo "installed binary produced no answer"; cat "$work/installed.json"; exit 1;
}
echo "smoke: ok"
