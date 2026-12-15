# Goal 02: installer choices and packaging

Status: **planned**. Depends on: 01. Commit: pending. Verification: pending.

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
