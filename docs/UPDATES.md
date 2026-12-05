# Installing, updating and rolling back

## Install layout

The Inno Setup installer (`installer/myproject.iss`) installs per user to
`%LOCALAPPDATA%\Programs\myProject` (or Program Files when run for all users):

```
myProject.exe            launcher (crates/myproject-launcher)
versions.json            {"current": "0.1.0", "bad": []}
app\<version>\           myproject.exe, myproject-helper.exe, config-backup\
tools\rclone.exe         bundled
```

The launcher starts `app\<current>\myproject.exe`. If that version fails to start (it
never writes `.started-ok`), it is added to `bad` and the newest good version is started
instead, with a message box explaining why.

## Third-party tools

| Tool | Used for | How it gets installed |
|---|---|---|
| rclone | Cloud connections | Bundled in `tools\` |
| WinFsp | Cloud drive letters | Installer checkbox or Settings > Components (winget) |
| Everything | Instant search | Installer checkbox or Settings > Components (winget) |
| Git | Git status badges | Installer checkbox or Settings > Components (winget) |
| WSL | Linux files and partitions | Installer checkbox or Settings > Components (`wsl --install`, UAC) |

Settings > Components shows what is found, the version, and Install/Update buttons.

## Signing keys (two levels)

The setup follows the pattern used by The Update Framework (TUF): an offline root key vouches
for an online release key, so a leaked release key can be replaced without breaking installed
copies.

| Key | Private half | Public half | Used for |
|---|---|---|---|
| Root | `%USERPROFILE%\.myproject\root.key`. Move it **offline** and keep a backup. | `crates\myproject\update-key.pub`, built into the app | Certifying release keys only |
| Release #N | `%USERPROFILE%\.myproject\release.key`, and the GitHub secret `RELEASE_KEY` | `release\release-key.pub` + `release\release-cert.json` (committed) | Signing every package |

`scripts\release-key.ps1`:
- **First run:** creates the root key and release key #1.
- **Every later run:** rotates the release key. It makes key #N+1 and certifies it with the
  root key, which must be present for this step. The old key is kept as `release-<N>.key`.
  Commit the new `release\` files, then update the GitHub secret.

`update.json` carries the certificate (`release_key: {serial, key, signature}`). The app:
1. checks that the built-in root key signed the certificate (`"myProject release key\n<N>\n<key>"`);
2. checks that the release key signed the package;
3. records the highest key number it has seen in `<install>\trust.json`, and from then on
   refuses lower numbers. This happens at every update check, not only on install, so
   rotating also retires a leaked key on copies that are already up to date. Every version
   in the install shares the file, so rolling back doesn't revive a retired key.

A manifest without a certificate must be signed by the root key itself, which is useful in an
emergency.

**If the release key leaks:** run `release-key.ps1` (it needs the root key), commit, update the
secret, and publish a release. Installed copies refuse the old key as soon as they check for
updates.
**If the root key leaks or is lost:** installed copies can't be moved to a new root key. Users
must install a build with a new `update-key.pub`. Guard the root key accordingly.

Builds with an empty `update-key.pub` refuse every update. Debug builds also accept the
`MYPROJECT_UPDATE_KEY` environment variable as the root key, for tests.

## Building a release

1. Bump `version` in `crates/myproject/Cargo.toml`.
2. Run `scripts\package.ps1`. Options: `-KeyFile <path>`, and `-SkipInstaller` to skip the
   Inno Setup step. This requires Inno Setup 6 (`winget install JRSoftware.InnoSetup`).

Output in `dist\`:
- `myProject-<v>-setup.exe`: the installer.
- `myproject-<v>.zip`: the update package. Its root contains `myproject.exe` and
  `myproject-helper.exe`.
- `update.json`: `{version, notes, url, sha256, signature, release_key}`. The signature is
  Ed25519 over `"myProject update\n<version>\n<sha256>"`, made with the release key.
  `release_key` is copied from `release\release-cert.json`.

Release notes: `scripts\package.ps1 -Notes notes.txt`.

## Publishing

### Automatic (GitHub Actions)

`.github/workflows/release.yml` builds, signs and publishes a GitHub release when a version tag
is pushed. It also sets `MYPROJECT_UPDATE_REPO` to the repository, so the app's default update
source is that repository and nobody needs to set it in Settings.

One-time setup:
1. Push the project to GitHub.
2. Add the **release** private key (never the root key) as a repository secret, from the PC that has it:
   `Get-Content $env:USERPROFILE\.myproject\release.key -Raw | gh secret set RELEASE_KEY`
   (or Settings > Secrets and variables > Actions > New secret, named `RELEASE_KEY`, with the
   file's contents as the value). After that, no other PC needs a copy of the release key.

Each release:
1. Bump `version` in `crates/myproject/Cargo.toml` and commit.
2. Optional: write release notes in `docs/release-notes/v<version>.md`. They are used for both
   the release page and the in-app update notes. Without the file, GitHub generates the notes.
3. `git tag v<version>; git push origin v<version>`. The tag must match the Cargo version.

### Manual

Settings > Updates > Source:
- **GitHub Releases** (default): attach `update.json` and the zip to the latest release of
  `owner/repo`. Set the repo in Settings, or at build time with `MYPROJECT_UPDATE_REPO`.
- **URL**: a web folder containing `update.json` (or the full `.json` URL). `url` in the
  manifest can be relative to that folder.
- **Folder**: a local or network folder with the same two files.

## Updating

The startup check modes are Manual, "Check at startup and tell me" (default), and
"Install automatically". Install downloads the package with curl, checks the SHA-256 and the
signature, and extracts it into `app\<v>.partial`, which is then renamed to `app\<v>`. The
current settings are backed up into the old version's `config-backup\`, `current` is
switched, and the app restarts through the launcher.

## Rollback

Settings > Updates lists the installed versions, marked current or failed to start. "Restart
and switch" makes the chosen version current. Its saved settings are restored on the next
start, through the `.restore-config` marker. "Versions to keep" (1–10, default 3) controls
pruning at startup. Leftover downloads and `*.partial` folders are cleaned up at the same time.

## Run as administrator

Use the pane's `…` menu or the command palette ("Open a new window as administrator"). This
starts a second, elevated window through UAC, at the same folder. Its title ends with
"(Administrator)".
