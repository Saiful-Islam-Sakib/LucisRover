# Architecture

## Process model

```
+-------------------------+     named pipe (typed, versioned, allow-listed)     +----------------------------+
|  app (unelevated, UI)   | <-------------------------------------------------> |  storage-helper (elevated) |
|  eframe/egui front end  |                                                     |  started on demand via UAC |
+-------------------------+                                                     +----------------------------+
  services, features, operations,                                     mount points, wsl --mount,
  index, platform adapters                                            MFT reads, drive health,
                                                                      disk management
```

- **UI never elevates** for privileged work. The helper starts only when a privileged action is requested and exits after serving it. The one accepted exception is the user command "Open a new window as administrator" (`Cmd::RunAsAdmin`), which relaunches the whole UI elevated at the user's explicit request (ADR 0004 note).
- The helper re-validates volume GUIDs, mount-point paths and disk/partition identity; it accepts only the typed requests of the versioned protocol (`lucis-rover-storage::helper`: mount-point set/remove, WSL disk attach/detach, drive health, disk management, plus MFT index reads), never arbitrary commands.
- The app creates a one-use, random, local-only named pipe before prompting for UAC. The protocol is versioned; the app checks the connecting process ID against the helper it launched, and the connection has a 30-second timeout.

## Workspace layout

Dependencies point one way: the UI binary depends on services, feature-neutral crates and
`platform`; nothing depends on the UI. Only `lucis-rover-platform` may contain `unsafe`
(every other crate and the app use `#![forbid(unsafe_code)]`; every unsafe block in platform has
a `// SAFETY:` comment, enforced by `clippy::undocumented_unsafe_blocks`).

