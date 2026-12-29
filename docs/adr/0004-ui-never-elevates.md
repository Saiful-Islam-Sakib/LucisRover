# 0004. The UI never elevates; a validated helper does

Status: accepted

## Context
Disk, mount and MFT operations need administrator rights. Elevating the whole UI would expose
plugins, previews and file parsing to an elevated process.

## Decision
A separate `lucis-rover-helper` starts on demand through UAC. The app creates a one-use, random,
local-only pipe first, verifies the connecting process, and sends typed, versioned, allow-listed
requests with bounded frames. The helper revalidates every target.

## Consequences
Every privileged feature needs a protocol message and helper-side validation. Unknown outcomes
(lost acknowledgment) are reported as uncertain and never replayed automatically.

Note (2026-12-25): privileged operations (mount points, WSL disks, MFT reads, drive health and
disk management) still go only through the helper. The one accepted exception is the user
command "Open a new window as administrator" (`Cmd::RunAsAdmin` in `commands.rs` →
`app/lifecycle.rs` → `services/external_launch.rs` → `platform::desktop::relaunch_elevated`),
which relaunches the whole UI elevated at the user's explicit request.
