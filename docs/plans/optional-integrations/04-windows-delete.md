# Goal 04: Windows integration and Delete safety

Status: **implemented; live Recycle Bin/Delete fallback validation confirmed by the owner on
2026-12-25; live Windows-setting validation deferred**. Depends on: 01, 03. Commit: `54c8cab`.
Verification: 745 app tests passed / 10 ignored; strict app Clippy, build, formatting,
whitespace check and 12-scene glow/wgpu UI smoke passed. No live Recycle Bin or system
setting action was performed.

1. Keep Windows Search enable/disable app-only and preserve independent built-in search.
  WSL detection/status stays read-only. Per the user's decision, the Linux toggle controls
  sidebar visibility only; do not add a global WSL switch or let that toggle change This
  PC, Command Palette or Storage/Linux mount actions. WSL installation remains explicit.
2. Expose a preference for the one-time warning when Windows long-path support is off.
    The warning never changes file access, truncates paths or revokes existing native
    long-path support. Keep the separate system-wide Windows setting/action clearly labeled.
3. Replace "Use the Recycle Bin" with "Show Recycle Bin controls." Off hides the dedicated
    Bin actions in Find Duplicates and Disk Usage; the ordinary Delete action still tries to
    recycle. Keep "Confirm before deleting" (recycling) distinct from a new, default-on
    "Confirm permanent deletion" preference. Explicit permanent Delete follows the latter.
4. If normal Delete cannot recycle all selected items, offer a clear permanent-delete
    fallback with cancel. Include only known-unrecycled remaining paths; exclude confirmed
    receipts and any paths with uncertain or overlapping effects. Never treat a missing or
    uncertain Bin receipt as success. The fallback always requires explicit approval,
    regardless of the separate permanent-delete confirmation preference.

 Acceptance: simulated Bin-available/unavailable/partial paths, explicit permanent
 Delete, fallback cancel and disabled-control cases retain correct bytes, receipts,
 warnings and guarded Undo policy. Windows Search tests assert app-only effects; WSL
 tests assert read-only discovery and sidebar-only visibility, with This PC, Command
 Palette and Storage availability unchanged. Long-path tests preserve exact native names
 and existing operation safety. Live Recycle Bin and Windows-setting validation is deferred.
 *(superseded 2026-12-25: live Recycle Bin/Delete fallback validation was confirmed by the owner;
 Windows-setting validation remains deferred.)*
