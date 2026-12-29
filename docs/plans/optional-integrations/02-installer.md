# Goal 02: installer choices and packaging

Status: **implemented; live installation-flow validation deferred**. Depends on: 01.
Commit: `b29d5ac` (hardened in `033324d`). Verification: `scripts\test-installer.ps1` passed.

1. Detect existing Everything, Git, rclone and WinFsp before setup choices are shown.
   Disable installation of anything already present; do not upgrade/reconfigure it.
   Offer absent Everything, Git and Cloud preselected, individually deselectable.
   Cloud is one choice: include rclone from the staged package only if needed and
   download/install WinFsp if needed. WSL is not offered for installation in setup.
2. Make `scripts\package.ps1` and `installer\lucis-rover.iss` support optional rclone
   files. Preserve existing installations across repair, side-by-side app updates and
   uninstallation; never delete externally installed files. Include redistribution
   notices for any bundled files. Avoid treating the update ZIP as an installer of
   missing optional tools without an explicit user choice.
3. For selected Everything/Git/WinFsp downloads, use documented sources with checked
   installer identity/integrity, explicit permissions and bounded failure reporting.
   Distinguish a missing network/winget from success. A preselected box is visible
   before installation and can be unchecked. Admin requests and restart requirements
   are explained before starting; no automatic retry after uncertain effects.
4. On completion, re-detect the component. Enable a feature only on confirmed
   availability; show partial/failure diagnostics and a recovery path otherwise.
   Keep the existing independent long-path Windows registry checkbox, unchecked
   and only offered when the system setting is off.

Acceptance: Inno compile with owned stand-in payloads, and installer tests for each
present/absent/partial/offline/failed choice. Verify deselection does not download,
present installs are untouched, and interrupted installs cannot produce enabled-but-
missing features. Test installation side effects only with explicit disposable scope.

Implementation record:

- Setup detects Everything, Git, rclone and WinFsp before enabling optional tasks.
  Missing, verifiable components are preselected; detected or unverified components
  are disabled. Silent setup never installs optional software. WSL is not offered.
- The Cloud choice stages only a missing rclone binary; its MIT notice is installed
  only with that binary. Existing tool files are never overwritten or removed by
  uninstall. WinGet installs use exact package IDs and the explicit `winget` source;
  outcomes are re-detected and failures/partial results are reported without retry.
- `scripts\package.ps1` verifies rclone's release asset against the pinned signing
  key and signed checksum, checks the upstream MIT notice, and bounds downloaded
  payload sizes. The release workflow checks GnuPG before packaging.
- `scripts\test-installer.ps1` checks the installer/package invariants, exercises
  valid and wrong signing identities, missing checksum and altered-archive rejection,
  GnuPG fallback path resolution, and compiles Inno with owned stand-in files.
- The interactive installer was not run: absent/present/offline/partial WinGet flows,
  UAC, actual installed-file preservation and reboot behavior remain unverified. The
  script compile and pure packaging checks do not substitute for a disposable Windows
  VM integration run.
