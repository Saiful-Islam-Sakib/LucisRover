# Goal 01: capability and state contract

Status: **planned**. Depends on: none. Commit: pending. Verification: pending.

1. Inventory how rclone, WinFsp, Everything, Git, WSL and Windows Search are detected,
   how runtime readiness differs from installation, and where each feature is used.
   Include WSL-without-distro, Everything-installed-but-not-running, partially installed
   Cloud and failed detection. Preserve existing built-in search without external tools.
2. Define separate detected/installing/installed/ready/error and enabled-preference
   states. Do not equate missing, disabled, busy and failed. Keep settings stable across
   restart and refresh detection after installers return. Account for an external install
   or removal while the app or setup is running.
3. Define effective capability checks: cloud drive letters need both rclone and WinFsp;
   Everything IPC needs the engine available/running; Git badges need Git; Linux browsing
   needs WSL and a distro. A disabled feature must not launch its external backend.
   Detection does not change Windows settings or silently install software.
4. Record source, version, license notices and integrity-validation strategy for each
   downloaded/bundled artifact before changing the release package. Keep errors visible.

Acceptance: headless tests cover presence, absence, partial prerequisites, unreadable/
failed detection, stopped processes, stale state, and re-detection. The contract is used
by setup and Settings rather than duplicating inconsistent capability rules.
