# Goal 03: Settings installation and enablement

Status: **implemented; live validation deferred**. Depends on: 01, 02. Commit: `54c8cab`.

Implemented so far:

- Startup performs a read-only component check. Settings reports Everything/Git/rclone/
  WinFsp/WSL and Windows Search status; Components can explicitly recheck and install
  missing prerequisites. Opening Settings never starts an installer.
- Git, Everything, Cloud and Linux controls are disabled when their prerequisites are
  missing or unverified, without changing saved preferences. Search uses effective
  readiness for Everything and Windows Search; Git badges/status are readiness-gated.
- Cloud has a separate persisted enable switch. Turning it off blocks new and automatic
  connections without disconnecting mounted drives; enabling it resumes eligible work.
- Existing settings without `cloud_enabled` retain previous behavior: Cloud connections
  remain enabled, independent of the legacy `side_cloud` visibility preference.
- WSL status distinguishes runtime detection from distribution discovery, including a
  missing/unverified runtime, discovery failure, installed runtime without a distribution,
  and detected distributions. The app does not install a distro or change WSL settings
  implicitly.
- The Linux Settings toggle controls sidebar visibility only; This PC, Command Palette and
  explicit Storage actions remain available.
- Missing rclone now downloads the stable Windows release on demand, verifies its signed
  checksum manifest with the pinned key, extracts bounded expected files and publishes
  without replacing existing app-managed files.

Validation: **742 app tests pass / 10 ignored**; strict app all-target Clippy, app build,
formatting and whitespace checks pass. The 12-scene UI smoke passed on both glow and wgpu;
a fresh Settings scene also passes on glow. Headless egui tests verify that unavailable
toggles preserve preferences across readiness changes, page rendering starts no installer,
and only an explicit enabled Install click emits the typed action. No Install action was
selected in the native smoke.

1. Show detected version, installed/running/ready/error state and required prerequisites
   for Everything, Git, rclone/WinFsp Cloud and WSL. Offer Install for missing components
   through the agreed flow: download Everything/Git/WinFsp, use the packaged rclone
   artifact for Cloud, and an explicit Install WSL runtime action. Do not install a distro,
   modify a WSL configuration or toggle the Windows feature as a side effect of visibility.
2. Disable each feature's enable control when its required component is absent. Leave
   the missing state visible with a way to install; after confirmed installation refresh
   readiness and enable the feature. An installed component may be enabled/disabled in
   Lucis Rover without uninstalling it. Reflect external additions/removals and failures
   without overwriting the user's saved preference.
3. Make the existing Everything Search, Windows Search, Git, cloud and WSL entry points
   honor the effective setting; preserve the app's own name/content search. Installed
   but stopped Everything is not misreported as missing, and IPC errors are explicit.
   WSL enabled without a distro shows a useful status, not an empty success.
4. Keep accepted install tasks owned through exit and closing, with no background
   install from merely opening Settings. Keep feature preferences in protected config
   storage; migration of existing preferences must not silently enable a previously
   disabled external integration.

Acceptance: Settings tests cover absent toggle disabled + Install action, confirmed
 install enabling, failure retaining a disabled toggle, restart, uninstall/out-of-band
 change, partial Cloud prerequisites and stopped Everything. Assert no unintended
 system install or feature changes when users only change app preferences.

Live validation is deferred: no actual installer, UAC, WSL distribution installation,
account, credential or mount action was exercised. The interactive Install action is tested
as an owned UI outcome only; its external effect remains unverified.