| Crate | Responsibility | Depends on |
|---|---|---|
| `lucis-rover` | UI binary (eframe/egui): app orchestration, views, features | everything below |
| `lucis-rover-services` | Headless services: protected JSON persistence, Git status, folder sizes, folder watching, tags, update artifacts, listing/operation change scopes | core, ops, platform |
| `lucis-rover-ops` | Operation planner (dry run), executor, undo journal, verification, diff, duplicates, disk usage; the `Platform` trait | core, platform |
| `lucis-rover-index` | Name index (MFT reader + directory walk), queries, cache | core, platform |
| `lucis-rover-content` | Document decoding and the Tantivy content index (one writer process; the others read it) | core, platform |
| `lucis-rover-plugins` | Wasm (wasmi) preview/column plugins and script plugins | platform |
| `lucis-rover-storage` | Disk/partition/volume model, filesystem detection, helper protocol | core |
| `lucis-rover-platform` | All Win32/COM/WinRT code: filesystem identity and links, recycle bin (recycling, `$I` records, listing this user's bin per fixed drive), shell menus and images, clipboard, drag and drop, processes and jobs, pipes, storage IOCTLs/WMI, search (Everything, Windows Search), network, credentials | core, storage |
| `lucis-rover-core` | Panes, tabs, history, sort/filter, path parsing, location providers, tasks; no UI or Win32 | — |
| `lucis-rover-helper` | Elevated binary for validated mount-point, WSL disk, MFT, drive-health and disk-management requests | index, launcher, platform, storage |
| `lucis-rover-launcher` | Version selection, rollback and lifecycle leases for installed updates | platform, services |
| `lucis-rover-release` | Release key, certificate and package-signing tool | launcher |

### Inside the app crate

```
app/        App root (nine composed fields), frame pipeline, command dispatch, overlays,
            shared admission, shutdown, persistence owners
  state/    Navigation, Services, Features, Preferences, Presentation, Persistence
ui/         widgets/ (reusable controls), theme/, fonts, accessibility, icons, images (which to use: DESIGN_SYSTEM.md)
views/      file list, columns, details, navigation tree, sidebar, top bar, palette, terminal
features/   one folder per feature: state.rs (renderer-free), view.rs (egui; only when the
            feature draws its own view), controller.rs (App integration); larger features use
            subfolders. Views receive bounded state and return typed outcomes.
services/   app-side services and adapters (index, content, cloud, places, launches, ...)
platform/   thin unsafe-free facades over lucis-rover-platform
```

- **Commands** are one typed table (`commands.rs`): every `Cmd` has its label, shortcuts,
  handler and enabled predicate. Palette, menus, toolbar and shortcuts read the same table.
- **Overlays and keyboard ownership** use a typed registration table (`app/overlays.rs`) with a
  fixed priority: dialog/shortcut capture, palette, focused terminal, then file-list keys.
- **Admission** (`app/admission.rs`) is the single place deciding whether a mutation may start
  while other accepted work (operations, cloud, storage, Properties edits) is running.
- **Shutdown** (`app/shutdown`) projects every accepted owner; normal close waits for actual
  exit and pauses with an explicit reason instead of abandoning work.

## Location providers

`lucis_rover_core::provider::classify(path)` maps every address, losslessly, to a provider:
`LocalFs`, `Wsl`, `RemoteShare` (UNC/WebDAV), `ThisPc`, `NetworkPage`, `ServerPage` or `Ftp`.
The `Archive` provider is never inferred from a path; it belongs to typed `Location::Archive` values.
`Provider::capabilities()` reports listing/read/mutation support, `filesystem`, `app_page`,
`explorer_only` and a `case_sensitive_hint`. These describe implemented operations, not a
permission or mounted-volume writability probe. The native lister refuses non-filesystem
providers with an explicit reason, and
UI features (drop targets, folder sizes, bookmarks) share `provider::is_filesystem`.

`Location` distinguishes native addresses from `ArchiveLocation`: a lossless native container
plus a validated, case-sensitive archive member name. Archive members never convert implicitly
into filesystem paths. `LocationProvider::list` streams typed native/virtual entries to a
fallible sink with cancellation and an explicit skipped/truncated summary. `FilesystemProvider`
keeps the existing sixteen-batch native pipeline; the archive backend projects a bounded cached
catalog and shares the same listing contract. This is a listing seam, not a universal mutation,
metadata or byte-stream API.

Read-only archive tabs have an empty native Pane and no native current/selection. Shared archive
contents render in a window or a tab; folder history, keyboard navigation and F5 stay in the
archive namespace. Up at its root returns to the containing native folder; cross-provider
Back history is not yet supported. Session/workspace
fields retain typed archive locations plus native fallback folders for older readers.
Temporary-copy Opens stay in the global accepted owner across tab closure; normal close also
cancels and waits for active catalog tasks. Mounted cloud drives remain ordinary volumes;
search results retain their existing feature path. Remote protocols are not implemented by this
slice.

**Identity.** Lexical keys (`ops::names::path_key`, `same_path`) serve traversal, caches and
display grouping. Mutation decisions use `ops::names::same_entry`, which lets the native file
identity (volume serial + file ID, or dev/inode) veto a lexical match, so case-only renames and
hard links are handled correctly. Paths stay `PathBuf`/`OsString` end to end; persistence uses
`core::path_serde`, which keeps non-Unicode names exact.
## Linux partition backends

Windows has no in-box ext4/Btrfs driver, so access goes through pluggable backends that each report capabilities:

1. **WSL 2 mount backend (first).** The elevated helper attaches `\\.\PHYSICALDRIVEn` with `wsl --mount ... --bare`; inside a selected, normal WSL distribution, the app identifies the disk and partition using `lsblk` JSON and mounts only an exact, unambiguous match under `/mnt/lucis-rover` with filesystem-specific read-only/no-recovery options. Windows opens it at `\\wsl.localhost\<distro>\mnt\lucis-rover\...`. Do not pass `--options ro` to `wsl --mount`: generic read-only options are unsupported there. Mounts are read-only by default; read-write is an explicit, per-mount choice after a warning (other OS/hibernation, Linux permissions), mounted with `rw,noatime` so the kernel replays journals normally, and can be switched back with an unmount/mount cycle that restores the previous mode on failure.
   Constraints (Microsoft docs): admin + WSL 2 required; attaches the **whole disk**; cannot attach a disk Windows is using — so a Linux partition on the **same disk as Windows** (typical dual boot) is not covered. The app rejects removable USB/SD media, Windows-mounted volumes, the Windows system disk, ambiguous disk/partition matches, and unsupported filesystems. The mount path never formats or repartitions a disk; the whole disk is attached to WSL, and so unavailable to Windows, only while it is mounted. Formatting and partitioning are the separate, opt-in disk management feature.
2. **Userspace library backend (research spike).** Read/write ext4 directly from the raw partition via a library such as `lwext4` (FFI). Targets the same-disk dual-boot case. Write stays disabled until it passes journal/consistency testing on disposable images.
3. **Third-party drivers (detect only).** If WinBtrfs or a commercial ext4 driver is installed, treat its drive letter as a normal volume and report it.

Write access is enabled per backend only after randomized operation runs on disposable images come back `fsck`-clean.

## Storage service

- Enumerate disks, partitions, volumes via SetupAPI device interfaces and IOCTLs (`lucis-rover-platform::storage`).
- Detect filesystems Windows can't read from superblocks (ext2/3/4, Btrfs, XFS, swap, LUKS).
- Windows volumes: drive letters and folder mount points, ISO/VHD(X) mount, safe eject with lock-holder reporting.
- Disk management (format, create/delete/resize partition, initialize disk) through the elevated helper's Storage cmdlets (`lucis-rover-helper/src/diskadmin.rs`), off until enabled in Storage and behind the safety gates in `REQUIREMENTS.md`.

## Concurrency

- Background work runs on **named tasks** (`core::tasks`): each has a cancel token, a unique
  generation, explicit spawn/panic results and actual-exit polling. There is no global pool.
- Read-only requests use `LatestQuery` (one live task plus one pending replacement; obsolete
  output is rejected). Mutations use feature-owned accepted tasks with bounded FIFO outcomes.
- Results flow back over bounded channels; the UI drops results whose generation is stale and
  repaints through a shared wake callback.
- Listing changes are tracked as revisions (`services::listing_changes`) and operation effects as
  scopes (`services::operation_changes`), so caches invalidate only related paths.
- Folder watching uses `ReadDirectoryChangesW` (`services::watch`); the name index's
  optional first scan enumerates the NTFS MFT through USN data (`FSCTL_ENUM_USN_DATA`, via the
  helper), and later changes reach the index through its `notify` file watcher
  (`services/index_svc/worker.rs`). The USN change journal is not read for ongoing tracking.

## Persistence

All configuration is JSON in `%APPDATA%\LucisRover` (or beside the executable in portable mode),
written through the typed, revisioned store in `lucis-rover-services::persistence`:
bounded reads, creator-bound atomic publication and cooperating-process locks. Every window and
process shares the files: a save that finds another process's newer save merges the two
(`persistence/store/merge.rs`: a value only one side changed takes that side, objects key by key,
the same value changed by both takes the later save; lists are taken whole, except that bookmarks,
tag definitions, workspaces, search folders, saved searches and Linux mounts merge item by item,
keyed by path, name, the whole item or disk and partition, opted in with `merging_items`), and
the app shows the result. A damaged
file, or one this version can't read, is moved aside as `<name>.damaged-<random>.json` (never
deleted) and the last good copy `<name>.bak` (kept for files up to 1 MiB, so not the undo history) or the defaults load, with a notice; a newer version's
file is never saved over. The window "Open a new window as administrator" starts (marked by
`--admin-window`; an app that simply runs elevated keeps the normal files) keeps its own `session-admin.json`,
`journal-admin.json` and `queue-admin.json`. Saves run off the UI thread; normal close waits for
them, and stops only for undo history, transfers or Linux mounts that can't be saved.
Indexes and caches live in the cache directory and can always be rebuilt.

