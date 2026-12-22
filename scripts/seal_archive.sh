#!/usr/bin/env bash
# Seal one release archive: write its sha256 and ssh signature, and remove the archive with both
# sidecars when the signature fails, so `just publish` never finds an unsigned one.
#
#   scripts/seal_archive.sh <archive>
set -euo pipefail
cd "$(dirname "$0")/.."
archive="${1:?usage: seal_archive.sh <archive>}"
[ -f "$archive" ] || { echo "seal_archive: no archive at $archive"; exit 1; }
( cd "$(dirname "$archive")" && shasum -a 256 "$(basename "$archive")" > "$(basename "$archive").sha256" )
if ! scripts/sign.sh "$archive"; then
  rm -f "$archive" "$archive.sha256" "$archive.sig"
  exit 1
fi
