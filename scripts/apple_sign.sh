#!/usr/bin/env bash
# Developer ID signature and Apple notarisation for a Mac executable, through rcodesign, which
# does both from Linux: the release is cross-built there and no forge runner is a Mac.
#
# A bare executable cannot carry a stapled ticket, so Gatekeeper reads the notary's verdict
# online; the zip sent to Apple is only the envelope its service accepts.
#
#   scripts/apple_sign.sh <mach-o>
#
# YI_APPLE_P12 and YI_APPLE_P12_PASSWORD name the certificate file and the file that holds its
# password; YI_APPLE_NOTARY_KEY names the App Store Connect key as rcodesign encodes it.
set -euo pipefail
file="${1:?usage: apple_sign.sh <mach-o>}"

if [ -z "${YI_APPLE_P12:-}" ]; then
  echo "apple_sign: YI_APPLE_P12 is unset, so $file carries no Developer ID signature"
  exit 0
fi
# Invariant: a certificate with no notary key would publish a signed binary Apple never saw.
needs=(YI_APPLE_P12_PASSWORD YI_APPLE_NOTARY_KEY)
for need in "${needs[@]}"; do
  [ -n "${!need:-}" ] || { echo "apple_sign: YI_APPLE_P12 is set and $need is not"; exit 1; }
done
command -v rcodesign >/dev/null || { echo "apple_sign: rcodesign is not on PATH"; exit 1; }

rcodesign sign --p12-file "$YI_APPLE_P12" --p12-password-file "$YI_APPLE_P12_PASSWORD" \
  --code-signature-flags runtime "$file"
python3 "$(dirname "$0")/apple_signature.py" "$file"

scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
python3 -c 'import sys, zipfile; zipfile.ZipFile(sys.argv[2], "w", zipfile.ZIP_DEFLATED).write(sys.argv[1], "yi")' \
  "$file" "$scratch/yi.zip"
rcodesign notary-submit --api-key-file "$YI_APPLE_NOTARY_KEY" --wait "$scratch/yi.zip"
echo "apple_sign: $file is signed with Developer ID and notarised"
