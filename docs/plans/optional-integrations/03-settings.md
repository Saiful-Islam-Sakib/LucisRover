# Goal 03: Settings installation and enablement

Status: **planned**. Depends on: 01, 02. Commit: pending. Verification: pending.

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
