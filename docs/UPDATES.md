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

## Release key (one time)

```powershell
scripts\release-key.ps1
```

This writes the private key to `%USERPROFILE%\.myproject\release.key`, readable only by you.
Back it up somewhere safe. The public key goes to `crates\myproject\update-key.pub`; commit that
file. Builds with an empty `update-key.pub` refuse every update. Debug builds also accept the
`MYPROJECT_UPDATE_KEY` environment variable, for tests.

## Building a release

1. Bump `version` in `crates/myproject/Cargo.toml`.
2. Run `scripts\package.ps1`. Options: `-KeyFile <path>`, and `-SkipInstaller` to skip the
   Inno Setup step. This requires Inno Setup 6 (`winget install JRSoftware.InnoSetup`).

Output in `dist\`:
- `myProject-<v>-setup.exe`: the installer.
- `myproject-<v>.zip`: the update package. Its root contains `myproject.exe` and
  `myproject-helper.exe`.
- `update.json`: `{version, notes, url, sha256, signature}`. The signature is Ed25519 over
  `"myProject update\n<version>\n<sha256>"`.

Release notes: `scripts\package.ps1 -Notes notes.txt`.

## Publishing

### Automatic (GitHub Actions)

`.github/workflows/release.yml` builds, signs and publishes a GitHub release when a version tag
is pushed. It also sets `MYPROJECT_UPDATE_REPO` to the repository, so the app's default update
source is that repository and nobody needs to set it in Settings.

One-time setup:
1. Push the project to GitHub.
2. Add the private key as a repository secret, from the PC that has the key:
   `Get-Content $env:USERPROFILE\.myproject\release.key -Raw | gh secret set RELEASE_KEY`
   (or Settings > Secrets and variables > Actions > New secret, named `RELEASE_KEY`, with the
   file's contents as the value). After that, no other PC needs a copy of the key. Keep one
   offline backup anyway.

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
