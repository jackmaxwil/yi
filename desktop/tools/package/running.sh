#!/bin/sh
# Whether a process command line names the executable inside the Mac app at $1.
# Exit 0 when it runs, 1 when it does not, 2 when ps failed with its message on stderr.
set -eu
app="${1:?usage: running.sh <app>}"
exe="$app/Contents/MacOS/yi-desktop"
out=$(ps -axww -o command= 2>&1) || { printf '%s\n' "$out" >&2; exit 2; }
case "$out" in
  *"$exe"*) exit 0 ;;
  *) exit 1 ;;
esac
