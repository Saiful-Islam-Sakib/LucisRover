# Live test checklist

Manual checks for behaviour that unit tests and the UI smoke scenes cannot reach: real programs
started by the app, the elevated helper, WSL and disk changes. Run it before a release, in a
**debug or release build of the commit being released**. Record the date, build and result of
each step in `docs/PROGRESS.md`; a step that was skipped is recorded as skipped, not passed.

Installation and updates are section 5; they need the release candidate's setup, not a local
build.
Automated native tests behind permission switches are listed in
[BUILDING.md](BUILDING.md#opt-in-native-integration-tests).

## Before you start

- Build: `cargo build -p lucis-rover -p lucis-rover-helper --locked` (the helper is needed for
  elevated steps), then start `target\debug\LucisRover.exe`.
- Have WSL 2 with at least one distribution (`wsl --list --verbose`) for section 2.
- Section 4 changes a disk. Use **only** the throwaway virtual disk created there, never a real
  disk, and keep a backup of anything you care about.

## 1. Windows programs started by full path (#17)

Since #17, the app starts PowerShell, WSL, Explorer, Control Panel and `reg.exe` from the Windows
folders, not by bare name. Each step checks one launch still works.

| # | Do this | Expect |
|---|---|---|
| 1.1 | Toggle the in-app terminal with Ctrl+\` in an ordinary folder. | A prompt opens in that folder. With PowerShell 7 on `PATH` it is `pwsh` (`$PSVersionTable.PSVersion` is 7.x); otherwise Windows PowerShell 5.1. |
| 1.2 | If PowerShell 7 is installed, temporarily remove its folder from `PATH` in a new shell, start the app from that shell and repeat 1.1. | `pwsh` still opens when it is in `%ProgramFiles%\PowerShell\7`; otherwise Windows PowerShell 5.1. Restore `PATH` afterwards. |
| 1.2a | In the terminal panel, open the arrow beside **+** and start each listed shell (Command Prompt, Git Bash, each WSL distribution). Switch tabs, then browse to another folder. | Each opens as its own tab in the current folder (WSL: the matching `/mnt/…` or Linux folder). Inactive tabs keep their output; only the active tab changes folder. Closing the last tab hides the panel. |
| 1.3 | Toolbar **Terminal** (or More → **Open terminal here** in a narrow pane) in an ordinary folder. | Windows Terminal opens in that folder. If Windows Terminal is not installed, Windows PowerShell opens there instead. |
| 1.4 | The same in a folder under `\\wsl.localhost\<distro>\home\…`. | A WSL shell opens in that Linux folder. |
| 1.5 | Sidebar **Linux**. | Your WSL distributions are listed. |
| 1.6 | Properties of a file inside a distribution. | The **LINUX** section shows kind, permissions and owner. |
| 1.7 | Network → an FTP site, or a network item that opens in Explorer. | Windows Explorer opens it. |
| 1.8 | Network → **Sharing settings**. | Control Panel opens Advanced sharing settings. |
| 1.9 | Settings → Components → enable long paths, if it is off (needs administrator). | UAC asks for `reg.exe` from System32; afterwards the setting reads as on. Only do this if you want long paths enabled. |

## 2. Elevated helper: drive health and WSL disks (#17)

| # | Do this | Expect |
|---|---|---|
| 2.1 | **Storage and drives** → a physical disk → **Health…** → **Read more (administrator)…**, and approve UAC. | Temperature, wear and error counters appear, or a clear message that Windows reports none for this drive. |
| 2.2 | Cancel the UAC prompt in 2.1 instead. | A cancelled message; nothing else happens. |
| 2.3 | With the throwaway disk from section 4 formatted ext4 inside WSL (or the gated test in BUILDING.md), Storage → the disk → **Mount read-only**. | The disk is attached to WSL and its files open under **Open Linux**; if the distribution was stopped, the first mount waits for it to start. **Unmount** stays inside the dialog. Unmount afterwards. |

## 3. Narrow pane toolbar

| # | Do this | Expect |
|---|---|---|
| 3.1 | Turn on dual pane (Ctrl+\\ or View → Dual pane) and shrink the window step by step, down to its 640-pixel minimum. | Toolbar buttons never overlap. Labels go first, then the Details button, then Terminal and plugin buttons, then the edit buttons, then New folder. |
| 3.2 | In the narrowest layout, open **More**. | New folder, Cut, Copy, Paste, Rename, Delete, **Open terminal here** and any plugin toolbar buttons are listed, enabled as they would be on the toolbar. |
| 3.3 | View menu → **Details pane** while the Details button is hidden, then widen the window. | The menu item is checked. The pane itself appears only once a pane is wider than about 560 pixels, so it shows after widening (or in single-pane view). |

## 4. Disk management on a throwaway virtual disk

Disk management was first run live on 2026-12-26, in a Hyper-V VM (see `docs/PROGRESS.md`). Do
this only on a virtual disk you create for the purpose.

1. Create and attach a 1 GB virtual disk (administrator PowerShell):
   ```powershell
   $vhd = "$env:TEMP\lucis-diskmgmt-test.vhdx"
   @"
   create vdisk file="$vhd" maximum=1024 type=expandable
   attach vdisk
   "@ | Set-Content "$env:TEMP\lucis-vhd.txt" -Encoding ascii
   diskpart /s "$env:TEMP\lucis-vhd.txt"
   Get-Disk | Where-Object Location -eq $vhd   # note this disk's Number and Size
   ```
2. In the app: **Storage and drives** → tick **Disk management**.

| # | Do this | Expect |
|---|---|---|
| 4.1 | Look for the Windows system disk in the list. | It offers no Format, Partition or Delete actions. |
| 4.2 | The virtual disk (check number and 1 GB size; it shows **Not initialized**) → **Initialize disk…**, type `ERASE`, approve UAC. | The disk becomes GPT with a 16 MB Microsoft reserved partition and unallocated space, and still offers **New partition…**. |
| 4.3 | **New partition…** using all space. | A new partition appears. |
| 4.4 | **Format…** as NTFS with a label. | The volume gets a drive letter and the label; it opens and accepts a file. |
| 4.5 | **Resize…** smaller, then larger again. | The partition size changes each time and the file is still there. |
| 4.6 | **Delete…**, type `ERASE`. | The partition is gone and the space is unallocated. |
| 4.7 | Repeat 4.2 but type something other than `ERASE`, or cancel UAC. | Nothing changes. |

3. Detach and delete the virtual disk:
   ```powershell
   @"
   select vdisk file="$vhd"
   detach vdisk
   "@ | Set-Content "$env:TEMP\lucis-vhd.txt" -Encoding ascii
   diskpart /s "$env:TEMP\lucis-vhd.txt"
   Remove-Item $vhd, "$env:TEMP\lucis-vhd.txt"
   ```

## 5. Install, update and uninstall (release candidate, in a VM)

These first passed on 2026-12-26 and 2026-12-27 in the Hyper-V VM `LucisTest` (see
`docs/PROGRESS.md`). Use the release candidate's setup from GitHub Releases, in a VM with a
checkpoint taken before you start. Host UAC elevates silently, so prompts need the VM.

| # | Do this | Expect |
|---|---|---|
| 5.1 | Clean install on a machine without Git, Everything or WinFsp; accept the optional installs. | Setup finishes, the app starts and the accepted components are installed. |
| 5.2 | Install with no network. | Setup finishes; optional components are skipped and can be added later. |
| 5.3 | Install on a machine that already has the optional components. | Setup offers nothing it would reinstall. |
| 5.4 | From the previous release, let the app update itself. | The signed update installs and the app restarts on the new version. |
| 5.5 | Run setup again and choose repair. | The app still starts with its settings. |
| 5.6 | Settings → About; delete a file to the Recycle Bin. | About shows the new version and links; the file is in the Recycle Bin. |
| 5.7 | Cloud: connect a OneDrive account and mount it. | The drive opens and lists files. |
| 5.8 | Uninstall. | It asks about the bundled `tools\rclone.exe` and the WinGet packages setup installed, and removes only what you choose. |
