# Requirements

Name: **Lucis Rover**, a file manager — an original, Windows-only file and storage manager written in Rust.
Inspired by File Pilot's speed and Windows Explorer's integration; not a clone of either's branding or UI.

## Scope decisions

| Decision | Choice |
|---|---|
| Platform | Windows only (Windows 11 first; Windows 10 22H2 best effort) |
| Linux filesystems | Direct access to Linux partitions, **including write access** |
| Storage management | Mount/unmount first; formatting and repartitioning followed as an opt-in, gated feature (shipped) |
| Shell replacement | No. Standalone app; can be set as default folder handler later |
| Telemetry | None by default |

## Core principles

1. **Never block the UI.** All filesystem, network, and device I/O runs off the UI thread; results stream in.
2. **Never show stale results.** Every navigation has a request ID; late results for old requests are dropped.
3. **Never lose data silently.** Destructive actions are previewed, reversible where possible, and clearly marked when not.
4. **Explain failures.** Report *why* (permission, lock holder, disconnected device, unsupported FS, path too long), not just "failed".
5. **Keyboard-complete.** Every action reachable from keyboard and command palette.
6. **Lossless paths.** Paths are `PathBuf`/`OsString`; Linux names that are invalid on Windows are preserved, never mangled.

## Feature set

Legend: **[FP]** File Pilot-style strength, **[EX]** Explorer strength to keep, **[LX]** common in Linux file managers but missing/weak on Windows, **[NEW]** differentiator that mainstream file managers rarely offer.

### Browsing & navigation
- [EX] Breadcrumb address bar, back/forward/up, history dropdown, Quick Access/favorites
- [LX] Editable path bar with autocompletion (`Ctrl+L`), `~` and environment-variable expansion (`%APPDATA%`)
- [FP] Tabs and arbitrary split panes, drag tabs between panes; [LX] dual-pane mode (Midnight Commander / Krusader style)
- [LX] Hidden-files toggle (`Ctrl+H`) independent of the global Windows setting
- [LX] Integrated terminal panel with a tab per shell (PowerShell 7, Windows PowerShell, Command Prompt, Git Bash, each WSL distribution) and "Open terminal here" (Windows Terminal, PowerShell, WSL shell)
- [FP] GoTo / recent folders / command palette with fuzzy search and rebindable hotkeys
- [NEW] Per-folder remembered view (sort, columns, filters) that *actually sticks*, plus named workspaces (tabs + panes + filters) restored on restart
- [NEW] Folder sizes computed in the background and cached, shown as a column

### Search & discovery
- [FP] Instant filter in current folder; flattened recursive view; fuzzy search; extension filters
- [NEW] NTFS MFT/USN-journal index for whole-drive search in milliseconds (admin helper optional; falls back to directory walk)
- [LX] Content search (ripgrep-style) with regex and glob
- [LX] File tags/labels stored in the app database — work across drives and filesystems
- [NEW] Saved searches as virtual folders; duplicate finder (size → partial hash → full hash)
- [NEW] Disk-usage treemap / sunburst for any folder or volume

### Preview & inspection
- [FP] Spacebar quick look: text, code (syntax highlighted), images, PDF, audio/video metadata, folders
- [NEW] Rendered Markdown preview with a Source toggle; remote images and embedded HTML only after approval
- [NEW] CSV/TSV table preview for files of any size: paged, quote-aware, background row count with jump-to-page, Raw text toggle
- [LX] Archives browsable as folders (zip, 7z, tar, tar.gz/xz/zst) — read first, write later
- [NEW] Properties that tell the truth: real size vs size on disk, hard-link count, reparse-point target, alternate data streams, compression/sparse flags, locking process
- [LX] Linux metadata view: mode bits, uid/gid, symlink targets, xattrs, case sensitivity

