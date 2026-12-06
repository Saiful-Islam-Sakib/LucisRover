# Architecture

## Process model

```
+-------------------------+     named pipe (typed, versioned, allow-listed)     +----------------------------+
|  app (unelevated, UI)   | <-------------------------------------------------> |  storage-helper (elevated) |
|  eframe/egui front end  |                                                     |  started on demand via UAC |
+-------------------------+                                                     +----------------------------+
  core: state, commands, history,                                     disk/volume enumeration, mount,
  providers, operations, index                                        wsl --mount, format/partition
```

- **UI never elevates.** The helper starts only when a privileged action is requested and exits when idle.
- The helper re-validates volume GUIDs and mount-point paths; it accepts only mount/remove requests, never arbitrary commands.
- The app creates a one-use, random, local-only named pipe before prompting for UAC. The protocol is versioned; the app checks the connecting process ID against the helper it launched, and the connection has a 30-second timeout.

## Workspace layout

Crates are added as milestones need them. Current crates are marked **(exists)**; the rest are planned.

| Crate | Responsibility |
|---|---|
| `lucis-rover` **(exists)** | UI binary (eframe/egui + glow): panes, tabs, command palette, rendering; `win.rs` holds Win32 helpers until `winshell` is split out |
| `lucis-rover-core` **(exists)** | Listing, panes (navigation, history, selection, sorting, filtering), path parsing, errors; no UI or Win32 code |
| `providers` | `LocationProvider` trait + implementations |
| `lucis-rover-ops` **(exists)** | Operation planner (dry run), transfer queue, verification, undo journal |
| `index` | MFT/USN indexer and search |
| `lucis-rover-storage` **(exists)** | Disk/partition/volume model, filesystem detection, helper protocol |
| `lucis-rover-helper` **(exists)** | Elevated binary for validated Windows mount-point and WSL physical-disk attach/detach requests |
| `winshell` | Win32/COM adapters: shell menus, icons, Recycle Bin, Restart Manager, clipboard, drag & drop |

## Location providers

```rust
trait LocationProvider {
    fn list(&self, dir: &Location, cancel: &CancelToken) -> EntryStream;
    fn metadata(&self, path: &Location) -> Result<Metadata>; // optional unix mode/uid/gid/symlink target
    fn capabilities(&self) -> Capabilities;                     // read, write, symlinks, perms, xattr, trash
    // mutations: create_dir, rename, copy, remove, set_permissions, ...
}
```

Implementations: `WindowsFs` (Win32, `\\?\` long paths), `LinuxMount` (Linux volume through a backend), `Archive` (read first; current ZIP browser is a separate read-only window, not yet a general location provider), later `Sftp`, `Smb`, `WebDav`.
`Location` = provider id + lossless path, so Linux names illegal on Windows are never converted.

## Linux partition backends

Windows has no in-box ext4/Btrfs driver, so access goes through pluggable backends that each report capabilities:

1. **WSL 2 mount backend (first).** The elevated helper attaches `\\.\PHYSICALDRIVEn` with `wsl --mount ... --bare`; inside a selected, normal WSL distribution, the app identifies the disk and partition using `lsblk` JSON and mounts only an exact, unambiguous match under `/mnt/lucis-rover` with filesystem-specific read-only/no-recovery options. Windows opens it at `\\wsl.localhost\<distro>\mnt\lucis-rover\...`. Do not pass `--options ro` to `wsl --mount`: generic read-only options are unsupported there. Mounts are read-only by default; read-write is an explicit, per-mount choice after a warning (other OS/hibernation, Linux permissions), mounted with `rw,noatime` so the kernel replays journals normally, and can be switched back with an unmount/mount cycle that restores the previous mode on failure.
   Constraints (Microsoft docs): admin + WSL 2 required; attaches the **whole disk**; cannot attach a disk Windows is using — so a Linux partition on the **same disk as Windows** (typical dual boot) is not covered. The app rejects removable USB/SD media, Windows-mounted volumes, the Windows system disk, ambiguous disk/partition matches, and unsupported filesystems. It never takes a disk offline, formats, or repartitions it.
2. **Userspace library backend (research spike).** Read/write ext4 directly from the raw partition via a library such as `lwext4` (FFI). Targets the same-disk dual-boot case. Write stays disabled until it passes journal/consistency testing on disposable images.
3. **Third-party drivers (detect only).** If WinBtrfs or a commercial ext4 driver is installed, treat its drive letter as a normal volume and report it.

Write access is enabled per backend only after randomized operation runs on disposable images come back `fsck`-clean.

## Storage service

- Enumerate disks, partitions, volumes via the Windows Storage Management API (`MSFT_Disk`, `MSFT_Partition`, `MSFT_Volume`) and IOCTLs.
- Detect filesystems Windows can't read from superblocks (ext2/3/4, Btrfs, XFS, swap, LUKS).
- Windows volumes: drive letters and folder mount points, ISO/VHD(X) mount, safe eject with lock-holder reporting.
- Later: format/partition via Storage Management API, behind the safety gates in `REQUIREMENTS.md`.

## Concurrency

- Worker pool for listing/metadata; per-device I/O queues for transfers.
- Every job carries a `CancelToken` and request ID; UI receives results over channels and drops stale ones.
- Folder watching via `ReadDirectoryChangesW`; USN journal for indexed volumes.

## Rendering

- eframe with the **glow (OpenGL)** renderer by default. With wgpu/Direct3D 12 the GPU driver alone committed ~290 MB of private memory; glow runs at ~40 MB. `LUCIS_ROVER_RENDERER=wgpu` switches back (forced to DX12 + low-power GPU because an Intel Vulkan driver crashes during device creation).
- Fonts: egui's bundled fonts + Segoe UI + Segoe UI Symbol. CJK / Hangul / Indic / Thai / Ethiopic fallbacks load lazily the first time a visible name needs them (`fonts.rs`). eframe's `system_fonts` feature is off because it loads every system font.

## Persistence

Settings, workspaces, tags, undo journal, transfer queue: SQLite in `%APPDATA%\LucisRover` (or beside the exe in portable mode).

## Milestones

1. **Browsing foundation** — one pane, address bar, breadcrumbs, history, sortable virtualized list, open files. Read-only.
2. **Navigation productivity** — tabs, split/dual pane, favorites, command palette, hidden toggle, terminal-here, folder watching.
3. **Safe file operations** — dry-run planner, queue, Recycle Bin, undo journal, verified copy, lock-holder explanations.
4. **Storage dashboard & Windows mounts** — device sidebar, drive letters/mount points, ISO/VHD, eject.
5. **Linux partitions** — elevated helper, WSL mount backend (ro → rw), Linux metadata/permission editing; userspace backend spike.
6. **Search & preview** — MFT index, content search, quick look, archives, tags, duplicates, treemap.
7. **Formatting & repartitioning** — gated; tested only on disposable VHDs before release.
8. **Remote locations, custom actions, accessibility polish, packaging.**
