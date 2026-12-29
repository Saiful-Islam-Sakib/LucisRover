# Goal 01: capability and state contract

Status: **complete (capability-contract foundation)**. Depends on: none.
Commit: `9cf9bde`. Verification: recorded below.

1. Inventory how rclone, WinFsp, Everything, Git, WSL and Windows Search are detected,
   how runtime readiness differs from installation, and where each feature is used.
   Include WSL-without-distro, Everything-installed-but-not-running, partially installed
   Cloud and failed detection. Preserve existing built-in search without external tools.
2. Define separate presence, installation-operation, runtime and feature-availability
   states. Do not equate missing, disabled, busy and failed.
3. Define effective requirements: cloud drive letters need both rclone and WinFsp;
   Everything search needs the engine and a loaded database; Git badges need Git; Linux
   files need WSL and a distro. Built-in search has no external requirement.
4. Record known acquisition sources and unresolved version/license/integrity checks before
   changing the release package. Keep detection and installer errors visible.

## Delivered foundation

- Added the UI-independent `lucis-rover-services::capabilities` model for `Unknown`,
  `Missing`, `Installed` and `Failed` presence; idle/installing/failed operations; runtime
  states; per-feature requirements; and effective availability. A disabled preference
  remains distinct from whether its prerequisites are installed or ready.
- Added conservative app detection mapping. An incomplete inventory is `Unknown`; a
  completed inventory with no component is `Missing`; a failed probe without a known
  executable is `Failed`. A known executable remains `Installed` even if reading its
  version fails.
- Applied the shared presence classification to the existing Components status/actions
  and missing-component install planning. An unverified or failed probe is not presented
  as absent and cannot trigger an installer. A known executable with an unreadable version
  is not offered a duplicate install/update.
- Added headless cases for missing/unknown/failed detection, installed-with-version-error,
  partial Cloud prerequisites, WSL without a distribution, stopped Everything, install
  operation states, disabled features and built-in search.

## Inventory and release boundary

This is an inventory of the current code, not a guarantee that every supported installation
layout is detected:

| Component | Current detection/readiness evidence | Acquisition and unresolved release checks |
|---|---|---|
| rclone | Searches the app's bundled tools, configured override, PATH, package-manager locations and common install directories; runs `rclone version`. Cloud drives also require WinFsp. | Packaged builds currently fetch the latest GitHub release in `scripts\package.ps1`; no pinned release or checksum/signature verification is implemented there. Existing component install/update uses WinGet `Rclone.Rclone`; exact redistribution/license review and artifact integrity policy remain before optional packaging. |
| WinFsp | Looks for its installed DLL using the existing registry/common-directory discovery and reads its file version. Cloud drive-letter support requires it together with rclone. | WinGet ID `WinFsp.WinFsp`. Driver installation/elevation and restart behavior remain installer/Settings work. Verify redistribution and package integrity before bundling or downloading. |
| Everything | Looks for `Everything.exe` in common machine/user install locations and reads its file version. The separate status query determines whether the engine is running and its database is loaded. | WinGet ID `voidtools.Everything`. The SDK is a client, not the indexer. Installer/download integrity and redistribution terms remain to be verified. |
| Git | Searches PATH and the common Program Files location, then runs `git --version`. | WinGet ID `Git.Git`. Installer/download integrity and redistribution terms remain to be verified. |
| WSL | Runs bounded `wsl.exe --version`; distribution enumeration is separate (`wsl.exe --list --quiet`). Linux file access also requires a usable distribution. | OS-provided; no WinGet package. The current version probe is limited: inbox WSL may not support `--version`, so it can produce an explicit failed/unverified result even when some WSL functionality exists. No silent OS feature or distro installation. |
| Windows Search | The platform adapter queries the `WSearch` service before using the SystemIndex COM provider. It is an OS service, not a separately bundled application. | No external download. Service/query failures remain distinct from an absent third-party executable. |

Exact versions are detected at runtime, not pinned in this goal. License/notice review and
per-artifact integrity policy are explicit release blockers for Goals 02, 05 and 06; no
binary is newly bundled or installed by this change.
*(superseded 2026-12-25: the rclone row is out of date. `scripts\package.ps1` now verifies the
release asset against rclone's signed `SHA256SUMS` with a pinned key (`b29d5ac`), and Settings
installs a missing rclone with the signed on-demand downloader in
`crates/lucis-rover/src/services/tools/rclone.rs`, not WinGet. WinGet `Rclone.Rclone` remains
only for updating a non-bundled rclone; a bundled copy updates with `rclone selfupdate`
(`services/tools/install.rs`). Goal 06 added the offline notices (`2fa060f`).)*

**Scope boundary:** setup's choices, persistent feature preferences, installer re-detection,
runtime toggles and Windows-setting behavior are not wired to this contract yet. Those
consumer integrations belong to Goals 02–04; this goal delivers their shared foundation and
updates the existing Components/install-planning consumers only.
*(superseded 2026-12-25: Goals 02-04 have since wired these consumers, in `b29d5ac` and
`54c8cab`.)*

**Verification:** `cargo test --locked --offline -p lucis-rover-services -p lucis-rover`
passes: app 727 passed / 10 ignored; services 86 passed / 1 ignored. Strict all-target
Clippy, formatting and `git diff --check` passed for the implementation.
