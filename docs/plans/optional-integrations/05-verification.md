# Goal 05: release and regression verification

Status: **planned**. Depends on: 02, 03, 04. Commit: pending. Verification: pending.

1. Verify install/repair/update/uninstall on disposable Windows environments for
   clean, already-equipped, partially-equipped and offline machines. Inspect the
   compiled installer tasks, checkboxes, component detection and actual artifacts.
   Uncheck each preselected option and confirm no install/download occurs.
2. Test accepted user-triggered installs with consent and isolated state: progress,
   admin prompts, failed/partial installs, restart needs, re-detection and feature
   enablement. Check that external applications and drivers stay owned by their
   original installers and aren't removed when Lucis Rover is uninstalled.
3. Run focused unit/integration suites, full locked workspace tests, strict Clippy,
   fmt, both renderer UI smoke, perf regression and hosted Checks/Regression.
   Record which real external installs, WSL mounts, cloud accounts and Bin operations
   were actually exercised; do not replace evidence with mocked results.
4. Update `docs\BUILDING.md`, `docs\UPDATES.md`, `docs\ARCHITECTURE.md`,
   `docs\PROGRESS.md` and applicable release/license notices with the exact delivery
   matrix and offline limitation. Include how to opt out, install later, disable
   without uninstalling, and resolve unsupported Windows capabilities.

Acceptance: all gates and recorded disposable setup scenarios pass; no default path
 silently installs unselected tools, mutates OS features from a visibility toggle,
 or silently converts ordinary Delete into permanent deletion.
