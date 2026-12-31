# Release Selo

## Test a branch

Run [CI](../.github/workflows/native.yml) manually for the self-contained Windows
ZIP and installer. [Apple packages](../.github/workflows/apple.yml) builds the
universal Mac DMG and device IPA independently of signing accounts. Unpack
the Actions artifacts to get the downloads. Neither workflow publishes a release.

Check the [Mac DMG](../macos/README.md#package-the-github-download) on a second Mac and
[sideload the IPA](../ios/README.md#sideload-with-altstore-classic) on a device.
Test pairing, a file in each direction and resuming a queued transfer.

## Publish a tag

1. Set the workspace version in `Cargo.toml`, refresh `Cargo.lock`, and match
   the iOS marketing version and Linux AppStream release entry. Verify the
   [Play version code and signing configuration](google-play.md).
2. Run the [local checks](development.md). Push the matching `vX.Y.Z` tag
   on the reviewed commit. The [release workflow](../.github/workflows/release.yml)
   also accepts an existing tag for a rerun. All jobs build the tagged commit.
3. Check [GitHub Releases](https://github.com/FarisZR/selo/releases) and
   `SHA256SUMS`. Test the [Linux installer](../linux/README.md) once the
   signed Flatpak has caught up. Check the [website downloads](https://getselo.app/#get)
   after the 15-minute cache expires.

| Client | Stable release output |
| --- | --- |
| macOS | Universal `Selo-macOS.dmg` and signed `appcast.xml` for automatic updates |
| iOS and iPadOS | `Selo-iOS.ipa` for personal signing, without the Share extension |
| Windows x64 | `selo-windows-x86_64-setup.exe`, portable ZIP and signed update feed |
| Linux | CLI archives for x86-64 and ARM64, `selo.flatpakref` and `selo-repository-inputs.tar` |
| Android | Signed `selo-android-vX.Y.Z.apk` on GitHub and a Play bundle in Actions for manual submission |

Prereleases include the Mac DMG and the Windows ZIP. They skip both update
feeds, the Windows installer and the Play bundle. Use a new version for any
changes to a published stable Mac download. Clients may already have the
signature for the original DMG.

## Crash diagnostics

Release builds send [limited crash reports](https://getselo.app/privacy/#diagnostics)
to the six `selo-*` projects in Sentry. Keep IP scrubbing on and remove
all values under `$user.geo.**` in each project's advanced scrubbing rules.
Android requires both release signing and `SELO_PRODUCTION=true` to enable
reporting. Verify each client's opt-out before release.

The Apple jobs match debug symbols to the packaged binaries. On tags they
upload only dSYMs to `fariszr/selo-ios` and `fariszr/selo-macos`, then wait
for processing. Use an organization token with the `org:ci` scope for the
`SELO_SENTRY_AUTH_TOKEN` Actions secret. Pull requests and manual package
builds never upload symbols. Keep the token out of app builds and public artifacts.

## Signing and distribution

- **macOS** needs no Apple account. [Sparkle](https://sparkle-project.org/documentation/publishing/)
  uses `SELO_MACOS_PRIVATE_KEY`, a base64-encoded 32-byte Ed25519 seed, to
  sign the final DMG and its feed. [The release script](../macos/release.py)
  verifies both signatures and the versioned download URL before publication.
  Keep a secure backup matching [the public key](../macos/sparkle.pub).
  Losing the key can force a manual reinstall. Keep the same key if you add
  Developer ID signing and notarization later. [Test the upgrade](../macos/README.md#release-updates)
  before announcing it.
- **Android** uses `SELO_KEYSTORE_BASE64`, `SELO_KEYSTORE_PASSWORD`,
  `SELO_KEY_ALIAS` and `SELO_KEY_PASSWORD`. Stable tags also retain the
  `selo-playstore-aab` Actions artifact for seven days. Follow the
  [Play guide](google-play.md) for optional upload keys and manual promotion.
- **Windows** uses `SELO_WINDOWS_PRIVATE_KEY` and `SELO_WINDOWS_MLDSA_SEED`,
  each a base64-encoded 32-byte seed. Keep private backups. The
  [signing tool](../windows/sign) verifies the NetSparkle feed against the
  [public keys](../windows/updates) shipped in the app. Changing keys requires
  a migration. These signatures are separate from Windows Authenticode.
- After publishing a stable release, Selo starts the [Homebrew sync](https://github.com/FarisZR/homebrew-tap/actions/workflows/sync.yml)
  and [Flatpak publisher](https://github.com/FarisZR/flatpak/actions/workflows/publish.yml)
  independently. Set `TAP_GITHUB_TOKEN` and `FLATPAK_GITHUB_TOKEN` in Selo's
  Actions secrets. Each needs **Actions** read and write access on its target
  repository. Both publishers also check for releases on a schedule.
  If a notification fails, rerun just that job. Verify the [Homebrew cask](https://github.com/FarisZR/homebrew-tap/blob/main/Casks/selo.rb)
  and [signed Flatpak repository](https://flatpak.fariszr.com/release.json)
  show the new version before announcing it.

## Linux package repositories

The [Linux repositories workflow](../.github/workflows/packages.yml) runs
after each stable release. A manual run on main publishes the latest stable
tag, including releases made before the workflow existed. It builds the CLI
on AlmaLinux 9 for x86-64 and ARM64 to keep the glibc requirement at 2.34.
The Flatpak supplies the desktop libraries separately.

[Packaging](../linux/packages/repository.sh) produces one flat APT repository
and one DNF repository, each with both architectures. APT verifies InRelease.
DNF verifies both repomd.xml and each RPM. Pull requests use a disposable
key and run the same [installation tests](../tests/linux-packages.sh)
without deploying.

### First deployment

Pause automatic production builds of the `getselo` website before merging
the installer change. The new workflow is available for manual runs once
it reaches main. Resume website deployments after the first publish.

1. Create a Cloudflare Pages direct upload project named `selo-packages`
   with production branch `main` and custom domain `packages.getselo.app`.
   Use the default cache settings. All files are static.
2. In Selo's GitHub Actions settings, set the variable `CLOUDFLARE_ACCOUNT_ID`
   and the secret `CLOUDFLARE_API_TOKEN` with Pages edit access for that account.
3. Set `SELO_PACKAGES_GPG_KEY` to the ASCII-armored private key matching
   [Selo’s public key](../linux/packages/selo.asc). Keep a secure backup.
   The installer checks the public key’s SHA-256 digest and publication
   checks the exported key. A key change requires a migration for existing clients.
4. Before switching the website installer, run **Linux repositories** and
   verify [the key](https://packages.getselo.app/selo.asc),
   [APT metadata](https://packages.getselo.app/apt/InRelease) and
   [DNF metadata](https://packages.getselo.app/rpm/repodata/repomd.xml).
   Test the installer with a regular user in a systemd session.
