#!/bin/bash
# One-time release setup (docs/releasing.md): saves the notarization key for local use and stores
# everything the release workflow needs as GitHub repository secrets. Run it yourself; it reads
# secrets from files and hidden prompts and never prints them.
#
#   packaging/setup-release-secrets.sh /path/to/DeveloperID.p12 /path/to/AuthKey_KEYID.p8 KEYID ISSUER-ID
#
# Before running it: create the Developer ID Application certificate in Xcode, export it from
# Keychain Access as a .p12, and download the App Store Connect API key (.p8).
set -euo pipefail

P12="${1:?usage: setup-release-secrets.sh <certificate.p12> <AuthKey.p8> <key id> <issuer id>}"
P8="${2:?missing the .p8 key file}"
KEY_ID="${3:?missing the key ID}"
ISSUER_ID="${4:?missing the issuer ID}"
REPO="ejci/dusk-commander"

for f in "$P12" "$P8"; do
  [ -f "$f" ] || { echo "error: $f doesn't exist" >&2; exit 1; }
done
gh auth status >/dev/null 2>&1 || { echo "error: sign in first with: gh auth login" >&2; exit 1; }

IDENTITY="$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -1)"
if [ -z "$IDENTITY" ]; then
  echo "error: no Developer ID Application certificate in your keychain (docs/releasing.md, step 1)" >&2
  exit 1
fi
echo "Signing identity: $IDENTITY"

echo "Saving the notarization key on this Mac as the profile 'duskc'…"
xcrun notarytool store-credentials duskc --key "$P8" --key-id "$KEY_ID" --issuer "$ISSUER_ID"

echo "Storing GitHub secrets in ${REPO}…"
base64 -i "$P12" | gh secret set MACOS_CERTIFICATE_P12 --repo "$REPO"
echo "Type the password you gave the .p12 file when you exported it:"
gh secret set MACOS_CERTIFICATE_PASSWORD --repo "$REPO"
gh secret set MACOS_SIGNING_IDENTITY --repo "$REPO" --body "$IDENTITY"
base64 -i "$P8" | gh secret set NOTARY_KEY_P8 --repo "$REPO"
gh secret set NOTARY_KEY_ID --repo "$REPO" --body "$KEY_ID"
gh secret set NOTARY_ISSUER_ID --repo "$REPO" --body "$ISSUER_ID"
echo "Paste the token for ejci/homebrew-tap (fine-grained, Contents: Read and write):"
gh secret set HOMEBREW_TAP_TOKEN --repo "$REPO"

echo
gh secret list --repo "$REPO"
echo
echo "Done. Delete the exported .p12 now (${P12}); keep the .p8 somewhere safe outside the repository."
