# Releasing

How a Dusk Commander release is made: signed with a Developer ID certificate, notarized by Apple,
published on GitHub Releases and in the Homebrew tap. Parts 1–3 are set up once; part 4 is every release.

What runs where:

- `cargo xtask bundle --release --dist` builds `target/release/Dusk Commander.app`, with the license notices
  of every dependency in `Contents/Resources/ThirdPartyLicenses.txt`. Without `--dist` it builds
  `Dusk Commander Dev.app` instead: a DEV badge on the icon, its own bundle identifier
  (`ejci.app.duskcommander.dev`) and its own settings and data folders (`~/.config/duskc-dev`,
  `~/Library/…/Dusk Commander Dev`), so a development build never mixes with the installed app. Never ship it.
  On a Mac with a Developer ID certificate it also signs the build with it (no notarization), so macOS
  keeps privacy permissions such as Local Network across rebuilds; set `DUSKC_NO_SIGN=1` to skip that.
- [`packaging/sign-and-notarize.sh`](../packaging/sign-and-notarize.sh) signs the app with the hardened
  runtime and the entitlements in [`packaging/entitlements.plist`](../packaging/entitlements.plist),
  notarizes it and staples the ticket. CI, the release workflow and you (by hand) all use it.
- [`.github/workflows/release.yml`](../.github/workflows/release.yml) runs when a `v*` tag is pushed: it
  builds, signs, notarizes, creates the GitHub release with `DuskCommander-<version>.zip`, and updates
  `Casks/dusk-commander.rb` in the tap from
  [`packaging/homebrew/dusk-commander.rb.in`](../packaging/homebrew/dusk-commander.rb.in).

## 1. Developer ID certificate

Only the Account Holder of the Apple Developer team can create one.

1. In Xcode, open **Settings → Accounts**, select your Apple ID and team, and click **Manage Certificates…**.
2. Click **+** and choose **Developer ID Application**.
3. Check that it's in your keychain:

   ```bash
   security find-identity -v -p codesigning
   ```

   The line to use reads `"Developer ID Application: Your Name (TEAMID)"`. That whole quoted text is the
   signing identity below.

## 2. Notarization key

Notarization uses an App Store Connect API key, so no Apple ID password is stored anywhere.

1. In [App Store Connect](https://appstoreconnect.apple.com/access/integrations/api), open **Users and
   Access → Integrations → App Store Connect API → Team Keys** and generate a key with the
   **Developer** role.
2. Download the `.p8` file. Apple lets you download it only once; keep it somewhere safe (not in this
   repository). Note the **Key ID** and the **Issuer ID** shown on the page.
3. Save the key for `notarytool` on your Mac. The credentials go to your keychain as a profile named
   `duskc`:

   ```bash
   xcrun notarytool store-credentials duskc --key /path/to/AuthKey_KEYID.p8 --key-id KEYID --issuer ISSUER-ID
   ```

Try the whole thing locally before touching CI:

```bash
cargo xtask bundle --release --dist
SIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)" NOTARY_PROFILE=duskc \
  packaging/sign-and-notarize.sh "target/release/Dusk Commander.app"
```

It ends with `source=Notarized Developer ID` from `spctl` when everything works. Notarization usually takes
a minute or two.

## 3. GitHub secrets and the Homebrew tap

The workflows sign only when these repository secrets exist; without them they still build and test.

[`packaging/setup-release-secrets.sh`](../packaging/setup-release-secrets.sh) does steps 2 and 4 below, and the
`notarytool store-credentials` step of part 2, in one run once you have the `.p12`, the `.p8` and the tap token:

```bash
packaging/setup-release-secrets.sh ~/Desktop/DeveloperID.p12 ~/path/AuthKey_KEYID.p8 KEYID ISSUER-ID
```

1. Export the certificate: in **Keychain Access → login → My Certificates**, right-click
   **Developer ID Application: …**, choose **Export…**, save it as a `.p12` file and give it a password.
2. Add the secrets. `gh secret set` reads each value from standard input or asks for it, so nothing ends
   up in your shell history:

   ```bash
   base64 -i DeveloperID.p12 | gh secret set MACOS_CERTIFICATE_P12
   ```

   ```bash
   gh secret set MACOS_CERTIFICATE_PASSWORD
   ```

   ```bash
   gh secret set MACOS_SIGNING_IDENTITY
   ```

   ```bash
   base64 -i /path/to/AuthKey_KEYID.p8 | gh secret set NOTARY_KEY_P8
   ```

   ```bash
   gh secret set NOTARY_KEY_ID
   ```

   ```bash
   gh secret set NOTARY_ISSUER_ID
   ```

   Then delete the exported `.p12` file.
3. Create the tap: a **public** GitHub repository named `homebrew-tap` under your account (`brew` turns
   `ejci/tap` into `github.com/ejci/homebrew-tap`). A README is enough; the release workflow adds
   `Casks/dusk-commander.rb`.
4. Create a [fine-grained personal access token](https://github.com/settings/personal-access-tokens/new)
   with access to the `homebrew-tap` repository only and the **Contents: Read and write** permission, and
   save it:

   ```bash
   gh secret set HOMEBREW_TAP_TOKEN
   ```

The next CI run on `main` then signs and notarizes too; its `DuskCommander-<commit>` artifact is a
build you can hand to testers.

## 4. Making a release

The repository must be public: the Homebrew cask and the README's download link fetch the zip without
signing in.

1. Set the version in `Cargo.toml` (`[workspace.package] version`).
2. In [`CHANGELOG.md`](../CHANGELOG.md), rename **Unreleased** to the version and date, for example
   `## [0.1.0] - 2026-12-20`, and add its link at the bottom.
3. Commit, then tag and push:

   ```bash
   git tag v0.1.0
   ```

   ```bash
   git push origin main v0.1.0
   ```

4. Watch the **Release** workflow. It fails early if the tag doesn't match `Cargo.toml`.
5. Check the result on a Mac other than the build machine if you can:

   ```bash
   brew install --cask ejci/tap/dusk-commander
   ```

   The app should open without any "unidentified developer" warning.

If a release goes wrong, delete the GitHub release and the tag, fix the problem, and tag again. Don't reuse a
version number that has already reached the tap; release the next patch version instead.
