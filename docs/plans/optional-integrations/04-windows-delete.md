# Goal 04: Windows integration and Delete safety

Status: **planned**. Depends on: 01, 03. Commit: pending. Verification: pending.

1. Add detection/status and app-only enable/disable for Windows Search and WSL browsing/
   Linux mounting. Turning either off stops Lucis Rover using that source without
   disabling a Windows service or changing WSL settings. Preserve independent built-in
   search and normal filesystem navigation. WSL install remains an explicit Settings
   action, distinct from visibility.
2. Expose a long-path warning preference (warning-only, never changes file access,
   truncates paths or revokes the existing native long-path support). Keep the separate
   optional system-wide setup checkbox; label clearly which control changes Windows.
3. Replace "Use the Recycle Bin" with "Show Recycle Bin controls." Off only hides
   Bin-specific controls; normal Delete still tries to recycle. Keep the existing
   "Confirm before deleting" recycle preference distinct from a new, default-on
   "Confirm permanent deletion" preference. Explicit permanent Delete follows that
   new preference.
4. If normal Delete cannot recycle all selected items, offer a clear permanent-delete
   fallback with cancel, no silent data loss and accurate per-item outcomes. Never
   interpret a missing/uncertain Bin receipt as successful recycling. Require the
   explicit fallback decision even if the separate confirmation preference is off.

Acceptance: real/simulated Bin-available/unavailable/partial paths, explicit permanent
 Delete, fallback cancel and disabled-control cases retain correct bytes, receipts,
 warnings and guarded Undo policy. Search and WSL toggle tests assert app-only effects;
 long-path tests preserve exact native names and existing operation safety.
