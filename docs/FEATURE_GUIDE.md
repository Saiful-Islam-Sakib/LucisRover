# Feature and business guide

This is the product-facing reference for **what a person can do, how it behaves, and when it is available**. It describes the current code, not a promise that every external service, disk, graphics driver, installer, or live integration has been verified. See [Goal 05](plans/optional-integrations/05-verification.md) for the acceptance matrix and [REQUIREMENTS.md](REQUIREMENTS.md) for future scope.

## Product and audience

Lucis Rover is a standalone Windows file manager for people who work across many folders, archives, storage devices and optionally Linux/network/cloud locations. It combines Explorer-style Windows interoperability with keyboard-first navigation, two-pane work, explicit file-operation planning and recovery. It does not replace the Windows shell, synchronize cloud accounts by itself, or silently install external software. The main UI stays unelevated; privileged work goes to the elevated helper, and the only way to run the UI elevated is the explicit **Open a new window as administrator** command.

**Availability legend:** **Built in** = app feature in code; **conditional** = requires permissions, a device, an OS feature or external software; **pending live proof** = implemented but not fully verified in the final release matrix. Features may have more than one label. A passing test does not imply a particular user's disk, account or driver is supported.

### Business context and intended value

| User situation | Workflow and value | Product boundary |
|---|---|---|
| Moving work between many folders | Save a workspace, use two panes, stage files in a basket, preview conflicts and complete an owned transfer. | Does not assume every move can be undone; permission and capacity still matter. |
| Finding scattered documents | Search folders or contents, save a query, optionally use an installed Windows/Everything indexer. | No requirement to install an external indexer or upload files to a service. |
| Inspecting an unfamiliar archive or device | Browse an archive without in-place edits, inspect device facts and request only supported mount/eject operations. | No automatic formatting or unrestricted disk access; opt-in disk management never offers the Windows disk and needs typed confirmation to erase. |
| Working with Linux/cloud/network files | Use WSL for supported separate Linux disks, Windows share access, or explicitly configured rclone/WinFsp drives. | Not a replacement filesystem driver, cloud sync product or universal remote protocol client. |
| Maintaining an installation | Explicitly manage optional prerequisites, inspect offline notices and diagnostics, and install trusted app updates. | Third-party applications stay under their original publishers/installers. |

The differentiators are **explicit operation ownership/recovery**, a typed boundary for virtual archive locations, Windows-native interop with opt-in dependencies, and read-only-first Linux mounting. No pricing, support SLA, telemetry program, release date, or claim of production readiness is established by this document. The current go/no-go for distribution is [Goal 05](plans/optional-integrations/05-verification.md), not a feature count.

## Navigate and organize

