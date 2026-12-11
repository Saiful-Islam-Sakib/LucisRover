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