# Releases

Release builds are produced from an existing `vX.Y.Z` tag. The workspace and root npm package versions must match the tag. The first version is `v0.1.0`.

The tag must point to a commit of `master` whose `ci` check succeeded: the `prepare` job refuses any other tag before anything is built. Merge the release pull request, wait for `ci` to pass on `master`, then tag that commit. Every job then builds the commit resolved by `prepare`, even if the tag is moved during the run.

## Signing policy

macOS uses an ad hoc signature by default (`bundle.macOS.signingIdentity = "-"`), without a paid Apple account or notarization: the first launch needs explicit authorization in **System Settings → Privacy & Security**. With an Apple Developer ID configured (see [macOS signing with a Developer ID](#macos-signing-with-a-developer-id)), the `sign-macos` job replaces it with a Developer ID signature plus notarization, and the installers open without a warning. Test both Apple Silicon and Intel packages where available.

The Windows installer is an NSIS `-setup.exe` configured with `installMode = "currentUser"`: it installs under `%LOCALAPPDATA%\Programs`, needs no administrator rights, and its updates do not need elevation either. It initially has no Authenticode signature. Updater packages on every supported platform are signed with the same persistent Tauri key; this signature authenticates updates independently of operating-system code signing.

## One-time updater setup

Generate a key outside the repository:

```sh
node scripts/setup-updater-key.mjs
```

The helper refuses to overwrite an existing key and prints only the public key and file location. Keep a private backup of the key and password. Reuse the same key for future releases: generating a different key would break updates for installed versions.

Configure GitHub Actions:

| Kind | Name | Value |
| --- | --- | --- |
| `release` environment secret | `TAURI_SIGNING_PRIVATE_KEY` | Contents of the private key file |
| `release` environment secret | `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Password chosen during generation |
| Variable | `GITMINI_UPDATER_PUBKEY` | Contents of the public `.pub` file |
| Optional variable | `GITMINI_UPDATER_ENDPOINT` | Custom HTTPS update endpoint |

### The `release` environment

Only the `sign-updater` job reads the private key. The build jobs run third-party npm and Cargo code (`pnpm install`, Vite, build scripts), so they sign the updater artifacts with a throwaway key generated for the run; `sign-updater` installs no npm package, signs every updater artifact again with the release key and replaces the signatures in the draft and in `latest.json`. A signature left over from the build fails that job and the `assets` verification.

Create the environment once, in **Settings → Environments → New environment**, named `release`:

1. Add the two `TAURI_SIGNING_PRIVATE_KEY*` secrets above as environment secrets, then delete any repository secrets of the same names, which every job could read.
2. Enable **Required reviewers** and add the maintainers allowed to approve a release. The `sign-updater` job then waits for an approval after the builds.
3. Under **Deployment branches and tags**, choose **Selected branches and tags** and add the tag rule `v*` and the branch rule `master` (a manual dispatch runs on the branch it is started from), so that no other ref can reach the key.

The workflow cannot create or check these protections: until the reviewers are set, `sign-updater` runs without waiting.

By default, the workflow uses `https://github.com/${GITHUB_REPOSITORY}/releases/latest/download/latest.json`. GitHub sign-in is disabled and does not require an OAuth client ID. No Apple or GPG signing secrets are required, and Windows signing is optional (see [Windows signing with SignPath](#windows-signing-with-signpath)).

The release workflow requires the updater key and public-key configuration. Ordinary local development and installer builds may leave the updater unconfigured.

## Build and verify

Push the existing version tag or dispatch the `release` workflow with its name. The workflow creates a **draft**, builds macOS ARM64/x64 DMGs and updater archives and the Windows x64 NSIS installer (Linux builds are paused). It verifies the platform matrix, package signatures, signed versions, asset URLs and SHA256 checksums. Failed jobs leave the release unpublished. When SignPath is configured, the `sign-windows` job also replaces the Windows installer with its Authenticode-signed version before the updater signatures are computed. The `sign-updater` job waits for the `release` environment approval: review the run (tag, commit, build logs) before approving it.

Run these smoke tests before publishing:

- Download from the draft and verify `SHA256SUMS`.
- Install the macOS build (ad hoc: authorize its first launch; Developer ID: it must open with no warning, also offline) and open a disposable repository.
- Exercise history, staging, commit, fetch and a second repository tab.
- Test an update between two different versions signed with the same updater key through a controlled HTTPS test endpoint. Confirm installation/restart succeeds and repository data and saved settings remain intact.
- Confirm a modified update package is rejected. Test the Windows package too.
- On Windows, install from a standard (non-administrator) account: there must be no UAC prompt, and an update between two versions must also run without one.

The existing updater unit/integration tests cover malformed manifests, incorrect keys, altered packages, signed-version mismatches and unsafe restart states; they complement actual installation testing.

## macOS signing with a Developer ID

Optional, and it needs the paid Apple Developer Program (only the account holder can create the certificate). The `sign-macos` job runs only when the `APPLE_SIGNING_IDENTITY` variable is set; without it, the ad hoc installers are published as they are and the `ready` job summary says so.

| Kind | Name | Value |
| --- | --- | --- |
| `release` environment secret | `APPLE_CERTIFICATE` | Base64 of the `.p12` export of the **Developer ID Application** certificate, with its private key |
| `release` environment secret | `APPLE_CERTIFICATE_PASSWORD` | Password chosen when exporting the `.p12` |
| `release` environment secret | `APPLE_ID` | Apple ID of the account |
| `release` environment secret | `APPLE_PASSWORD` | An **app-specific password** (appleid.apple.com → Sign-In and Security), not the Apple ID password |
| Variable | `APPLE_SIGNING_IDENTITY` | Name of the certificate, e.g. `Developer ID Application: Jane Doe (ABCDE12345)` (enables the job) |
| Variable | `APPLE_TEAM_ID` | Team ID, e.g. `ABCDE12345` |

Create the certificate in the Apple Developer portal (Certificates → **Developer ID Application**, profile type **G2 Sub-CA**) from a request made in Keychain Access, or in Xcode (Settings → Accounts → Manage Certificates). Export it from Keychain Access (**My Certificates**, certificate and key together) as a `.p12`, then `base64 -i certificate.p12 | pbcopy`, paste it as the secret, and delete the file. The secrets belong to the `release` environment only (see [The `release` environment](#the-release-environment)): the build jobs run third-party code and never see them.

For each release and each architecture, `sign-macos`:

1. Imports the certificate into a temporary keychain, together with Apple's Developer ID G2 intermediate certificate (downloaded from apple.com and checked against its pinned SHA-256 fingerprint).
2. Takes the ad hoc installer from the draft, signs its app with the hardened runtime and a secure timestamp, has Apple notarize it and staples the ticket.
3. Puts that app in the disk image (the layout of the image is kept), signs the image, notarizes it and staples it.
4. Rebuilds the `.app.tar.gz` updater archive from the same stapled app, and replaces both files in the draft. Their updater signatures are computed afterwards by `sign-updater`.

`verify-macos` then checks the Developer ID signature, the hardened runtime, the stapled tickets and that Gatekeeper reports `Notarized Developer ID`. The job waits for the approval of the `release` environment, like `sign-updater`: a release waits for an approval at `sign-macos` and again at `sign-updater`.

If a release fails in this job, the step prints Apple's log (a revoked certificate or app-specific password is the usual cause). The Developer ID certificate itself is valid for five years, and Apple's G2 intermediate until 2031. The name of the certificate is public anyway: it is part of the signature of every installer.

## Windows signing with SignPath

The `sign-windows` job runs only when the repository variable `SIGNPATH_ORGANIZATION_ID` is set; otherwise the unsigned installer is published as is and the `ready` job summary says so. It is meant for the free SignPath Foundation program described in the [code signing policy](code-signing-policy.md).

After SignPath approves the project, create a project, a signing policy and an artifact configuration in SignPath, paste [`.signpath/artifact-configuration.xml`](../.signpath/artifact-configuration.xml) as the artifact configuration, add the **GitHub.com** trusted build system to the project and install the SignPath GitHub App on the repository. Then configure GitHub Actions:

| Kind | Name | Value |
| --- | --- | --- |
| Secret | `SIGNPATH_API_TOKEN` | API token of a SignPath user allowed to submit to the signing policy |
| Variable | `SIGNPATH_ORGANIZATION_ID` | SignPath organization ID (enables the job) |
| Variable | `SIGNPATH_PROJECT_SLUG` | SignPath project slug |
| Variable | `SIGNPATH_SIGNING_POLICY_SLUG` | Signing policy used for releases |
| Variable | `SIGNPATH_ARTIFACT_CONFIGURATION_SLUG` | Slug of the pasted artifact configuration |

For each release the workflow:

1. Uploads the unsigned installer from the Windows build as the `unsigned-windows-installer` artifact, so SignPath can verify that it comes from this workflow run.
2. Submits it to SignPath and waits up to two hours for the manual approval described in the code signing policy.
3. Verifies that the returned installer has a valid, timestamped Authenticode signature.
4. Replaces the installer in the draft. Its updater signature is computed afterwards by `sign-updater`, because it covers the installer's bytes.

The `assets` job then verifies the final manifest and signatures exactly as for an unsigned release. If a step fails, re-run the failed jobs: the sign job starts again from the unsigned artifact.

## Pinned tools

The release depends on exact versions, updated deliberately rather than picked up by a new run:

- **Actions** are pinned by commit SHA, with the version in a trailing comment. Dependabot (`.github/dependabot.yml`) proposes updates weekly, a week after their release; check the upstream changes before merging. `dtolnay/rust-toolchain` has no releases and is pinned to a commit of its `master` branch.
- **Rust**: `rust-toolchain.toml` pins the toolchain. When raising it, update `RUST_TOOLCHAIN` in the three workflows too; the `lint` job of `ci` fails if they differ. The `msrv` job checks the workspace with the oldest supported version, the `rust-version` of `Cargo.toml`.
- **Tauri CLI**: `TAURI_CLI_VERSION` in the three workflows (also checked by `lint`). Prefer a version published at least two weeks earlier.

## Publish

Publish the verified draft manually in GitHub Releases and mark it as **Latest**. This exposes `latest.json` at the stable endpoint. Keep release notes in English and disclose the initial platform signing policy. Attach the matching tag's source and retain all updater packages and `.sig` files.

When preparing an intermediate test release, use an explicit HTTPS test endpoint rather than replacing the stable production manifest. A draft or prerelease does not become the repository's public latest release.

## Beta releases

A tag with a prerelease suffix (`v0.4.0-beta.1`) is a beta. The workspace and root npm versions must carry the same suffix. The `release` workflow builds it like any other release and marks the draft as a **prerelease**, so it never becomes the repository's latest release and the stable endpoint (`releases/latest/download/latest.json`) keeps serving stable users.

Users opt in under **Settings → Updates → Update channel → Beta**. The Beta channel reads `beta.json` from a rolling prerelease named `channel-beta`; the `GITMINI_UPDATER_BETA_ENDPOINT` build variable (default `https://github.com/${GITHUB_REPOSITORY}/releases/download/channel-beta/beta.json`) is compiled into the application and must be an HTTPS URL. Without it, or with an invalid one, a Beta user keeps the stable endpoint. Downgrades stay forbidden: a Beta user returns to Stable only when a stable release is newer than the installed beta, or by reinstalling.

### `channel-beta` setup

Nothing to configure by hand: the `channels` workflow (on a published release, `contents: write` only, no secrets) creates the `channel-beta` prerelease on first use. After each publication it downloads the release's `latest.json`, compares it with the current `beta.json` (`node scripts/updater-release.mjs channel`) and uploads it as `beta.json` only when it is missing or strictly newer, using semver precedence (a stable release beats its own betas, a lower or equal version is ignored). Do not delete or edit `channel-beta` assets by hand; to reset the channel, delete the release and publish again.

### Smoke tests

Before announcing a beta:

1. Publish the beta draft, then check that the `channels` run uploaded `beta.json` and that its `version` matches the tag.
2. On a Stable install of the previous release, confirm that **Check for updates** does not offer the beta.
3. Switch that install to **Beta** and check for updates: the beta is offered, downloads and installs. Switching the channel drops any update already found or downloaded, so check again after switching.
4. Publish a newer stable release and confirm that Beta users receive it and that Stable users are offered it.

## Future signing

Windows signing through SignPath Foundation is wired in the workflow but needs the approved SignPath project above. Developer ID/notarization on macOS and a Windows signing provider can be added later without changing the Tauri updater key. They are intentionally not prerequisites for the initial release.