### File operations
- [EX] Copy/move/rename/new folder/delete to Recycle Bin (with an in-app Recycle Bin page to restore, delete permanently or empty), drag & drop, clipboard interop with Explorer, Open With, native shell context menu
- [FP] Interactive batch rename (counters, dates, case); [LX] regex rename with live preview
- [NEW] **Operation preview (dry run):** destinations, conflicts, bytes required vs free space, before anything runs
- [NEW] **Transfer queue:** pause/resume/reorder, per-device queues (no two jobs thrashing the same HDD), survives restart
- [NEW] **Verified copy:** optional checksum (xxh3/BLAKE3/SHA-256) after copy; checksum calculator and compare
- [NEW] **Undo journal:** undo for rename/move/copy/new-folder/trash; clearly marked when undo is impossible
- [NEW] **Staging basket:** collect files from many folders, then act on them together
- [LX] Folder compare and one-way/two-way sync preview (Krusader-style); never deletes on destination without explicit confirmation
- [NEW] File content diff (Beyond Compare-style): side-by-side text with word-level highlights, copy blocks between sides and save; hex compare for binary files
- [LX] Create symlinks, hard links, junctions from the UI
- [NEW] "Why can't I delete/eject this?" — Windows Restart Manager lists locking processes, with an option to close them
- [NEW] Handle names Explorer struggles with: reserved names (`CON`, `aux.txt`), trailing dots/spaces, >260-char paths (via `\\?\` paths)

### Remote & virtual locations
- [LX] SFTP, SMB, WebDAV as first-class locations (KIO/GVFS-style), credentials in Windows Credential Manager. Partly shipped: SMB shares (network computer discovery, share listing, sign-in) and `https://` WebDAV folders open through Windows; SFTP, FTP and WebDAV can be mounted as drive letters through the optional rclone cloud drives; `ftp://` addresses open in Explorer. A native SFTP location is still later.
- [EX] WSL distro filesystems (`\\wsl.localhost\...`) with Linux metadata shown (shipped)

### Storage management
- [LX] Devices sidebar: all disks, partitions, filesystems, labels, free space, mount state (udisks/GNOME Disks-style)
- [EX] Mount/unmount Windows volumes (assign/remove drive letter or folder mount point), safe eject
- [NEW] Mount ISO/VHD/VHDX from the UI; show which process blocks eject
- [NEW] SMART health summary for physical disks
- Format and repartition (create/delete/resize, label on format) and initialize blank disks, behind the safety gates below — shipped, off by default behind the Storage "Disk management" checkbox

### Linux filesystem support (required: read **and** write)
- ext4 first; then Btrfs, XFS, others as the backend allows
- Mount a Linux partition, browse it in a normal tab, copy/move/rename/delete/edit with write access
- Preserve Linux semantics: case-sensitive names, symlinks, permissions, uid/gid, names illegal on Windows
- Permission/owner editor (`chmod`/`chown` equivalent) for Linux volumes
- Read-only by default per mount; one-click switch to read-write with a clear warning
- The WSL backend mounts read-only by default. Read-write is offered per mount after a warning and still needs validation on disposable images and real dual-boot disks; do not pass `--options ro` to `wsl --mount` because WSL does not support generic read-only options there.
- Show backend capability per volume: read, write, permissions, symlinks, xattrs

### Customization & accessibility
- [FP] Themes, font size, spacing, animations off, layouts
- [LX] User-defined custom actions ("service menus"/scripts) with placeholders (`{path}`, `{paths}`, `{dir}`, `{name}`)
- [EX] Screen-reader support (UI Automation), high contrast, DPI scaling, full keyboard use
- Portable mode: settings next to the executable

## Safety gates for privileged operations
- Main UI runs **unelevated**; a separate elevated helper performs mount/format/partition actions via a narrow, validated IPC protocol.
- Destructive disk operations require identity check (disk serial + partition GUID) and typed confirmation, and are **blocked** on the Windows system disk, boot/EFI/recovery partitions, and the volume hosting the app.
- Linux volumes mount read-only by default; write enablement is explicit and per mount.
- Every irreversible action is labeled irreversible before confirmation.

## Non-goals (for now)
- Linux/macOS builds of the app
- Writing our own kernel filesystem driver
- Cloud sync clients