## Optional component lifecycle

The installer and Settings distinguish Lucis Rover feature preferences from separately
installed software. Setup detects Everything, Git, rclone and WinFsp before presenting the
optional task page: missing, verifiable components may be selected, while detected or
unverifiable components are left untouched. Silent setup does not install optional software.
The installer can carry a signature-verified rclone binary; its MIT notice is shipped beside
that binary. Everything, Git and WinFsp use their vendor installers through WinGet.

Settings > Components owns explicit detection, install/update requests and app-side enable
preferences. A disabled feature toggle is not an uninstall action. WSL is a Windows feature:
passive discovery is read-only, and installing its runtime is a separate explicit Settings
request. Windows Search is an in-box service and is never installed or started by Lucis Rover.
Update ZIPs contain Lucis Rover, not these external applications. The exact delivery and
offline-notice matrix is in [UPDATES.md](UPDATES.md).

## Testing and regression

- `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings` and
  `cargo fmt --all -- --check` gate every pull request and push to master and dev (`.github/workflows/ci.yml`),
  except pull requests that change only documentation.
- `scripts/ui-smoke.ps1` runs scripted UI scenes through the self-snapshot harness with asserted
  readiness; `scripts/perf-gate.ps1` enforces coarse index budgets. Both run in
  `.github/workflows/regression.yml`, which also gates releases. See `docs/PERF.md`.
- Architecture decisions are recorded in `docs/adr/`.
## Rendering

- eframe automatically uses the lower-memory **glow (OpenGL)** renderer on ordinary desktops
  and wgpu/DirectX 12 in Windows Sandbox or Remote Desktop, where OpenGL can present a black
  window. Settings can force either renderer after restart; `LUCIS_ROVER_RENDERER=glow|wgpu`
  remains a diagnostic override. wgpu prefers DX12 and the low-power GPU because an Intel
  Vulkan driver crashed during device creation.
- Fonts: egui's bundled fonts + Segoe UI + Segoe UI Symbol. CJK / Hangul / Indic / Thai / Ethiopic fallbacks load lazily the first time a visible name needs them (`ui/fonts.rs`). eframe's `system_fonts` feature is off because it loads every system font.

## Milestones

1. **Browsing foundation** — one pane, address bar, breadcrumbs, history, sortable virtualized list, open files. Read-only.
2. **Navigation productivity** — tabs, split/dual pane, favorites, command palette, hidden toggle, terminal-here, folder watching.
3. **Safe file operations** — dry-run planner, queue, Recycle Bin, undo journal, verified copy, lock-holder explanations.
4. **Storage dashboard & Windows mounts** — device sidebar, drive letters/mount points, ISO/VHD, eject.
5. **Linux partitions** — elevated helper, WSL mount backend (ro → rw), Linux metadata/permission editing; userspace backend spike.
6. **Search & preview** — MFT index, content search, quick look, archives, tags, duplicates, treemap.
7. **Formatting & repartitioning** — gated; tested only on disposable VHDs before release.
   *(superseded 2026-12-25: shipped as opt-in disk management in `b367cea`; no live run on a
   disposable VHD or spare disk is recorded yet, so that test is still open.)*
8. **Remote locations, custom actions, accessibility polish, packaging.**
