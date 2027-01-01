# Installing, updating and rolling back

## Install layout

The Inno Setup installer (`installer/lucis-rover.iss`) installs per user to
`%LOCALAPPDATA%\Programs\LucisRover` (or Program Files when run for all users):

```
LucisRover.exe            launcher (crates/lucis-rover-launcher)
versions.json            {"current": "0.1.0", "bad": []}
app\<version>\           app, helper, lifecycle marker, config-backup\, LICENSE, NOTICE,
                         THIRD-PARTY-NOTICES.md
tools\rclone.exe         optional verified payload (Cloud choice, only if missing)
tools\rclone-LICENSE.txt matching upstream MIT notice (only when rclone is bundled)
```

The launcher starts `app\<current>\LucisRover.exe`. If that version fails to start (it
never writes `.started-ok`), it is added to `bad` and the newest good version is started
instead, with a message box explaining why.

The update ZIP contains the app, helper, lifecycle marker and offline legal notices. It does
not install or update Everything, Git, WinFsp or WSL. The packaged installer is the optional
delivery path for a verified rclone payload. `scripts\package.ps1` does not currently produce
a separate portable archive. Portable configuration mode is enabled by placing `portable.txt`
beside the app executable; keep the accompanying project and third-party notice files beside
the app for offline access.

## Third-party tools

| Component | Used for | Delivery and ownership |
|---|---|---|
| rclone | Cloud connections | The installer bundles a verified copy only when Cloud is selected and no usable copy is detected. Its matching MIT text is shipped beside the executable. |
| WinFsp | Cloud drive letters | The installer’s Cloud choice and Settings > Components can invoke its original WinGet installer when missing. It is a separately installed driver and may require UAC or restart. |
| Everything | Instant indexed search | Optional installer task or explicit Settings > Components install through WinGet. The Everything SDK is only a client; the indexer is separate. |
| Git | Git status badges | Optional installer task or explicit Settings > Components install through WinGet. |
| WSL | Linux files and partitions | Windows feature, not bundled and not offered by setup. Passive detection is read-only; a separate explicit Settings action can request `wsl --install`, UAC and restart. |
| Windows Search | Windows indexed search | In-box Windows service. Lucis Rover does not install or start the service. |

When setup reaches its optional task page, missing Everything and Git are preselected; Cloud
is preselected only when rclone or WinFsp is missing. The component already installed or not
verifiable is left untouched; the Cloud task may still install its other missing prerequisite.
Users can uncheck any selected task. Silent setup does not install optional software.

If WinGet or network access is unavailable for a selected missing component, the main
application still installs and setup reports the optional component as unconfirmed, with
WinGet's exit code and, for the codes WinGet and Windows use when there is no connection, a
note to check the internet connection; it does not silently retry. The checked rclone payload is staged while building the installer, so
producing the installer requires network access to verify/download that payload. Uncheck the
Cloud task to skip installing its bundled payload. Missing components can be installed later from
Settings > Components.

Settings > Components reports detection/version and provides explicit install/update actions.
Its enable/disable controls govern only Lucis Rover’s use of each component; they do not
uninstall software or change OS feature state. Uninstalling Lucis Rover leaves separately
installed Everything, Git, WinFsp and WSL under their original owners. WSL visibility toggles
do not install, remove or disable the Windows feature.

`LICENSE`, `NOTICE` and `THIRD-PARTY-NOTICES.md` are included with the app and update payload
for offline access. The About page also embeds these materials. Optional applications installed
separately retain the notices supplied by their publishers.

Setup displays the project license and offers per-user or all-users installation, Start-menu
shortcuts and an optional desktop shortcut. The long-path Windows setting is **unchecked**;
changing it requires explicit selection and administrator approval, and only affects
applications that support long paths.

After an in-app update, the new version updates the version and name shown in Windows' Apps &
features once it has started, for a per-user install whose recorded folder is the one it runs
from. Per-machine installs keep the version setup wrote until setup runs again, because changing
that entry needs administrator rights.

