#!/bin/bash
# Signs Dusk Commander.app with a Developer ID certificate, notarizes it with Apple and staples
# the ticket, so it opens on any Mac without a warning. Used by CI, the release workflow and by
# hand (docs/releasing.md).
#
#   packaging/sign-and-notarize.sh "target/release/Dusk Commander.app"
#
# Environment:
#   SIGN_IDENTITY       the certificate, e.g. "Developer ID Application: Name (TEAMID)"
#   Notarization credentials, one of:
#     NOTARY_PROFILE    a profile saved with `xcrun notarytool store-credentials` (on a Mac)
#     NOTARY_KEY_PATH, NOTARY_KEY_ID, NOTARY_ISSUER_ID   an App Store Connect API key (in CI)
#   SKIP_NOTARIZE=1     sign only
set -euo pipefail

APP="${1:?usage: sign-and-notarize.sh <path to Dusk Commander.app>}"
: "${SIGN_IDENTITY:?set SIGN_IDENTITY to the Developer ID Application certificate name}"
HERE="$(cd "$(dirname "$0")" && pwd)"

codesign --force --options runtime --timestamp \
  --entitlements "$HERE/entitlements.plist" \
  --sign "$SIGN_IDENTITY" "$APP"
codesign --verify --strict --verbose=2 "$APP"

if [ "${SKIP_NOTARIZE:-}" = "1" ]; then
  echo "signed; notarization skipped"
  exit 0
fi

if [ -n "${NOTARY_PROFILE:-}" ]; then
  CREDENTIALS=(--keychain-profile "$NOTARY_PROFILE")
elif [ -n "${NOTARY_KEY_PATH:-}" ]; then
  CREDENTIALS=(--key "$NOTARY_KEY_PATH" --key-id "${NOTARY_KEY_ID:?}" --issuer "${NOTARY_ISSUER_ID:?}")
else
  echo "error: set NOTARY_PROFILE or NOTARY_KEY_PATH/NOTARY_KEY_ID/NOTARY_ISSUER_ID" >&2
  exit 1
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
ditto -c -k --keepParent "$APP" "$WORK/notarize.zip"
xcrun notarytool submit "$WORK/notarize.zip" "${CREDENTIALS[@]}" --wait --output-format json \
  | tee "$WORK/result.json"
if ! grep -q '"status" *: *"Accepted"' "$WORK/result.json"; then
  ID="$(sed -n 's/.*"id" *: *"\([^"]*\)".*/\1/p' "$WORK/result.json" | head -1)"
  [ -n "$ID" ] && xcrun notarytool log "$ID" "${CREDENTIALS[@]}" || true
  echo "error: notarization was not accepted" >&2
  exit 1
fi
xcrun stapler staple "$APP"
xcrun stapler validate "$APP"
spctl --assess --type execute --verbose=2 "$APP"