| Feature | How it works for the user | Availability / boundary |
|---|---|---|
| Local folders, tabs and history | Open folders, use Back/Forward/Up, add/close/reopen tabs; navigate with address breadcrumbs or type a path with Ctrl+L. Current-folder views and navigation history are kept in session state. Settings → Behavior can open folders in a new tab or a new window, and **Open a new window as administrator** starts an elevated window on the current folder. | Built in; filesystem permissions still apply. |
| Split view | Ctrl+\\ opens two side-by-side panes; F6 changes focus. Copy/move-to-other-pane commands work against the selected side. | Built in; source and destination still pass operation checks. |
| Bookmarks and recents | Ctrl+D bookmarks a location. Quick Access and recent folders offer repeat access; unavailable locations report failures rather than pretending they opened. | Built in. |
| Named workspaces | Save a layout of tabs and panes and reopen it later; archive tabs preserve their typed container/member location. | Built in; moved/unavailable folders may need attention. |
| Address completion and Go to folder | Ctrl+P finds a folder; the address editor accepts Windows paths and supported page addresses with completion. | Built in; actual destination must exist/be accessible. |
| File views and details | Choose Details, small/medium/large icons or columns; sort, group and remember folder views. A right details pane inspects the selection. Narrow panes fit visible columns and clip tiles. | Built in; some metadata requires background reads. |
| Hidden items and sidebar | Ctrl+H shows/hides hidden items in the app; sidebar sections for places, tags, cloud, workspaces, Linux, etc. have their own preferences. | Built in; toggling sidebar visibility does not change Windows settings or WSL installation. |
| Terminal and palette | Toggle the terminal with Ctrl+`; Ctrl+Shift+P searches commands, and shortcuts can be rebound. Commands that cannot run give feedback instead of silently vanishing from the palette. | Built in; shell/program availability varies. |
| Explorer integration | Copy/cut/paste with Windows, open files with their handler, show an item in Explorer, request Windows Properties or a native context menu. | Conditional on Windows shell associations and permissions. |

## Find, inspect and compare

| Feature | How it works for the user | Availability / boundary |
|---|---|---|
| Folder filter and search | Ctrl+F filters/searches the current folder and subfolders; Ctrl+Shift+F opens content search. Results belong to a request and obsolete background results do not replace newer ones. | Built in; indexing/decoding of some content has format limits. |
| Local name/content index | App-maintained index searches file names; optional elevated NTFS MFT first scan can speed indexing, with a directory-walk fallback. Content indexing decodes supported document formats. | Built in; source/index readiness is reported, not assumed. |
| Windows Search and Everything | Prefer available external/native indexes when explicitly enabled; fall back to app search when unavailable. Everything requires its separate running indexer, not only its SDK. | Conditional; neither dependency is required for basic search. |
| Saved searches and tags | Keep searches as virtual folders; add app-owned color tags to find files across locations. | Built in; virtual results are not new physical directories. |
| Duplicate finder and disk usage | Group candidate duplicates by size and progressively verify hashes; inspect disk usage as a treemap or sunburst. | Built in; large scans run in the background. |
| Quick Look and previews | Space previews selected files; supported types include text/code, images, documents and media information. Details and Properties show available size, attributes, links and metadata; Properties can also toggle Read-only/Hidden, unblock a downloaded file (remove its Zone.Identifier mark), and change permissions/owner of WSL Linux files. | Built in; readers may report unsupported or unreadable formats. |
| Markdown preview | Quick Look renders `.md`/`.markdown` files (headings, lists, GitHub-style tables, task lists, strikethrough, code, local images) with a Source toggle. Links open only on click; heading links scroll inside the preview. | Built in; remote/network images need approval for each image or for all images in the document, and embedded HTML needs its own approval per document. Up to 256 KiB of source and 32 images per view. |
| CSV/TSV table preview | Quick Look shows `.csv`/`.tsv` files as a paged table (20/50/100 rows) with a Raw text toggle, row numbers and Copy page. Any file size streams from disk; rows are counted in the background while you can already jump to any counted page. Quoted cells with commas, quotes and line breaks are handled; CSV detects comma or semicolon. | Built in; no header-row detection; display limits of 256 columns and 4 KiB per cell; a raw page over 2 MiB is cut at a row boundary. Plugin previews take precedence. |
| Compare and checksums | Compare folders/panes, inspect text differences or binary comparison, calculate checksums (CRC32, MD5, SHA-1, SHA-256, SHA-512, BLAKE3), save or check checksum lists (`sha256sum`/`b3sum` style, BSD style, SFV) and verify copied output where requested. | Built in; compare/sync actions require review before mutation. |
| Git badges | Show repository status in file listings when Git is detected and the feature is enabled. | Conditional on separately installed Git. |

## File work and archives

| Feature | How it works for the user | Availability / boundary |
|---|---|---|
| Copy, move and paste | Plan destinations, space and conflicts first; accepted operations run as owned background jobs with progress. Pause/resume and queued transfers retain explicit outcomes. | Built in; permission, conflicts and interrupted work can block completion. |
| Delete and Recycle Bin | Delete normally attempts recycling where supported; if it cannot be verified or used, the user must decide about permanent deletion. Shift+Delete is a separately confirmed permanent action. | Conditional on Recycle Bin support; live Bin integration is not fully release-verified. |
| Undo/redo and recovery | The operation journal records reversible effects; users can undo/redo eligible actions. An irreversible action is identified before it runs; interrupted accepted work requires resolution rather than silent replay. | Built in; not every change is reversible. |
| Rename, links and new items | F2 rename (a case-only change such as `a.txt` → `A.txt` is a real rename), Ctrl+Shift+F2 batch rename with preview, create folders, duplicate items, and create symlinks/hard links/junctions under the relevant Windows constraints. | Built in; privilege/filesystem restrictions apply. |
| Basket | Collect items from different folders, then copy/move the collection together. | Built in; individual sources must still be valid when executed. |
| Archives | Browse supported ZIP/7z/tar-family archives in a window or typed read-only tab: **Browse archive in tab** (context menu or command palette) opens a tab, Ctrl+Enter opens selected archives in background tabs, and double-click or **Browse archive** opens the standalone window. Navigate members without extracting the whole archive; opening a member makes a temporary copy. Separate Extract all and Compress actions create files. | Browsing is **read-only**, not in-place archive editing; supported codecs and safety limits apply. |
| Operation feedback | Status notices and errors present a concise summary; expanded Details retains the original diagnostic for troubleshooting. A retry is explicit; failures do not look like success. | Built in. A fatal UI-thread panic saves a local crash report (`crash-reports` in the app's local data, newest ten kept, never sent) and a dialog offers to show it in File Explorer. |

## Devices, Linux, network and cloud

| Feature | How it works for the user | Availability / boundary |
|---|---|---|
| Storage dashboard | Inspect discovered disks, partitions, filesystems, mount state and free space; show available SMART/health information. A disk's **Drive health** window shows what the drive reports without admin rights (the NVMe health log, or at least the temperature); **Read more** asks the elevated helper for Windows' reliability counters. | Conditional on device/Windows support; native device integration awaits final live acceptance. |
| Windows volume actions | Assign/remove supported mount points, mount ISO/VHD(X), and request safe eject with lock-holder feedback. Privileged actions go to the validated elevated helper after consent. | Conditional on UAC, driver/device state, permissions and explicit action. Never test on host disks without authorization. |
| Linux distribution files | Browse configured WSL distribution shares when present. Copies within a distribution or between two distributions keep the Linux permissions of their sources, including renamed "- Copy" duplicates; copies to or from Windows get default permissions, because Windows files have none. The Linux sidebar switch changes only visibility, not the Windows feature or mount state. | Conditional on WSL runtime and an accessible distribution. |
| Linux partitions | WSL 2 attaches a supported **separate physical disk**; the app identifies the exact partition and mounts read-only by default. Write mode requires an explicit warning/choice. | Conditional on WSL 2, a distribution and UAC; read-only and read-write ext4 mounts passed live in a VM on 2026-12-26, including a mount that had to start a cold WSL; real dual-boot disks are unproven. A stopped distribution is started first (up to 3 minutes). Windows system disk, Windows-mounted disks, removable USB/SD and ambiguous matches are rejected. No same-disk dual-boot access through this backend. A mount record whose partition or distribution is gone can be removed with **Forget record** (no Linux command runs; restart Windows or run `wsl --shutdown` first). |
| Network shares | **Go to Network** discovers computers and devices on the network and lists each computer's shared folders (with Sign in / Sign in as someone else); browse supported UNC/Windows network paths, map/disconnect drives and add network locations; Windows credentials and availability govern access. | Conditional on network and Windows permissions; real-network scenarios pending. |
| Cloud drives | Create/manage rclone connections and mount them as Windows drives using WinFsp. Disabling app-side cloud use does not forcibly disconnect an active mount. rclone can't tell whether a program still has a file open on a writable drive, so Disconnect stops there and offers **Disconnect anyway** (also on the close screen), which still waits for uploads and keeps a cache with errors. Cancelling the browser sign-in leaves nothing to resolve. | Conditional on rclone + WinFsp and a configured account; live accounts/driver paths pending. Not a cloud synchronization client. |
| Disk management | Turn on **Disk management** in the Storage window to format a partition (NTFS, exFAT, FAT32 or ReFS), create, delete or resize partitions, and initialize a blank disk (GPT). Formatting, deleting and initializing require typing `ERASE`. Each change asks for administrator permission and runs in the elevated helper, which re-checks the disk identity and partition position before acting. | Built in, off by default; conditional on UAC. The disk Windows runs from is never offered, and boot/system/reserved/recovery partitions are refused. Never test on host disks without authorization. |

## Customize, extend and maintain

| Feature | How it works for the user | Availability / boundary |
|---|---|---|
| Appearance and accessibility | Themes, palette, font/icon choices, density, glass/backdrop, zoom, view and keyboard options. Automatic renderer prefers OpenGL on normal desktops and DirectX 12 in Sandbox/Remote Desktop; if OpenGL can't open the window (a Hyper-V console offers only OpenGL 1.1), the app restarts itself once with DirectX 12. Explicit graphics choice takes effect after restart. | Built in; high-DPI/accessibility and rebuilt Sandbox verification still pending. |
| Settings → Components | Detect installed dependencies, install/recheck missing ones on explicit request, then enable/disable their use *inside the app*. Existing external installs are not replaced or owned by Lucis Rover. | Conditional on WinGet/network/UAC/driver requirements. WSL install is separate; Windows Search is in-box. |
| Settings → Plugins | Discover `plugin.toml` packages, opt in individually and reload. Actions launch trusted external programs with the user's permissions; WebAssembly preview/column modules have no imports and bounded fuel/memory/output. | Built in; scripts are **not** a security sandbox. |
| Settings → Updates | Check a selected source, verify signed packages, install next version, switch/roll back installed versions. The launcher selects a healthy version on startup. | Conditional on a properly signed configured release. External apps are not updated by app ZIPs. Real signed A→B update still needs live proof. |
| Settings → About | See the logo and open the project page, issue tracker or releases on GitHub; inspect running build, detected component versions, copyright and offline project/dependency notices; preview diagnostics before copying them. | Built in; installed-payload/license readback is still in Goal 05. |
| Install and portable mode | Interactive setup offers missing Everything/Git/Cloud prerequisites, initially selected but individually optional; silent setup skips them. Per-user/all-users layouts support a versioned launcher. `portable.txt` beside the actual app EXE selects adjacent configuration. | Installer scenarios partially tested; `package.ps1` does not publish a separate portable archive. |

## Trust and current release boundary

Settings are stored in protected JSON; unreadable or future-version files are retained for review, not overwritten with defaults. The installed launcher can roll back a version that fails its startup-health check. Updates use an offline-root-certified release key and a package hash/signature; unsigned or untrusted updates are rejected. See [UPDATES.md](UPDATES.md) and [TECHNICAL_GUIDE.md](TECHNICAL_GUIDE.md).

**Verification is not a feature flag:** automated tests, both renderer UI smoke, a compiled stand-in installer and partial Sandbox installer logs exist, and on 2026-12-26 a Hyper-V VM passed clean, offline and already-equipped installs, accepted optional installs, a genuine signed A→B update, uninstall, the Recycle Bin and read-only and read-write WSL mounts; real cloud accounts and a rebuilt installed UI still have open acceptance tasks. Never interpret a feature listed here as proof of that environment-specific scenario.