Uninstall removes the application files and shortcuts, and the whole `app` folder: the versions
in-app updates added, their start markers and the configuration snapshots kept for rolling back
to them. The `downloads` folder and other untracked files remain for manual review, and the
app's user configuration in `%APPDATA%\LucisRover` is never touched. An interactive uninstall asks about the
optional packages that came with Lucis Rover: the bundled rclone in `tools\` (default Yes) and
each WinGet package that setup itself installed and recorded in `optional-installs.ini`
(default No; removed with `winget uninstall --exact --id`). Tools that were already on the PC
are never offered, and a silent uninstall keeps everything. Setup does not erase unknown files merely
because they sit under the install directory. Reinstalling into a folder that still holds
these leftovers doesn't warn that the folder exists; any other existing folder still asks first.

## Signing keys (two levels)

The setup follows the pattern used by The Update Framework (TUF): an offline root key vouches
for an online release key, so a leaked release key can be replaced without breaking installed
copies.

| Key | Private half | Public half | Used for |
|---|---|---|---|
| Root | `%USERPROFILE%\.lucis-rover\root.key`. Move it **offline** and keep a backup. | `crates\lucis-rover\update-key.pub`, built into the app | Certifying release keys only |
| Release #N | `%USERPROFILE%\.lucis-rover\release.key`, and the GitHub secret `RELEASE_KEY` | `release\release-key.pub` + `release\release-cert.json` (committed) | Signing every package |

`scripts\release-key.ps1`:
- **First run:** creates the root key and release key #1.
- **Every later run:** rotates the release key. It makes key #N+1 and certifies it with the
  root key, which must be present for this step. The old key is kept as `release-<N>.key`.
  The script commits the new `release\` files on a branch; update the GitHub secret as
  described under **Rotating the release key** below.

`update.json` carries the certificate (`release_key: {serial, key, signature}`). The app:
1. checks that the built-in root key signed the certificate (`"Lucis Rover release key\n<N>\n<key>"`);
2. checks that the release key signed the package;
3. records the highest key number it has seen in `<install>\trust.json`, and from then on
   refuses lower numbers. This happens at every update check, not only on install, so
   rotating also retires a leaked key on copies that are already up to date. Every version
   in the install shares the file, so rolling back doesn't revive a retired key.

A manifest without a certificate must be signed by the root key itself, which is useful in an
emergency.

**If the release key leaks:** run `release-key.ps1` (it needs the root key; it commits the new
public files and opens a pull request), merge it, update the secret, and publish a release. Installed copies refuse the old key as soon as they check for
updates.
**If the root key leaks or is lost:** installed copies can't be moved to a new root key. Users
must install a build with a new `update-key.pub`. Guard the root key accordingly.

Builds with an empty `update-key.pub` refuse every update. Debug builds also accept the
`LUCIS_ROVER_UPDATE_KEY` environment variable as the root key, for tests.

## Building a release

Normal releases go through the **Start release** → **Release** → **After merge to master**
workflows (see [Publishing](#publishing)); the Release workflow runs `scripts\package.ps1` itself.
The steps below describe what it does, and how to package locally as a manual alternative.

1. Set the stable `x.y.z` version with `scripts\set-version.ps1 -Version x.y.z`, which updates
   `crates/lucis-rover/Cargo.toml` and its `Cargo.lock` entry. Normally the **Start release**
   workflow does this on the new `release/x.y.z` branch, and **After merge to master** creates
   the `vX.Y.Z` tag that starts the Release workflow (see [Publishing](#publishing)).
2. Local/manual alternative only: run `scripts\package.ps1`. Options: `-KeyFile <path>`, and
   `-SkipInstaller` to skip the Inno Setup step. This requires Inno Setup 6
   (`winget install JRSoftware.InnoSetup`).
   `ISCC` can specify its executable path. Packaging uses the committed Cargo lockfile and
   verifies that the private signing key and certificate match the root public key embedded
   in this app before building/staging the app payload. It never rotates keys.

The rclone archive and signed checksum manifest come from the same official GitHub release.
Its public key is fetched over HTTPS and checked against the pinned fingerprint in an isolated
verification keyring. Git for Windows' GnuPG is supported without a running agent or `dirmngr`;
signature and archive-hash verification remain mandatory.

Output in `dist\`:
- `LucisRover-<v>-setup.exe`: the installer.
- `lucis-rover-<v>.zip`: the update package. Its root contains `LucisRover.exe`,
  `lucis-rover-helper.exe` and `version-lifecycle.txt`.
- `update.json`: `{version, notes, url, sha256, signature, release_key}`. The signature is
  Ed25519 over `"Lucis Rover update\n<version>\n<sha256>"`, made with the release key.
  `release_key` is copied from `release\release-cert.json`.
- `SHA256SUMS.txt`: SHA-256 for the installer, update ZIP and manifest (only ZIP/manifest
  with `-SkipInstaller`). Publication selects these exact versioned assets, not stale files
  left in `dist`. The ZIP must contain the app, helper, lifecycle marker and all three notices.

Release notes: `scripts\package.ps1 -Notes notes.txt`.

## Publishing

### Automatic (GitHub Actions)

Workflows (the branching model is in CONTRIBUTING.md, "Branches and releases"):
- `.github/workflows/ci.yml` (**Checks**): runs format, clippy (`-D warnings`) and tests on
  every pull request and on pushes to master and dev.
- `.github/workflows/regression.yml` (**Regression**): UI smoke and index performance gate on
  every pull request and on pushes to master and dev, in parallel with Checks.
- Both skip their jobs on a pull request that changes only documentation
  (`.github/actions/docs-only`); pushes and releases always run them.
- `.github/workflows/release.yml` (**Release**): runs Checks and Regression first (in parallel)
  and publishes only if both pass; then builds, signs, makes the installer and publishes a
  GitHub release. A `vX.Y.Z` tag on a master commit publishes the latest release; Run workflow
  on a `release/x.y.z` or `hotfix/x.y.z` branch (or a pushed `vX.Y.Z-rc.N` tag) publishes a
  release candidate as a GitHub pre-release. It sets `LUCIS_ROVER_UPDATE_REPO`
  to the repository, so the app's default update source is that repository and nobody needs
  to set it in Settings. If Regression fails only in a release run, open the uploaded
  `ui-smoke` screenshots before re-running; hosted runners render through WARP and can fail
  for reasons unrelated to the app.
- `.github/workflows/start-release.yml` (**Start release**): creates `release/x.y.z` from dev
  with the version bump and opens its pull request into master.
- `.github/workflows/after-merge.yml` (**After merge to master**): tags a merged `release/*` or
  `hotfix/*` branch `vX.Y.Z` (which starts Release) and opens the back-merge pull request
  from master into dev.
- `.github/workflows/pages.yml` (**Website**): when website files change, checks the site's
  local links and assets (`scripts/check-website.ps1`) on pull requests and on pushes to master,
  and deploys `website/` to GitHub Pages on pushes to master or when run manually (Run
  workflow); pull requests never deploy.
- `.github/actions/setup`: the shared toolchain setup (Rust GNU, MSYS2 binutils, cache). CI
  builds without debug info (`CARGO_PROFILE_DEV_DEBUG=0`) to keep builds and caches small.
  Checks, UI smoke and perf share one debug-build cache (`cache-key: debug`) that only Checks
  saves. `.github/workflows/release-cache.yml` warms the release-profile cache on dev (the
  default branch, whose caches tag runs can restore) after dependency changes and weekly; it
  can also be started manually. Release restores that cache (`cache-key: release`).

One-time setup:
1. Push the project to GitHub.
2. Add the **release** private key (never the root key) as a repository secret, from the PC
   that has it:
   `Get-Content $env:USERPROFILE\.lucis-rover\release.key -Raw | gh secret set RELEASE_KEY`
   (or Settings > Secrets and variables > Actions > New secret, named `RELEASE_KEY`, with the
   file's contents as the value). After that, no other PC needs a copy of the release key.
3. Add the `FLOW_TOKEN` secret (fine-grained token for this repository with Contents and Pull
   requests read/write) used by Start release and After merge to master; see CONTRIBUTING.md.

The Release workflow requests `contents: write` only for publishing and for tagging release
candidates. It does not need a personal access token or the offline root private key. Never
run `release-key.ps1` simply to configure an existing key: that script rotates it. To validate
an existing key without changing it:

```powershell
cargo run --locked -p lucis-rover-release -- check-key `
  "$env:USERPROFILE\.lucis-rover\release.key" `
  crates\lucis-rover\update-key.pub --cert release\release-cert.json
```

**Each release:** Actions > **Start release** > Run workflow (on dev) > patch / minor / major,
or an exact version. Then, on the `release/x.y.z` branch it created:
- Release candidates: Actions > **Release** > Run workflow on `release/x.y.z`. The committed
  version stays `x.y.z`; the build itself is versioned `x.y.z-rc.N` (N counts up from the
  existing `vx.y.z-rc.*` tags), so testers' copies update to the final `x.y.z`. The tag is
  created only after the build succeeds; a rerun of the same workflow run reuses it.
- Release notes, used on the release page and in the app's update notice: the commit
  subjects since the previous stable tag. To write your own, add
  `docs/release-notes/v<version>.md` on the release branch (RCs use it too, with a pre-release
  banner).
- Publishing: merge the release pull request into master with a merge commit. After merge to
  master tags `vX.Y.Z`; the tag must match the Cargo version and point to a master commit.
- `gh workflow run start-release.yml --ref dev -f bump=patch` and
  `gh workflow run release.yml --ref release/x.y.z` do the same from the command line.

Both kinds retain their notes at `dist\notes.md`. The workflow uploads the exact installer,
ZIP, manifest and checksums to a **draft** release, downloads them again and verifies every
hash before publishing it (as the latest release, or as a pre-release for an RC). Upload/readback failures leave an unpublished
draft; rerunning the failed publishing job can finish it. Published assets are never replaced.
The same build outputs are also retained as workflow artifacts.

People download from the repository's **Releases** section:
<https://github.com/Saiful-Islam-Sakib/LucisRover/releases>. No release is published merely by
pushing ordinary development commits. The repository is public, so published releases are
downloadable without repository membership.

The Ed25519 signature protects **in-app updates**, not Windows Authenticode publisher identity.
Without a separate Windows code-signing certificate, Windows can show an unknown-publisher or
SmartScreen prompt for the installer. No Authenticode certificate is currently configured.

**Rotating the release key:** `scripts\release-key.ps1 -RootKey <path to the offline root.key>`.
It makes and certifies key #N+1, commits it on `feature/release-key-<N>`, and, if the GitHub CLI
is signed in, pushes and opens a pull request into dev. It does **not** change the
`RELEASE_KEY` secret: builds check the key against the certificate committed in their own
branch, so the secret must switch together with the certificate. Merge the pull request, Start
release, and set the secret (the script prints the command) before building that release's
candidates; until that release merges into master, hotfix builds fail their key check (safely,
nothing is published), so avoid rotating while a hotfix is pending. Installed copies retire the
old key once a release signed with the new key is published. `-NoPublish` skips the reminder.

### Manual

Settings > Updates > Source:
- **GitHub Releases** (default): attach `update.json` and the zip to the latest release of
  `owner/repo`. Set the repo in Settings, or at build time with `LUCIS_ROVER_UPDATE_REPO`.
- **URL**: a web folder containing `update.json` (or the full `.json` URL). `url` in the
  manifest can be relative to that folder.
- **Folder**: a local or network folder with the same two files.

## Updating

The startup check modes are Manual, "Check at startup and tell me" (default), and
"Install automatically". Installation reads the package into bounded memory, verifies its
SHA-256 and signature, then creates a uniquely named, producer-owned staging directory.
Its exact file identities and body hashes are receipted before no-replace publication at
`app\<v>`. Existing version entries are never overwritten; use **Restart and switch** for an
already installed version. Unknown legacy downloads and `<v>.partial` folders are left alone.

Local manifests and packages use native snapshot readers. Remote reads use Windows curl's
raw stdout, with user curl configuration and writable output paths disabled. Up to three
fresh attempts share each request's deadline; partial response bytes never carry into the
next attempt. Unconfirmed capture, timeout and output-limit failures stop explicitly.
Manifests/API responses are limited to 16 MiB and compressed packages to 512 MiB. These
are update resource limits, not file-manager path-length limits.

Only after publication succeeds are the current settings backed up into the old version's
`config-backup\` and `current` switched. Backup failure leaves selection unchanged;
unconfirmed selection is reported explicitly. Published files remain available for review,
and installed-version rows refresh even when the returned operation failed. Automatic
installation opens the new version on the next start; **Restart now** starts it through the
launcher. Cleanup explanations remain available under **Version cleanup details**.

## Rollback

Settings > Updates lists the installed versions, marked current or failed to start. "Restart
and switch" makes the chosen version current. Its saved settings are restored on the next
start, through the `.restore-config` marker. "Versions to keep" (1–10, default 3) controls
pruning at startup. Only producer-receipted outputs are eligible for automatic cleanup;
unknown downloads, partial folders, edited files and untracked data are retained.

### Publication retries

Blocked native publication retries only the retained creator object's rename, never package
extraction or a user operation. Access/sharing/lock denials receive at most four requested
backoffs (10/20/40/80 ms); permanent failures remain explicit. Configuration replacements
recheck the loaded source hash and absence of recovery input before every retry. Version
directories and new recovery files still never replace existing destinations. This is not
an overall native-I/O deadline or arbitrary namespace compare-and-swap guarantee.

### Startup health acknowledgment

After its initial frames, an installed app creates `.started-ok` only when that name is
absent. Child lookup and no-replace creation use retained ordinary directory handles;
reparse points are not followed. Existing ordinary empty markers remain compatible and
need no write access. Nonempty files, hard-linked foreign data and nonordinary entries
are never truncated or replaced.

Health inspection is fallible. Before launch, an invalid/unreadable acknowledgment stops
with an explicit error, without starting an app, changing failure history or choosing a
fallback. Inspection/child-status uncertainty after dispatch also stops automatic fallback;
the original app may still be running. A directly started app retains acknowledgment
failures in **Settings > Updates**, independently of later check results.

Confirmed early exits without an acknowledgment still use the existing rollback policy;
the 45-second still-running allowance is unchanged. The marker is historical startup
bookkeeping, not an authenticated or per-launch health token. This does not provide
arbitrary namespace compare-and-swap or power-loss durability.

### Running versions and retirement

New packages include an exact UTF-8/no-BOM `version-lifecycle.txt` contract. The launcher
acquires a shared read lease and transfers actual lease handles into its suspended child
before allowing entry execution. The child retains those copies through its actual exit,
even when the launcher exits early. Installed app and helper entrypoints also retain their
own process-lifetime leases before configuration restoration, pipe connection or other work.
Startup requires no writes to the installation.

Pruning excludes the running and selected versions. Before removing any payload from
another version, cleanup verifies its producer receipt, lifecycle object and original app
identity/body, then acquires exclusive retirement access. An in-use or changed version is
preserved whole. Retirement intent is saved before the contract is durably marked retired;
late cooperating startup then fails explicitly instead of running with missing helpers.
Interrupted retirement is resumable even after the app executable has been removed.

The small retired marker and its directory remain, alongside any edited or untracked data.
Legacy/unreceipted versions without the verified protocol are never automatically pruned.
A new app/helper manually copied into an installed version folder needs its matching
contract; copying just its executable is not a supported package upgrade.
These guarantees require cooperating current clients. They do not authenticate deliberately
forged local receipts, constrain older destructive cleaners or provide crash-atomic process
creation, arbitrary namespace compare-and-swap or power-loss transactions.

### Configuration snapshots and interrupted restores

New backups use `config-backup\configuration-snapshot.json`. Top-level JSON configuration
files and pending recovery markers retain their exact bytes and native filenames; managed
recovery archives are not copied recursively into new snapshots. Bytes are base64-encoded,
not encrypted. Existing loose-file backups and empty legacy restore markers remain readable.
Previous snapshot files and overwritten current inputs are archived rather than deleted.

The restore request contains the selected snapshot, so a later backup cannot silently change
what it will restore. Every selected JSON file is checked before any current configuration is
changed. Restoration records its started state first; an interrupted request never
automatically replays. Completed files can form a partial prefix, and a crash can leave its
confirmed count unknown. This is not a multi-file atomic transaction or a power-loss guarantee.

**Settings > Updates** keeps an interrupted restore visible. **Retry restore and restart**
re-arms the original snapshot and preserves current inputs again before restoring.
**Keep current settings** archives the request without changing configuration; it does not
undo a prefix already restored. Normal close waits for the accepted choice's actual task exit.
App update checks, installation and switching pause until this choice is resolved.

Snapshots are bounded to 128 JSON files, 65 MiB per file and 256 MiB total raw data, with a
4,096-entry directory inspection cap. Unreadable/oversized inputs, linked entries, invalid
native names and unsupported snapshot/recovery formats stop explicitly without replacing
existing backups. These are configuration resource limits, not file-manager path-length limits.

## Run as administrator

Use the pane's `…` menu or the command palette ("Open a new window as administrator"). This
starts a second, elevated window through UAC, at the same folder. Its title ends with
"(Administrator)".
