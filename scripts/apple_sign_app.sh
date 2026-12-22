#!/usr/bin/env bash
# A Mac app bundle's signature, through rcodesign, which signs, notarises and staples from Linux:
# the release is cross-built there and no forge runner is a Mac. With the Developer ID
# certificate, the hardened runtime and Apple's stapled ticket; without it, an ad hoc signature
# that still seals the bundle, so macOS offers "Open Anyway" rather than calling it damaged.
#
#   scripts/apple_sign_app.sh <app>
#
# YI_APPLE_P12 and YI_APPLE_P12_PASSWORD name the certificate file and the file holding its
# password; YI_APPLE_NOTARY_KEY names the App Store Connect key as rcodesign encodes it.
set -euo pipefail
app="${1:?usage: apple_sign_app.sh <app>}"

# A Mac building by hand has codesign; the release runner has the pinned rcodesign.
adhoc() {
  if command -v rcodesign >/dev/null; then rcodesign sign "$app"; else codesign --force --sign - "$app"; fi
}
if [ -z "${YI_APPLE_P12:-}" ] && [ -z "${YI_APPLE_P12_PASSWORD:-}" ]; then
  echo "apple_sign_app: no Developer ID certificate (YI_APPLE_P12 and YI_APPLE_P12_PASSWORD), so $app is signed ad hoc and not notarised"
  adhoc
  exit 0
fi
# Invariant: a certificate with no notary key would publish a signed app Apple never saw.
needs=(YI_APPLE_P12 YI_APPLE_P12_PASSWORD YI_APPLE_NOTARY_KEY)
for need in "${needs[@]}"; do
  [ -n "${!need:-}" ] || { echo "apple_sign_app: $need is unset"; exit 1; }
done
command -v rcodesign >/dev/null || { echo "apple_sign_app: rcodesign is not on PATH"; exit 1; }
rcodesign sign --p12-file "$YI_APPLE_P12" --p12-password-file "$YI_APPLE_P12_PASSWORD" \
  --code-signature-flags runtime "$app"
rcodesign notary-submit --api-key-file "$YI_APPLE_NOTARY_KEY" --wait --staple "$app"
echo "apple_sign_app: $app is signed with Developer ID, notarised and stapled"
echo "apple_sign_app: $app is signed with Developer ID, notarised and stapled"
