# Optional integrations: delivery and feature controls

Status: **in progress**. Goals 01-04 and 06 are implemented; live integration validation
and Goal 05 remain.
No third-party software or Windows feature was installed or changed on the shared host by
these optional-integration goals. The separately authorized disposable Sandbox runs installed
build prerequisites and an unsigned test payload; see Goal 05 for evidence and limitations.
Decisions: user responses on 2026-12-15. Track each goal by changing its own status,
recording its commit and verification there, and updating this index after completion.

## Agreed behavior

- Setup detects installed components before offering installation. An installed component's
  installation control is disabled; its Lucis Rover feature starts enabled. If a selected
  installation succeeds, enable its feature; if it fails, do not claim it is available.
- All three absent-component setup choices start selected: Everything, Git and Cloud.
  Users can unselect each. Setup does not install WSL. Everything and Git use on-demand
  downloads; Cloud is one choice that includes optional bundled rclone files and
  downloads/installs WinFsp when needed. Existing installations are not replaced.
- Everything's SDK is only a client of the separately running Everything indexer.
  The selected approach downloads the indexer on demand; the installer is **not**
  self-contained/offline for these selected options. Lucis Rover's own search remains usable.
- WinFsp requires a Windows driver installation/authorization. WSL is an OS feature and
  distro runtime, not an embeddable application. Settings offers an explicit Install WSL
  runtime action, but the WSL toggle changes only Lucis Rover visibility, never the OS.
  The Linux toggle controls only the sidebar; This PC, Command Palette and explicit Storage
  actions remain unchanged. It does not manage distributions.
- Settings exposes installation, detected status and enable/disable controls; a missing
  prerequisite disables its feature control and offers an install action where agreed.
  Windows Search, long-path warnings and Recycle Bin controls have app-only controls.
  WSL detection is read-only; the Linux toggle is sidebar visibility only and does not
  disable This PC, Command Palette or Storage/Linux mount actions. The existing separate
  system-wide long-path registry checkbox stays in setup.
- Older settings that lack `cloud_enabled` keep Cloud connections enabled, preserving
  previous behavior; `side_cloud` remains only a sidebar-visibility preference.
- Rename the existing "Use the Recycle Bin" switch to "Show Recycle Bin controls": hiding
  controls does not make normal Delete permanent. If recycling is unsupported, ask before
  falling back to permanent deletion and allow cancel. A separate permanent-delete
  confirmation preference defaults on and may be turned off by the user.
- Add Settings > About with the approved product description, app version/build identity,
  installed/bundled external application versions, author credit, third-party notices and
  preview-before-copy version/diagnostic information. Keep Updates in its current section;
  do not move or duplicate its controls. Goal 06 applied the approved Apache-2.0 license and
  generated offline dependency notices; production release verification remains Goal 05.
  The logo was supplied and shipped in `2515717` (executables, app window icon, installer,
  website and README), but Settings > About does not show it. Settings > About also has no
  project/support/issue links yet; the installer's Add/Remove Programs entry links to the
  public repository, issues and releases. The logo and links are added to About on
  `feature/about-logo-links` (`ffbecdd`), pending merge. See Goal 06 for the record.

Current boundary: the shared capability model and conservative presence classification
are in `crates\lucis-rover-services\src\capabilities.rs` and
`crates\lucis-rover\src\services\tools.rs`. The installer presents checked-by-default
choices for absent Everything, Git and Cloud prerequisites, detects existing tools,
bundles verified rclone only when selected and missing, and reports partial installation
results. Goal 03 adds read-only startup component detection, readiness-gated Settings
controls, effective Git/Everything/Windows Search behavior, a persisted Cloud enable
preference that retains active mounts, read-only WSL distribution status, and a signed on-demand
rclone installer. Owned tests cover the explicit Install action route without invoking an
installer; successful WinGet/UAC outcomes remain unexercised. The imported Sandbox logs cover
missing-WinGet failure handling, not successful external installations. Delete safety is
implemented with live Recycle Bin and Windows-setting validation deferred.
Goal 04 retains the sidebar-only Linux toggle; the Recycle Bin preference controls dedicated
Bin buttons rather than normal Delete behavior, with explicit confirmation and known-outcome
fallback. Focused fallback-state tests and the app suite pass. Goal 06 adds Settings > About
with build/component information, preview-before-copy diagnostics and offline notices;
Updates retains its existing page and update controls.

## Goal tracker

| Goal | Status | Depends on | Completion record |
|---|---|---|---|
| [01: capability and state contract](01-capabilities.md) | Complete (foundation) | None | See goal record |
| [02: installer choices and packaging](02-installer.md) | Implemented; partial Sandbox evidence in Goal 05 | 01 | See goal record |
| [03: Settings install and enablement](03-settings.md) | Implemented; live validation deferred | 01, 02 | See goal record |
| [04: Windows integration and delete safety](04-windows-delete.md) | Implemented; live Recycle Bin/Delete fallback confirmed by the owner 2026-12-25; live Windows-setting validation deferred | 01, 03 | See goal record |
| [06: About and software information](06-about.md) | Complete; release gate pending | 01, 03 | `2fa060f`; see goal record |
| [05: release and regression verification](05-verification.md) | In progress; partial Sandbox evidence, remaining live scenarios blocked | 02, 03, 04, 06 | Pending; see evidence assessment |

Goal 06 was added after the original plan; Goal 05 remains the final verification gate.
Goals 04 and 06 have no dependency on each other.

Implement one goal at a time, keeping relevant tests, formatting and strict Clippy green.
Record exact results and limitations in the relevant goal and `docs\PROGRESS.md`.
No live installation, registry edit, credential, service or system-feature action is
authorized by writing this plan; exercise those only with separately agreed test scope.
