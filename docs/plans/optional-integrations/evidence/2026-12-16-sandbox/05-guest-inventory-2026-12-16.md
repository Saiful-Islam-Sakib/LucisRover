# Goal 05 evidence: initial Windows Sandbox guest inventory (2026-12-16)

Captured read-only before any change. Status: inventory only; no installer scenario run yet.

## Isolation checks

- User `WDAGUtilityAccount`, computer `06C74EDF-8C09-4`, `Win32_ComputerSystem.Model` = Virtual Machine,
  Windows 11 Enterprise, `C:` only (no extra drives, no SMB mappings, no `net use` entries).
- `C:\source\LucisRover` is a guest-local copy (docs\PROGRESS.md last write 13:43 today).
  `C:\Users\WDAGUtilityAccount\Desktop\source` holds many unrelated host project folders and its
  `LucisRover\docs\PROGRESS.md` has a different timestamp (02:58). It is treated as a
  **mapped host folder: never written to**. Mapping is inferred, not proven by a platform API.
- Hyper-V guest services `vmicheartbeat` and `vmicshutdown` present.

## Installed prerequisites (initial)

| Item | State |
| --- | --- |
| Node.js | 22.24.0 at `C:\Program Files\nodejs` (npm 12.2.3) |
| Copilot CLI bootstrap | GitHub Copilot CLI 1.0.127 at `%APPDATA%\npm\copilot.ps1` (npm global) |
| Microsoft Edge / WebView2 | 159.0.4402.55 |
| Sublime Text | present (Uninstall entry, no version) |
| git, Rust/cargo, Python, gh, winget, choco, Inno Setup (`iscc`), pwsh | not found |
| WSL | `wsl.exe` stub present, WSL **not installed** |
| Optional Windows features | `Get-WindowsOptionalFeature` failed (0x800f0831); not enumerated |

## Consequences

- No Rust toolchain or Inno Setup: a real installer cannot be built in this guest without
  installing them or importing a prebuilt, unsigned test installer.
- Offline, WSL-mount and cloud-account scenarios cannot be genuinely exercised until prerequisites
  or network conditions are arranged; they must be recorded as blocked, not simulated.
