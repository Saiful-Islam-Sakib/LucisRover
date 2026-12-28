# Publishing to WinGet

Status: **prepared, not published.** The owner will submit the first version once the app is
far enough along. Until then the README offers the setup download only.

Release binaries are not Authenticode-signed (SignPath is not being pursued for now). WinGet
checks the installer against the SHA-256 in its manifest, and installs through it don't carry a
browser download's "mark of the web", so Windows normally shows no SmartScreen prompt. Check
this on the first published version in a clean VM before saying so in the README.

## What's in the repository

| File | Purpose |
|---|---|
| `packaging/winget/*.yaml` | Manifest templates (schema 1.9): package `SaifulIslamSakib.LucisRover`, Inno Setup installer, per-user scope, Apps & features entry `{6F1C2B9E-3D4A-4C8E-9B7F-2A5D8E1C4B60}_is1`. |
| `scripts/winget-manifest.ps1` | Fills the templates for a published (non-pre-release) version from its `SHA256SUMS.txt` into `dist\winget\<version>`, then runs `winget validate`. |

Notes on the manifest:

- `Scope: user` matches setup's default (`PrivilegesRequired=lowest`). WinGet runs Inno Setup
  silently, and silent setup installs no optional software (see `installer/lucis-rover.iss`).
- The app updates itself. The launcher rewrites the Apps & features version after an in-app
  update (`lucis-rover-launcher/src/uninstall_entry.rs`), so `winget list` and `winget upgrade`
  see the version that's really installed.
- The package identifier can still change before the first submission; after it, it can't.

## First submission (manual, owner only)

1. Publish the release normally (merge the release PR into `master`).
2. `./scripts/winget-manifest.ps1 -Version x.y.z` and read the three files it writes.
3. In a clean VM: `winget settings --enable LocalManifestFiles`, then
   `winget install --manifest dist\winget\x.y.z`. Check that setup runs silently, the app starts, and
   no SmartScreen prompt appears. Then `winget uninstall SaifulIslamSakib.LucisRover`.
4. Submit with `wingetcreate submit dist\winget\x.y.z` (or fork `microsoft/winget-pkgs` and open
   a PR adding `manifests/s/SaifulIslamSakib/LucisRover/x.y.z/`). Microsoft's validation installs
   it and scans it; answer any review comments on that PR.
5. After it's merged, switch the README and `website/download.html` to recommend
   `winget install SaifulIslamSakib.LucisRover` first, with the setup download as the alternative.

## Later versions

Once the package exists, each final release can be submitted with
`wingetcreate update SaifulIslamSakib.LucisRover --version x.y.z --urls <setup URL> --submit`,
or the same step in the release workflow with a token saved as a repository secret. That
automation isn't added yet; add it after the first submission is accepted.
