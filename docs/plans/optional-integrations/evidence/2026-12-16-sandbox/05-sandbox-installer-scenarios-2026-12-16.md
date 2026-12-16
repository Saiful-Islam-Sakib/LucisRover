# Goal 05 evidence: Windows Sandbox installer scenarios (2026-12-16)

Guest: see `05-guest-inventory-2026-12-16.md`. Logs are in the guest at `C:\test\logs\` and must be exported
(see the export step) before the Sandbox closes. All installers are **unsigned test builds**; no production key
was used and `scripts\package.ps1`/`release-key.ps1` were not run (they modify repo keys / push).

## Build provenance (genuine)

- Rust 1.100.1 `x86_64-pc-windows-gnu` via rustup-init (download unsigned); WinLibs GCC 16.2.0 UCRT (SHA-256 matched the
  published `.sha256`); Inno Setup 6.7.4 (Authenticode valid).
- `cargo build --workspace --locked --release -j 1` succeeded in 32m27s. Parallel jobs failed with out-of-memory
  (4 GB guest RAM); this is an environment limit, not a product defect.
- Payload staged by hand into `C:\test\stage` (launcher, app, helper, LICENSE/NOTICE/THIRD-PARTY-NOTICES,
  version-lifecycle.txt) mirroring `package.ps1`; installer compiled with ISCC `/DAppVersion=0.1.0`:
  `LucisRover-0.1.0-setup.exe` SHA-256 `E3F796435AD833D5AB418D601442A05451CC61541A55B169FE3931C1DECC2115`.
- **Deviation:** rclone v1.76.1 was staged by SHA-256 against the same release's `SHA256SUMS` (match), **not** GnuPG
  signature verification, and its README stood in for `rclone-LICENSE.txt`. The 0.1.1 installer reuses the 0.1.0 binaries
  (version bump only).

## Results

| # | Scenario | Kind | Result |
| --- | --- | --- | --- |
| S1 | Clean machine, `/VERYSILENT`, per-user | Exercised (real installer) | Exit 0. 10 files under `%LOCALAPPDATA%\Programs\LucisRover`, Uninstall entry created. Log: "Silent setup does not install optional software without visible user choices." No Git/Everything/WinFsp/rclone appeared. |
| S2 | Repair: delete launcher + helper, rerun same installer | Exercised | Exit 0. Both files restored (sizes match); `versions.json` current 0.1.0. |
| S3 | Update 0.1.0 -> 0.1.1 over existing install | Exercised (stand-in binaries) | Exit 0. `app\0.1.0` and `app\0.1.1` side by side; `versions.json` current 0.1.1; Uninstall entry 0.1.1. In-app signed-update download not exercised. |
| S4 | Uninstall via `unins000.exe /VERYSILENT` | Exercised | Exit 0. Uninstall entry removed, program files removed; foreign `user-marker.txt` left in place (directory not deleted). No external tools existed to preserve in this run. |
| S5 | Interactive wizard, human-clicked (user in guest window; selections not recorded by me) | Exercised, **manual**, administrative install | Install went to `C:\Program Files\LucisRover` (elevated user), Start Menu + public desktop shortcuts, rclone staged. Log (`s5-wizard.log`): Everything, Git, WinFsp each "Windows Package Manager was not found. The component was not installed."; Cloud "partial"; Lucis Rover stayed installed and "Setup did not retry them". Genuine failed/partial optional install (no winget in guest); no external software installed. Task selections themselves are inferred from the log, not observed. |
| S5b | Uninstall of the admin install | Exercised | Exit 0. App files and both shortcuts removed. `tools\rclone.exe` and `rclone-LICENSE.txt` intentionally remain (`uninsneveruninstall` in `installer\lucis-rover.iss`), so `C:\Program Files\LucisRover\tools` persists. Subsequent installs prompt "Folder Exists". |
| S6 | Wizard defaults on a clean guest (observed without clicking, 60 s) | Exercised | Wizard stops on "Select Additional Tasks" and waits; nothing auto-advances (the earlier S5/second runs advanced because the user clicked). Screenshot `s7-tasks-page.png`: Everything, Git and Cloud drives **preselected**, desktop shortcut unchecked (window clipped on the right; Cloud sub-text "rclone: Not detected. WinFsp: Not detected..." visible). Checkbox states are not exposed to UI Automation; evidence is the screenshot. |
| S7 | Uncheck Everything, Git, Cloud; install | Exercised, **manual** clicks (my injected clicks did not register) | Log `s7-observe.log` has no "Optional component" lines and no winget/download activity; `tools\rclone.exe` not staged; app installed (`C:\Program Files\LucisRover\LucisRover.exe`). Confirms unchecking all three installs/downloads nothing. Unchecking each box individually was not separately tested. |

## Not yet exercised / blocked

- Unchecking each preselected option individually (only all-three-unchecked was run).
- Partially/already-equipped machines (real Git, Everything, WinFsp, WSL), a *successful* accepted optional install and UAC (guest has no winget, so the only accepted-install result is the S5 failure path).
- Offline machine (user declined disabling the network adapter), rclone/Cloud account, WSL mounts, Bin operations, Settings > About vs real inventory.
