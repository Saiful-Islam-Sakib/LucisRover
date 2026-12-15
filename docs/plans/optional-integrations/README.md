# Optional integrations: delivery and feature controls

Status: **in progress**. Goal 01's capability-contract foundation and Goal 02's installer
implementation are complete; feature-toggle, Windows-integration and About changes remain.
No third-party software or Windows feature has been installed or changed by this work.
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
  It does not manage distributions.
- Settings exposes installation, detected status and enable/disable controls; a missing
  prerequisite disables its feature control and offers an install action where agreed.
  Windows Search, WSL, long-path warnings and Recycle Bin controls have app-only controls.
  The existing separate system-wide long-path registry checkbox stays in setup.
- Rename the existing "Use the Recycle Bin" switch to "Show Recycle Bin controls": hiding
  controls does not make normal Delete permanent. If recycling is unsupported, ask before
  falling back to permanent deletion and allow cancel. A separate permanent-delete
  confirmation preference defaults on and may be turned off by the user.
- Add Settings > About with the approved product description, app version/build identity,
  installed/bundled external application versions, author credit, third-party notices and
  preview-before-copy version/diagnostic information. Keep Updates in its current section;
  do not move or duplicate its controls. Apache-2.0 is selected for Lucis Rover's original
  code; applying the license and checking redistribution obligations remain implementation
  work. Copyright text, the supplied logo and project/support/issue links are deferred
  decisions; ask the user before filling them in. See Goal 06 for exact approved copy.

Current boundary after Goals 01-02: the shared capability model and conservative presence
classification are in `crates\lucis-rover-services\src\capabilities.rs` and
`crates\lucis-rover\src\services\tools.rs`. The installer now presents checked-by-default
choices for absent Everything, Git and Cloud prerequisites, detects existing tools,
bundles verified rclone only when selected and missing, and reports partial installation
results. The release workflow compiles the installer with stand-in payloads and checks the
packaging verification helpers. Interactive WinGet/UAC outcomes have not been exercised.
Feature availability/toggles in Settings, Delete safety, Windows integrations and About
remain open. Settings > Behavior still makes Delete permanent when "Use the Recycle Bin"
is off. There is no Settings > About page; Updates already displays the app version and
owns update controls.

## Goal tracker

| Goal | Status | Depends on | Completion record |
|---|---|---|---|
| [01: capability and state contract](01-capabilities.md) | Complete (foundation) | None | See goal record |
| [02: installer choices and packaging](02-installer.md) | Implemented; live validation deferred | 01 | See goal record |
| [03: Settings install and enablement](03-settings.md) | Planned | 01, 02 | Pending |
| [04: Windows integration and delete safety](04-windows-delete.md) | Planned | 01, 03 | Pending |
| [06: About and software information](06-about.md) | Planned; branding items deferred | 01, 03 | Pending |
| [05: release and regression verification](05-verification.md) | Planned | 02, 03, 04, 06 | Pending |

Goal 06 was added after the original plan; Goal 05 remains the final verification gate.
Goals 04 and 06 have no dependency on each other.

Implement one goal at a time, keeping relevant tests, formatting and strict Clippy green.
Record exact results and limitations in the relevant goal and `docs\PROGRESS.md`.
No live installation, registry edit, credential, service or system-feature action is
authorized by writing this plan; exercise those only with separately agreed test scope.
