# Goal 05: release and regression verification

Status: **in progress**. Depends on: 02, 03, 04, 06. Completion commit: pending.

## Verification status (2026-12-16)

- On `42a9fcb`, hosted Checks and the Regression performance job passed. The UI job failed
  because the runner realized a 1024x760 viewport while the smoke expected 1200x760.
  `scripts/ui-smoke.ps1` now accepts a checked `-Viewport`, and the hosted workflow requests
  1024x760. On `4146b72`, hosted Checks run `49642857751` and Regression run `49642857676`
  both passed. The uploaded wgpu reports confirm all 14 scenes were idle/stable at 1024x760,
  with About-narrow at 640x400.
- Local gates pass: formatting; strict all-target workspace Clippy; locked workspace build;
  locked workspace tests (**1,326 passed, zero failed, 16 ignored**); all 14 UI scenes on both
  glow and wgpu at 1024x760; and the 100,000-entry performance gate (100,001 records in 237 ms,
  37/83 ms cache write/read, query plus sort 80 ms). These are local results, not hosted or
  release-build guarantees.
- `scripts/test-installer.ps1` passes with a compiled stand-in installer. Its source contract
  checks now cover first-visit selection of missing prerequisites, disabled installed/unknown
  components, the combined Cloud choice and silent-install opt-out. The update ZIP fixture
  retains exact project and dependency-notice hashes. This does not execute the installer.
- `BUILDING.md`, `UPDATES.md`, `ARCHITECTURE.md`, `PERF.md` and `PROGRESS.md` document the
  optional-component, delivery and offline-notice behavior. No production package was signed.
- Still unverified: interactive checkbox/consent behavior and real install, repair, update,
  uninstall, optional-installer failure and installed-component inventory scenarios. These
  require a disposable Windows environment; no such changes were run on the shared host.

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
5. Verify Settings > About against the running build and the actual installed component
   inventory. Check offline license notices in the installer/update/portable artifacts,
   resolved copyright/branding decisions, safe preview-before-copy behavior and unchanged
   Updates placement/actions. Do not claim licensing review complete from Cargo metadata alone.

Acceptance: all gates and recorded disposable setup scenarios pass; no default path
 silently installs unselected tools, mutates OS features from a visibility toggle,
 or silently converts ordinary Delete into permanent deletion.
