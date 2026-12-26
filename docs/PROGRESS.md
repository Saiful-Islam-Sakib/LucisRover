# Progress log

Read this first when resuming. Specs: [REQUIREMENTS.md](REQUIREMENTS.md), design: [ARCHITECTURE.md](ARCHITECTURE.md), toolchain: [BUILDING.md](BUILDING.md).

## Working agreement

- The agent is now Claude Code (most of this log was written by GitHub Copilot CLI). Its onboarding file is the root [`CLAUDE.md`](../CLAUDE.md); read it before this log.
- Built milestone by milestone (see the list in ARCHITECTURE.md). **Update this log at the end of every milestone and propose a commit**, so each commit is a safe point to stop or resume. Commits are made only after the owner approves the files and the exact Gitmoji message (see `CLAUDE.md`).
- Decisions already made (don't re-ask): Windows only; Linux partitions are read and written through WSL 2, read-only by default and read-write as an explicit choice per mount. Disk management (format, create/delete/resize partition, initialize disk) has **shipped** behind the off-by-default Storage "Disk management" setting; it never offers the Windows system disk, requires typing `ERASE`, and runs through the elevated helper (`crates/lucis-rover/src/features/disk_management/`, `crates/lucis-rover-helper/src/diskadmin.rs`).
- **Keep all documents current with every change** (user request, 2026-12-19): each feature/fix PR updates, where relevant, `README.md`, `docs/FEATURE_GUIDE.md`, `docs/REQUIREMENTS.md`, `docs/TECHNICAL_GUIDE.md`, `docs/ARCHITECTURE.md`, `docs/PLUGINS.md`, `website/` pages and this log.
- Ask the user before any push, PR creation or merge.

## Status

**Uninstall asks about optional packages (2026-12-26):** the owner's decision on the bundled
rclone kept after uninstall: ask. Setup records each WinGet package it installed and confirmed
(`optional-installs.ini` in the install folder, `[Installed by setup]`). An interactive uninstall
asks about the bundled `tools\rclone.exe` (default Yes) and about each recorded package that is
still present (default No, removed with `winget uninstall --exact --id <id> --source winget`),
then lists anything it could not remove. Packages that were already present are never offered;
a silent uninstall keeps everything. Live in `LucisTest`: setup over the existing install with
Everything ticked installed it and wrote `Everything=voidtools.Everything`; uninstall asked about
rclone, then Everything; answering Yes to both removed `tools\` and `Everything.exe` and left only
the update data (`trust.json`, config backups). The silent path was checked only by a static
assertion in `scripts/test-installer.ps1`.

**Fixes for the VM-test findings (2026-12-26):** after PR #24, the findings recorded below were
fixed; the bundled rclone kept after uninstall is handled by the entry above.

- Installer, checked live in `LucisTest` with a setup compiled there (Inno Setup 6 per-user,
  `/DAppVersion=0.1.2`, staged from the installed v0.1.2 files):
  - The Cloud task's status is short ("rclone detected, WinFsp detected"; "…; installs only what
    is missing" when something is missing), so its checkbox and caption stay in view.
  - A WinGet failure is shown in hex, and WinGet's offline codes (0x8A15000F source data missing,
    0x8A150045 source open failed, 0x8A150008 download failed, descriptions from
    `winget error`) and WinINet's 0x80072EE0–0x80072F8F range add "it could not reach its package
    source or download the installer; check the internet connection". Offline, Everything
    failed with 0x80072EE7 and the dialog showed that text.
  - `DirExistsWarning=no` with `ConfirmExistingDir`: the old install folder, holding only
    uninstall leftovers, went straight to the next page; `C:\LucisTest\fixture` still asked
    "already exists. Would you like to install to that folder anyway?". New static assertions in
    `scripts/test-installer.ps1` pass locally; the compile step needs Inno Setup, so CI runs it.
- Updates: curl exit codes 5, 6, 7 and 28 read "Couldn't reach the server. Check the internet
  connection." and other failures "The download failed (curl exit code N)", instead of "Update
  download failed" for every request (`curl_failure` in `services/update/delivery.rs`, unit test).
- Components: "Not checked yet. Press Recheck components." replaces "Not verified" before the
  first recheck.
- `NOTICE` points to Settings > About > Licenses & credits > Compiled Rust dependency notices.
- Top bar: at narrow widths the search box shrinks to 100 points and the content-search and
  palette buttons are left out (both keep their shortcuts and palette entries) before anything
  runs past the edge (`nav_widths` in `views/topbar.rs`, unit tests; captured at 640 and 1000
  points). New smoke scene `main-narrow` (640x400).
- Accessibility: hand-drawn buttons now report the Button role through `ButtonRole` and
  `icon_button`/`command_button` (caption buttons, New tab, Workspaces, Settings, the bookmark
  star, breadcrumbs, the address area, the search box's side button), and the search box and
  address field have names. UI Automation on the host: 106 buttons, every named Custom element
  gone; 12 unnamed Custom elements remain (layout regions).
- Found while testing: the VM reported a battery, and scheduled tasks default to not starting on
  battery and stopping when power changes, which stalled the test helpers until they allowed it.
- Checks: fmt, Clippy, 1,382 workspace tests, UI smoke (19 scenes) with wgpu and glow, perf gate.

**Remaining Goal 05 scenarios, live check 2.3, DPI and accessibility passes in the VM, and
fixes for the uninstall entry and two WSL gaps (2026-12-26):** in the Hyper-V VM `LucisTest`
(Windows 11 Pro 26300, WSL 3.0.5.0, Ubuntu 24.04 imported offline from the cloud-images rootfs
with a verified SHA-256), with the published v0.1.2 installer, a release build of the address-bar
fix and debug builds of this branch, through the scripted-input harness and UI Automation, with
the owner clicking each UAC prompt.

- **2.3 passed.** A 1 GB VHDX added to the VM as a SCSI disk, GPT with a Linux partition
  formatted ext4 inside WSL. **Mount read-only**: UAC, the helper ran `wsl --mount --bare`, the
  app mounted the exact partition with `ro,noload` (`findmnt`: `ro,norecovery`; `touch` failed
  with "Read-only file system"), a tab opened at `physicaldrive1-part1` and Quick Look read the
  test file. **Unmount** ran `umount`, then UAC, then the helper detached the disk; Windows
  showed it Online again. A cancelled Unmount UAC prompt was handled safely (state unknown, no
  retry). The disk was removed and deleted afterwards.
- Fixed (found in 2.3): the first mount failed with "Couldn't read WSL mount state: It took too
  long" when Ubuntu was stopped on a freshly booted VM, because the `uname -r` check that wakes
  WSL had the 30-second read limit. Mount changes now begin with a separate start step with a
  3-minute limit (`Bridge::start`, `START_TIMEOUT` in `services/wsl.rs`); the test bridge fails
  any test whose kernel check uses the ordinary read. A warm restart now took 8.4 s
  (`wsl --shutdown`) and 5.2 s (distro only). The full mount was not repeated on a cold VM.
- Fixed (found in 2.3): in the Storage dialog the partition buttons sat in one row, so
  **Unmount** of a mounted Linux partition was pushed past the right edge. The row now wraps
  (`partition_row` in `features/storage/view.rs`); checked live in the VM.
- Fixed: copies within one WSL distribution lost their Linux permissions (9P creates files with
  default modes). After a copy whose sources and top-level results are all in one
  distribution, the app copies each source's permission bits onto its copy inside Linux
  (`chmod --reference`, folders recursively, symbolic links skipped), as the distribution's
  default user, in chunks well under the command-line limit; a failure is a warning on the
  finished copy (`keep_linux_modes` in `features/jobs/controller.rs`, `linux_copy_pairs` and
  `copy_linux_modes` in `services/wsl.rs`). Renamed copies ("x - Copy") and copies between
  Windows and Linux are left as before. Live in the VM, the same copy of a 600 file, a 755
  script and a 700 folder holding a 640 file gave 644/644/755/644 with the release build and
  600/755/700/640 with this branch.
- Fixed: after an in-app update Windows' Apps & features entry kept the old version. After the
  startup health acknowledgement the app now sets `DisplayVersion` and, when it is still the
  name setup wrote, `DisplayName` of the per-user entry
  `{6F1C2B9E-3D4A-4C8E-9B7F-2A5D8E1C4B60}_is1`, but only when its `InstallLocation` resolves to
  the running install's folder (`lucis-rover-launcher/src/uninstall_entry.rs`, registry access
  in `lucis-rover-platform/src/uninstall_entry.rs`). It never creates an entry; per-machine
  entries (HKLM) need elevation and are left to setup. A failure is a notice. Live in the VM:
  after a silent per-user install of v0.1.2, the entry was set back to 0.1.1 and this branch's
  build put in `app\0.1.2`; one start changed it to 0.1.2. The same build started from another
  folder left the entry alone.
- **Offline install passed.** With the VM's network adapter disconnected, v0.1.2 setup with all
  three optional components ticked installed the app and the bundled rclone, started WinGet three
  times and listed each failure with exit code -1978335217 (0x8A15000F) and "No automatic retry
  was made". The app ran offline; Updates reported curl's "Could not resolve host"; Components
  showed "Not verified" until **Recheck components**, then rclone 1.76.1 managed by Lucis Rover
  and the others with Install buttons.
- **Already-equipped machine and accepted optional installs passed.** Settings › Components ›
  Install Git ran WinGet and installed Git 2.56.1 (the close guard showed "A component request is
  still running" meanwhile). Setup then greyed out the Git row ("Already detected; setup will
  leave it unchanged"); with Cloud ticked, WinGet installed WinFsp 2.2.26323. Uninstall removed
  the app and kept Git and WinFsp.
- **Settings › About passed:** version 0.1.2, build `45b054d7cd6d` (the `v0.1.2` tag's commit),
  x86_64, Windows 10.0.26300; installed components rclone 1.76.1 (bundled), WinFsp 2.2.26323.0,
  Git 2.56.1, WSL 3.0.5.0; the system-information preview appears before copying; the notices
  are present.
- **Recycle Bin passed:** Delete sent a file to the Bin (checked through `Shell.Application`);
  Ctrl+Z after an app restart restored it with its content and left the Bin empty;
  Shift+Delete asked for confirmation, Cancel kept the file and confirming removed it without
  using the Bin.
- **High-DPI pass:** Windows scaling set through `LogPixels` and a VM reboot at 125 %, 150 %
  and 200 %: the main window, Settings, Storage and the 640-pixel dual pane lay out correctly;
  at 200 % the Settings sidebar scrolls.
- **Accessibility pass:** UI Automation shows the AccessKit tree: window title, tabs, the
  Navigation tree with expand buttons, toolbar buttons named with their shortcuts, breadcrumbs,
  column headers and the Files list with named items. Keyboard only: Tab moves focus visibly,
  arrows and Enter open folders, Ctrl+L takes a typed path, Shift+F10 opens the context menu.
  Narrator was not run.
- Found, not fixed: the installer's Cloud task label is too long, so its checkbox scrolls out of
  view on the partly-equipped page; setup shows WinGet's raw exit code instead of "no internet";
  Updates says "Update download failed" for a failed release check; Components shows "Not
  verified" before the first recheck; a reinstall warns "Folder exists" because of files
  uninstall leaves; the bundled `tools\rclone.exe` (84 MB) and its licence stay after uninstall
  (`uninsneveruninstall`); `NOTICE` names "Third-party notices" but About calls the section
  "Compiled Rust dependency notices"; at the 640-pixel minimum width the search box is cut off
  at the right edge; most buttons have the UIA role Custom rather than Button and the search box
  has no accessible name; the VM's inventory warns "Disk 0 media type is unavailable
  (0x8007001F)".
- Goal 05 still needs cloud accounts. Checks: fmt, Clippy, the workspace tests, UI smoke with
  wgpu and glow, and the perf gate pass.

**Goal 05 install/update/uninstall in a VM, live check 1.9, and the address-bar star
(2026-12-26):** run in the Hyper-V VM `LucisTest` (clean Windows 11 Pro 26300, WinGet present,
no PowerShell 7 or Git) with the published v0.1.1 and v0.1.2 installers, whose SHA-256 matched
each release's `SHA256SUMS.txt`. Setup pages were driven through UI Automation, the app through
the scripted-input harness, with a screenshot and process log for each step.

- Clean per-user install of v0.1.1, every option unticked: setup preselects Everything, Git and
  rclone/WinFsp in v0.1.1 and v0.1.2 (the `.iss` on `dev` now leaves them unticked); all three
  and the desktop shortcut were unticked, and the Ready page listed no tasks. Result: launcher,
  `versions.json` and `app\0.1.1` (app, helper, LICENSE, NOTICE, THIRD-PARTY-NOTICES) under
  `%LOCALAPPDATA%\Programs\LucisRover`, a per-user uninstall entry and a Start-menu shortcut,
  no desktop shortcut. No `winget`, `msiexec` or download process started during setup, and
  Everything, Git, rclone and WinFsp stayed absent.
- Signed in-app update: v0.1.1 offered 0.1.2 by itself; **Install 0.1.2** read the release,
  `update.json` and signatures with `curl.exe` and downloaded the package (512 MiB limit), then
  staged `app\0.1.2` and set `versions.json` `current` to 0.1.2 ("Restart to start using it").
  The next start ran `app\0.1.2` ("You have the latest version"); 0.1.1 was kept. v0.1.1 starts
  `curl.exe` by bare name (pinned to System32 since #14).
- Repair/upgrade with the v0.1.2 setup: it kept the per-user mode, re-ticked the three optional
  components (unticked again), and only ran `LucisRover.exe --select-installed-version "0.1.2"`.
  The uninstall entry then read 0.1.2.
- Uninstall: removed the programs, both versions' binaries and notices, `versions.json`, the
  uninstall entry and Start-menu folder. Left, as `docs/UPDATES.md` allows: `trust.json`,
  `update-artifacts.json`, `.started-ok` markers and the 0.1.1 configuration backup. Other
  software (OneDrive, WSL, Edge, WebView2, Copilot) and the long-path setting were untouched.
- Found: after an in-app update the Windows uninstall entry keeps the old `DisplayVersion`
  (0.1.1 until setup ran again); nothing in the app writes it. Not fixed. *(superseded
  2026-12-26: fixed, see the entry above.)*
- Live check 1.9 passed: UAC, `reg.exe` started by the app, `LongPathsEnabled=1`, Settings shows
  "On in Windows".
- Drive-health follow-ups: on a cold boot of the VM the helper's health query took 6.7 s, then
  3–5 s, so the earlier 30-second timeout was the VM's first boot after setup, not a cold start;
  the limit stays. Opening Health without **Read more** started no helper and no UAC prompt in
  two minutes; the host's two helper launches from one Health click did not reproduce.
- Fixed: at narrow widths the address bar's current folder ran under the bookmark star, because
  the deepest breadcrumb was always kept even when wider than the box and the "…" marker was not
  counted. `fit_crumbs` in `views/topbar.rs` now measures with the drawn spacing and, when even
  the current folder does not fit, shows it alone, shortened, without the marker. Unit tests;
  captures at 700x500, 640x420 dual pane and 1200x760 were checked by eye.
- Not run yet: offline install, already-equipped machine, accepted optional installs, Settings
  › About against installed components, Recycle Bin, cloud accounts, 2.3. Goal 05 stays open.
  *(superseded 2026-12-26: all but cloud accounts passed, see the entry above.)*

**Live checklist sections 2 and 4, and two disk-management fixes (2026-12-26):** host UAC is set
to elevate without prompting, so the elevated steps ran in a Hyper-V VM (`LucisTest`: Windows 11
Pro 26300, unactivated, local account, Windows Update off) on a release build, through the same
scripted-input harness, with the owner clicking each UAC prompt in the VM window.

- Passed on `5692b70`: 2.1 (UAC, helper started, "No problems reported", wear 0%; NVMe log and
  temperature unsupported on a virtual disk), 2.2 (UAC declined: "Couldn't start the elevated
  storage helper: The operation was canceled by the user.", no helper), 4.1 (the Windows disk
  says "Windows runs from this disk, so it can't be changed here." and offers no actions).
- Failed on `5692b70`, fixed here: 4.2. A blank 1 GB VHDX, which `Get-Disk` calls RAW, showed as
  "MBR" with **New partition…** and no **Initialize disk…**: `IOCTL_DISK_GET_DRIVE_LAYOUT_EX`
  answers MBR, no entries, signature 0 for a blank disk. `layout()` in the platform `storage.rs`
  now reads that as RAW.
- Failed after that fix, fixed here: once initialized, the disk was treated as the Windows disk,
  because `is_windows_disk` counted the Microsoft reserved partition that Windows adds to every
  GPT disk. `marks_windows_disk` now leaves MSR out (EFI system, recovery, MBR 0x27/0xEF and the
  Windows volume still count); WSL mounting uses the same rule. The helper's own check (the
  disks under the Windows volume, `windows_system_disks`) was already right. Unit tests cover
  both fixes.
- Passed on the fixed build: 4.2 (GPT, 16 MB MSR plus free space), 4.3 (1,003 MB NTFS `LUCISTEST`,
  D:), 4.4 (reformatted `FORMATTED`; a marker file written and read back), 4.5 (shrunk to 512 MB,
  grown to 921 MB, marker kept each time), 4.6 (partition deleted, only MSR left), 4.7 (`erase`
  in lower case leaves the button disabled; UAC declined on Delete leaves the partition and file
  unchanged). Disk 0 kept its four partitions throughout. The VHD was detached and deleted.
- Seen once: the first 2.1 attempt in the fresh VM ended with "It took too long and was
  stopped." because the helper's 30-second limit on the `Get-StorageReliabilityCounter` PowerShell
  read ran out on a cold machine; the retry answered in 4 s. On the host, one Health click
  caused two silent elevations about 30 s apart, possibly the same limit. Not changed yet.
- Not run: 1.9 and 2.3 (needs WSL and an ext4 disk in the VM). Goal 05 is unchanged.

**Live checklist run and 640-pixel toolbar fix (2026-12-25):** `docs/LIVE_TESTS.md` was run on
`dev` at `5e499c8` (debug build), through the app's scripted-input harness (owned config and
fixtures, process log per step), not by hand:

- Passed: 1.1 (`C:\Program Files\PowerShell\7\pwsh.exe`), 1.2 (Windows PowerShell 5.1 from
  System32 with `pwsh` off `PATH`), 1.3 (`wt.exe -d <folder>`), 1.4 (`C:\WINDOWS\system32\wsl.exe
  --distribution Ubuntu --cd <folder>`), 1.5 (distros listed; no `wsl.exe` start involved),
  1.6 (LINUX section: kind, `rwxr-xr--` 0754, owner, inode, ext2/ext3; no `wsl.exe` start),
  1.7 (`C:\WINDOWS\explorer.exe ftp://127.0.0.1/`), 1.8 (`C:\WINDOWS\system32\control.exe
  /name Microsoft.NetworkAndSharingCenter /page Advanced`, which Windows 11 forwards to Settings
  › Advanced sharing settings), 3.2 (More lists the folded commands, enabled; no plugins
  installed, so plugin entries were not seen).
- Failed: 3.1 at the 640-pixel minimum window width: in dual pane, New folder drew over Sort in
  both panes. Fixed here with a last `Fit::FoldNew` step that moves New folder into More and
  draws no left pill; a unit test and the new `dual-narrow` smoke scene (640x400) cover it.
  Because the strip keeps 16 points between its halves, New folder now also folds at 700 pixels,
  where it previously sat about 5 points from Sort.
- 3.3: the View menu sets the setting, but the details pane needs a pane wider than 556 points
  (`pane_view.rs`), which is never the case while the Details button is hidden. Not a
  regression; the checklist now says so.
- Skipped: 1.9 (long paths already on; needs UAC). Not run: all of section 2 and section 4,
  which need UAC approval and an administrator shell. Goal 05 is unchanged.
- One first run of 1.1 logged four `pwsh` processes under one parent; the parent was not
  recorded as the app, and a rerun with the app's process id showed one shell. Not reproduced.

**Settings glass contrast (2026-12-25):** with Liquid Glass, the Settings sheet's fill was
92–95% opaque, so the file list behind it showed through as ghost text ("New folder", "Sort",
file names and dates) under the settings text, at every glass level. The sheet now paints its
own opaque backing: its glass fill over the wallpaper as the window shows it there
(`theme::paint_glass_sheet`), plus its border, so it keeps the wallpaper's colours without the
text behind it. Classic (non-glass) Settings are unchanged. Unit tests cover the compositing;
Settings captures in light and dark with Strong glass over the Sunset wallpaper, the default
dark look and classic light were compared before and after by eye (classic light: 0.05% of
panel pixels differ, from pointer hover). Other glass popups and dialogs keep their
translucent fill.

**Narrow pane toolbar and live checklist (2026-12-25):** pane toolbars no longer overlap in
narrow panes. `views/strip_fit.rs` measures the strip with the same widths the buttons use and
picks the first step that fits: all labels, short labels, icons only, no Details button (the
View menu still toggles it), Terminal and plugin buttons in More, then the edit commands in
More too. Unit tests cover the steps; the `main` and `dual` smoke scenes were checked by eye at
the default size and at 1024x760, and the website's `dual.jpg` was regenerated. The More menu
entries were not opened in a smoke scene. `docs/LIVE_TESTS.md` is the manual pre-release
checklist for the full-path launches (#17), the elevated helper, this toolbar and disk
management on a throwaway VHD; none of it has been run yet.
*(superseded 2026-12-25: sections 1 and 3 were run, see the entry above.)*

**Rust version pinned (2026-12-25):** `rust-toolchain.toml` pins Rust 1.101.0 (GNU host, clippy,
rustfmt, wasm32 target). CI's setup action sets the GNU default host and installs exactly that
file's toolchain instead of the latest stable, after Rust 1.101.0 failed every PR with a new
Clippy lint. Bump the version on purpose in its own PR.

**Documentation accuracy review (2026-12-25):** all documents were checked against the code
and local git history, and clear errors were fixed. Dated claims in this log that are no
longer true were kept and annotated with `*(superseded 2026-12-25: …)*` notes rather than
rewritten. The root `CLAUDE.md` was added as the onboarding file for Claude Code (`d3d041d`).

**Code follow-ups from the review (2026-12-25):** merged into `dev` as #13, #14, #15, #17 and #18.
Rust 1.101.0 (2026-12-22) added a Clippy lint that failed CI on every PR; #18 fixed the one
existing hit. #17 starts Windows' own programs (PowerShell, WSL, Explorer, Control Panel,
`reg.exe`) by full path, including in the elevated helper, and adds the rule to
`CONTRIBUTING.md`; 1,362 workspace tests passed and CI passed, but the terminal, WSL mounts and
helper drive health were not exercised live. Commits from here on use Gitmoji subjects, checked
by `.githooks/commit-msg`, and are proposed for approval first.
The original three branches: `feature/workflow-names` (`9db00a5`) names the tagging workflow
"After merge to master" in `release.yml` and the release PR body. `feature/pin-system-curl` (`fd6cca7`) makes the update
downloader run `%SystemRoot%\System32\curl.exe` by full path, with a test. `feature/about-logo-links`
(`ffbecdd`) shows the logo and project/issues/releases links in Settings > About, with tests;
the about and about-narrow smoke scenes pass on glow and wgpu. On the code branches, strict
Clippy and `cargo test --workspace --locked` pass (1,363 passed, 0 failed, 17 ignored on the
About branch) and all 17 smoke scenes pass on wgpu at 1024x760.

**CSV/TSV table in Quick Look (2026-12-18):** Space opens `.csv` and `.tsv` files as a
paged table with a Raw text toggle. TSV uses tabs; CSV picks comma or semicolon from the
first rows. There is no header row: columns are labelled "Column 1", "Column 2", and so on.
Pages hold 20, 50 or 100 rows; the choice is kept until the app closes. Files of any size
stream from disk in 64 KiB chunks through one quote-aware parser (quoted cells may contain
delimiters, `""` and line breaks; CRLF, blank lines and a missing final newline are handled).
Counting jumps between quotes and line breaks with `memchr` and must match the byte-by-byte
parser exactly (randomized equivalence test); `table_count_speed` (ignored benchmark) measured
1,647 MiB/s in memory vs 346 MiB/s byte by byte, about 1 GB/s from a cached file. The count
runs in the background with live progress and shares a byte position every 1,000 rows with the
viewer, so the page box (type a number, press Enter) jumps directly to any page already
counted ("of N+" while counting); Last appears once the total is known. An unclosed quote marks
the total as "about". Raw text shows the page's exact bytes with a row-number gutter (only the
first line of each row is numbered) and draws only visible lines; a page over 2 MiB is cut
after its last complete row with a notice. Copy page copies the raw text. If the file changes
while open, Quick Look asks to be reopened; closing Quick Look cancels the count. Cells are
limited to 4 KiB and rows to 256 columns for display. Plugin previews still take precedence;
the Details pane is unchanged. Smoke scenes: `table`, `table-raw`.

**Rendered Markdown in Quick Look (2026-12-18):** Space opens `.md` and `.markdown` files
in Rendered mode with a Source toggle. The Details pane is unchanged. The native preview
supports standard Markdown and GitHub-style tables, task lists, and strikethrough. Links
open only on click; heading links stay in Quick Look. Local images load in a background
task. Remote, network-share, and unverified reparse paths require approval per image or
for all images in the current document. Embedded HTML starts as text and has its own
approval; only supported formatting is rendered, with the same image rules. Approvals
are discarded when Quick Look closes or switches files. Rendering is limited to 256 KiB
of source and 32 images per view (8 MiB and 16 megapixels per image, downscaled for display).

**git-flow branching model (2026-12-18):** at the user's request the repository moved from
"branch + PR into master" to git-flow (decisions recorded with the user; see CONTRIBUTING.md
"Branches and releases"). `dev` is the new default branch; `feature/*` branch from dev;
`release/x.y.z` (per version, deleted after merge) branch from dev via the new **Start release**
workflow, which bumps the version in the branch's first commit and opens the PR into master;
`hotfix/x.y.z` branch from master. Merges into master are auto-tagged `vX.Y.Z` and back-merged
into dev by **After merge to master** (`after-merge.yml`, uses the `FLOW_TOKEN` secret so the
tag and PR start other workflows). The Release workflow's one-click bump that pushed to master
was removed; Run workflow on a release/hotfix branch now builds a release candidate
`vX.Y.Z-rc.N` published as a GitHub pre-release (the build carries the full RC version via the
new `scripts\set-version.ps1`; in-app updates use `/releases/latest`, which excludes
pre-releases). Stable tags must point to a master commit. Checks/Regression run on every PR and
on pushes to master and dev; the release cache now warms on dev because tag runs can only
restore default-branch caches. `cmp_versions` now orders pre-release identifiers per SemVer
(`rc.2` < `rc.10`). `scripts\release-key.ps1` opens a PR instead of pushing. git-flow-next 2.1.0
is installed locally (`%LOCALAPPDATA%\Programs\git-flow-next`, checksum verified); its shared
config is committed as `.gitflow`. Local checks: `test-installer.ps1` (new release-workflow
cases: stable/RC tags, RC numbering, reruns, master ancestry, pre-release publication — it
caught a splatting bug that would have broken `--latest`), launcher tests, clippy, fmt and
actionlint 1.7.12 on all workflows. **Live validation (2026-12-18):** branch rulesets are active
and `FLOW_TOKEN` is configured. Release-cache warm run `50240670117` completed on `dev` and
saved the release cache. Start release run `50243913512` successfully created
`release/0.1.2` and [PR #8](https://github.com/Saiful-Islam-Sakib/LucisRover/pull/8) to
`master`; Checks, Regression UI smoke and perf all passed. **RC validation:** approved release
run `50294189477` succeeded and published [v0.1.2-rc.1](https://github.com/Saiful-Islam-Sakib/LucisRover/releases/tag/v0.1.2-rc.1)
as a pre-release from `release/0.1.2`. **Stable release/back-merge validation:** PR #8 was
merged into `master`; After merge run `50300207970` successfully created tag `v0.1.2` and
opened [back-merge PR #10](https://github.com/Saiful-Islam-Sakib/LucisRover/pull/10).
Stable release run `50300262003` published [v0.1.2](https://github.com/Saiful-Islam-Sakib/LucisRover/releases/tag/v0.1.2)
with the installer, update ZIP, `update.json` and `SHA256SUMS.txt`; its first attempt hit a
transient timeout in `excess_mutation_output_is_drained_without_stopping_the_owned_effect`,
but the targeted local test and workflow retry passed. PR #10's checks passed and it was merged
into `dev` (`d5c7ca7`), completing the back-merge test.

**Workflow performance (2026-12-18):** added a dedicated release-cache workflow that warms the
release-profile dependencies and application packages on relevant master pushes, weekly, or
manually; Release restores that cache. The 100,000-file perf fixture now uses parallel file
creation instead of a sequential PowerShell loop. Increased the two PowerShell-backed Windows
test timeouts from 15 to 60 seconds to reduce failures on busy hosted runners. Local and PR checks
pass. The first master cache warm (run `50138380358`) succeeded: its release build took 12m59s
and saved a 710 MB cache on `refs/heads/master`. Actual release-time savings remain unmeasured
until a later release uses it. PR #5 limits cache warming to Cargo manifests, the lockfile,
Cargo configuration and shared setup changes; source-only pushes do not trigger it. This change
does not alter the release LTO settings.

**Release v0.1.1 (2026-12-17):** patch release for the new logo, prepared through PR #2
(version bump + `docs/release-notes/v0.1.1.md`) and published by tagging the merge commit
`22b73f8`. Release run `50119418686` ran Checks and Regression in parallel (first use of the
Regression release gate; both passed) before building, signing and publishing. Verified
afterwards: v0.1.1 is the public latest release with setup EXE, update ZIP, `update.json`
(version 0.1.1) and `SHA256SUMS.txt`; all checksums match; the published installer and the
`LucisRover.exe` inside the update ZIP carry the new icon. Changes now go through branches
and pull requests (see CONTRIBUTING.md); PR #1 fixed the Pages deploy (separate build/deploy
jobs) and removed duplicate PR runs.
**CI caching and release gating (2026-12-17):** before this change each push restored three
separate Rust caches (Checks 1.7 GB, UI smoke 1.3 GB, perf 0.45 GB; ~45 s restore for Checks)
and the repository used 9.95 GB of the 10 GB Actions cache limit. The setup action now sets
`CARGO_PROFILE_DEV_DEBUG=0` and accepts `cache-key`/`save-cache`; Checks, UI smoke and perf
share the `debug` cache that only Checks saves. Release now needs both Checks and Regression
(`regression.yml` gained `workflow_call`, with the same caller-aware concurrency guard as
`ci.yml`). The Website workflow runs `scripts/check-website.ps1` (local links, assets and
`#fragment` targets) before deploying. actionlint passes on all workflows.
**Brand identity (2026-12-17):** new logo designed with the user layer by layer: no
container, classic folder, `>` prompt leading into a file tree, blue→purple gradient with a
white mark (sources and guide: `assets/brand/`). `scripts\brand-icons.ps1` renders the SVGs
with headless Edge into `lucis-rover.ico` (16–256 px; ≤24 px use the simplified
`lucis-rover-small.svg`), `lucis-rover-256.png`, and the website copies. `build-support/
windows_icon.rs` embeds the icon in `LucisRover.exe`, the launcher and the elevated helper by
writing a `.res` and converting it with binutils `windres` (no C preprocessor needed, so CI's
binutils-only MSYS2 setup works); the existing manifests remain intact (verified via
`FindResource`). The app sets the same artwork as the window icon (eframe otherwise uses its
egui default); the live window reported 48/24 px icons with the logo. The installer uses it
via `SetupIconFile`. Website pages and README use the new logo; favicons are `favicon.svg`
(small drawing) plus `favicon.ico`.
**Project website (2026-12-17):** static site in `website/` (plain HTML/CSS + a small script
that points Download buttons at the latest release's `LucisRover-*-setup.exe` via the GitHub
API, falling back to `/releases/latest`). Pages: home, features, download (requirements,
SmartScreen guidance, SHA-256 verification, SignPath "Code signing policy" wording), code
signing policy, privacy, 404, robots/sitemap. Deployed by `.github/workflows/pages.yml`
(GitHub Pages, Actions source) on pushes touching `website/**`:
https://saiful-islam-sakib.github.io/LucisRover/. Screenshots come from the real app via
`scripts\website-screenshots.ps1` (release build, wgpu, fresh configs, generic sample on a
temporary SUBST drive so no personal paths appear; JPEG output). Re-run it after UI changes.
Known UI issue visible in `dual.jpg`: narrow per-pane toolbars overlap the terminal/sort icons.
*(superseded 2026-12-25: fixed; narrow toolbars now fold buttons into More, see Status.)*
**Website feature coverage (2026-12-17):** `features.html` now has eight chapters (navigate,
find, safe operations, archives, storage/Linux, network/cloud, customize, plugins/updates)
with availability badges, a sticky chapter bar and an Explorer comparison; new
`technology.html` covers process model, crate layers, concurrency, persistence, signed
updates, plugins, the WSL backend and CI gates. `site.js` adds a screenshot lightbox and
active-chapter highlighting. The screenshot script now captures 28 scenes (`-Scenes` selects
a subset; scene definitions are in the `$all` table). Scene safety rules: `delete` uses
Shift+Delete so only the confirmation is shown (a plain Delete once recycled a sample file,
which was removed from the Bin); `terminal` starts `pwsh -NoProfile` because a host profile
prompt can show user/machine names; `storage` is cropped (`cropHeight`) to hide the drive-alias
row, which shows the host repository path. A no-mutation guard now fingerprints the disposable
fixture (paths + SHA-256) and reads the Recycle Bin item count before the run, rechecks both
after every scene and stops on any change; all 28 scenes pass it. Review every image before
publishing.
**First public release (2026-12-17):** tag `v0.1.0` ran the Release workflow (run
`50000703199`): checks, build, packaging, draft readback and publication all succeeded.
https://github.com/Saiful-Islam-Sakib/LucisRover/releases/tag/v0.1.0 is the public latest
release with the installer, update ZIP, `update.json` and `SHA256SUMS.txt`. Binaries are not
Authenticode-signed; Windows may show SmartScreen warnings until SignPath signing is active.

**SignPath Foundation preparation (2026-12-17):** added root `CODE_SIGNING.md` and
`PRIVACY.md`, a README "Code signing policy" section, and release-note links to both pages.
The privacy policy reflects the code: no telemetry/analytics/crash reporting; the default
startup update check contacts GitHub (Manual disables it); WinGet/GitHub component requests run
only after explicit setup/Components choices. The signing page states the application is
pending and that no published binary is Authenticode-signed yet. Remaining SignPath prerequisites
outside the code: a published release *(superseded 2026-12-25: v0.1.0, v0.1.1 and v0.1.2 are published, see the release entries above)*, verifiable project reputation, GitHub/SignPath MFA, and
after approval Windows product name/version metadata in each signed executable plus a CI signing step.

**Public open-source publication (2026-12-17):** at the user's explicit request,
`Saiful-Islam-Sakib/LucisRover` is now a **public** GitHub repository under the existing
Apache-2.0 license and approved copyright notice. README and delivery instructions now reflect
public source/download access. No binary release was published *(superseded 2026-12-25: v0.1.0 was published later the same day, run `50000703199`; v0.1.1 and v0.1.2 followed, see the entries above)* and Authenticode signing has
not been enabled; making the source public does not itself obtain SignPath approval.

Before changing visibility, a local redacted Gitleaks scan covered all 771 commits. Its two
findings were historical release-certificate public keys, confirmed against their accompanying
public-key files. A separate exact-value scan of all 3,475 historical blobs found neither of
the current private signing keys. No private-key values were printed or added to the repository; private
key/credential ignore rules remain in place. These checks are publication precautions, not a
claim of a complete security audit. Existing historical private-repository notes below describe
the state at their respective checkpoints.

**Installer and GitHub Releases (2026-12-17):** setup now displays the actual
project license and project/support/releases links, requires explicit opt-in for the Windows
long-path setting, and no longer recursively deletes untracked versions/downloads on uninstall.
Packaging uses the committed lockfile, cryptographically validates its release key/certificate
against the app's public root before staging, checks the exact update ZIP contents and writes
`SHA256SUMS.txt`. No signing keys were rotated.

The Release workflow supports default-branch patch/minor/major dispatch and matching version
tags, fixes tag-triggered release notes, uploads only exact current-version assets, and verifies
downloaded draft assets before publishing. Failed dispatch retries recognize only their own
already-created release tag. The existing matching release key is now configured as the
repository's encrypted `RELEASE_KEY` Actions secret; the root private key was not uploaded.
The repository remains private, and no version/tag/release has been published for this task. *(superseded 2026-12-25: the repository became public on 2026-12-17 and v0.1.0, v0.1.1 and v0.1.2 were published, see the entries above; the current version is 0.1.2 in `crates/lucis-rover/Cargo.toml`.)*
README, BUILDING and UPDATES document downloads, operation, visibility and Authenticode limits.

The expanded installer suite passes, compiling a 2,131,838-byte stand-in installer and
exercising asset selection/hash/incomplete-ZIP rejection plus real owned-Git version-bump,
retry and foreign-tag refusal. Mocked publication additionally checks exact uploads, altered
download refusal and published-release immutability; it exposed a relative-path/.NET working
directory mismatch in ZIP validation, now fixed by resolving asset directories first.
The release-tool tests (two), strict release-tool Clippy/build,
formatting, YAML and all ten embedded PowerShell blocks pass. Inno Setup and Git's GnuPG
are available on this host, and the real release-key preflight passes. A production package
build now succeeds. The first real builds exposed a reserved PowerShell `$HOME` assignment,
Git's MSYS GnuPG path/socket assumptions, and a Schannel handshake failure at the separate
rclone download host. Packaging now uses the official GitHub release's signed `SHA256SUMS`
asset and an isolated public verification keyring with relative paths. Its pinned signer,
signature and archive-hash checks are unchanged; no TLS or signature verification was bypassed
and no GnuPG agent/keyserver daemon is required.

The local `dist\LucisRover-0.1.0-setup.exe` is **33,740,027 bytes**, SHA-256
`eb02b34bd78cc1aeb38cce9e762d4b73459ba4667e4040b762794eff89172af6`.
The signed update ZIP is **16,642,259 bytes**, SHA-256
`59e3fd0fb4c0d864083cb38be559dfc32a614214eb1ebf2a153d3ae2fb1531c1`.
It contains exactly the app/helper/lifecycle marker and three legal files. Independent Python
Ed25519 verification confirms the release certificate and package signature; built/staged/ZIP
bytes, x64 PE targets, exact notice bytes and every `SHA256SUMS.txt` entry match.
The installer bundles rclone **v1.76.1**, verified archive SHA-256
`DD427474E0CDB8BF1461C742340C893F153EC7BEDE92E5C1C80659248EC1DFA8`, with its matching
upstream MIT notice. The final installer regression suite passes again.
Implementation checkpoint `033324d` is pushed and passes hosted Checks `49880232836` and
Regression `49880233223`. The subsequent packaging fixes are covered by the successful real
build and final installer suite above, not a hosted Release publication.
Installer execution, Authenticode publisher signing and the user's excluded live scenarios
remain deferred; Goal 05 is not marked complete.

**Live WSL checks (2026-12-16):** on the user's Windows PC, Ubuntu and docker-desktop are both
registered as WSL 2 distributions; Ubuntu was running and docker-desktop stopped. The actual
Lucis Rover debug UI displayed both under Linux, opened Ubuntu from the sidebar, and rendered
its root listing (23 entries). A six-entry Linux fixture verified app listing of a dotfile,
case-distinct names, a symbolic link, a 0640 file and a spaced name. The first UI create/rename
attempt exposed Win32 error 50 because WSL 9P rejects the modern file-ID query. A legacy
handle-identity and DOS-volume-path fallback now retains object verification. The final rebuilt
app's UI passed create/rename, content-verified copy, directory move and permanent delete in
fresh WSL fixtures; all were checked from Linux, and the fixtures were cleaned. Copy content
matched, but mode 0600 became 0644, so POSIX-mode preservation is not claimed. A separate
external-drop attempt and app symlink-following remain unverified. Ubuntu was not stopped and
no disk was mounted; distro auto-start and `wsl --mount` remain open. WSL refresh is manual
(F5). Focused platform tests and the evidence/scope are at
[live WSL checks](plans/optional-integrations/evidence/2026-12-16-wsl/README.md). *(superseded
2026-12-26: copies within one distribution now keep their permissions, `wsl --mount` passed live
check 2.3, and mount changes wait up to 3 minutes for a stopped distro; see the Status entry.)*

The final WSL fallback worktree passes `cargo fmt --all -- --check`, strict locked
workspace Clippy, locked workspace build and locked workspace tests (**1,341 passed, zero
failed, 16 ignored**). The new platform regression checks fallback identity remains stable
and distinct across share roots, file indexes and lossless UTF-16 names.

### Current priorities after the refactor (2026-12-11)

*(superseded 2026-12-25: this table is historical. It predates the releases, CI release gating, git-flow and the Quick Look preview work recorded above. Current priorities are in the root `CLAUDE.md` under "Current priority".)*

**History rewrite (2026-12-14):** before the first GitHub push, every commit's author and
committer were changed to `Saiful Islam Sakib <saifulislam.sakib96@gmail.com>`; file contents are
unchanged. All commit hashes changed, and the hashes recorded in this log and `PERF.md` were
remapped to the rewritten commits. Hashes quoted inside older commit messages still name the
original commits.

The original 397 refactor items are complete at `275b21d`. The following is new follow-up
work authorized by the user, not a claim that untested integrations are finished:

| Priority | Work | Status |
|---|---|---|
| P0 | Trustworthy validation: actual renderer/scene/listing assertions, isolated fixtures and process environment | Implemented; app/index gate and both actual renderers pass |
| P0 | Explicit gates for shared-state native tests and disposable-media policy | Implemented; missing-permission rejection verified without shared-state changes |
| P1 | Hosted Regression workflow | Checks and Regression pass on `4146b72`; all 14 hosted scenes use the measured viewport *(superseded 2026-12-25: `scripts/ui-smoke.ps1` now has 17 scenes, and Release needs both Checks and Regression, `.github/workflows/release.yml`)* |
| P1 | Real symlink/case-sensitive/WSL/storage/network/cloud/Bin integrations | Symbolic-link round trip passes on the hosted runner; the rest still need prerequisites and authorization *(superseded 2026-12-25: Recycle Bin, clipboard, case-sensitive folders, SMB share, VHDX storage and WSL ext4 mounts were verified live on 2026-12-15/16, see "Live integrations" and "Live WSL checks"; cloud backends were not)* |
| P2 | Reconcile historical file-operation gaps, then fix confirmed defects | Code audit completed; stale claims corrected below, live alias/Bin behavior remains unverified *(superseded 2026-12-25: `subst` and long/special-path Recycle Bin round trips were verified live on 2026-12-15, see "Live integrations")* |
| P3 | Typed provider locations and read-only archive tabs | Complete for the selected archive slice; fresh workspace/system gate passes |

**Documentation checkpoint (2026-12-16):** the repository root now has a GitHub README
with feature overview, Windows build/start instructions, status, documentation map and
license. `docs/FEATURE_GUIDE.md` is the product/business behavior and dependency reference;
`docs/TECHNICAL_GUIDE.md` maps each feature group to actual modules and contracts.
`docs/graphs/CODE_GRAPH.md` and `docs/graphs/FEATURE_GRAPH.md` contain Mermaid knowledge
graphs plus navigable edge/node tables. They distinguish shipped code from pending live
integration tests and link back to Goal 05. All local links in the new documents resolve.
The current locked workspace suite passes **1,340 tests, zero failed, 16 ignored**; format
and strict all-target workspace Clippy pass. These documents do not claim a production release.

**UI usability follow-up (2026-12-16, first slice):** the user's Sandbox feedback exposed
layout and diagnostic-presentation problems beyond renderer startup. Settings navigation now
scrolls above a separate padded Restore defaults footer. The custom header excludes Close;
the built-in movable window surface is disabled so Close has a button cursor rather than a
move/grab cursor. Archive content now has inset spacing, full-width left-aligned name rows,
bounded/truncated names and paths, and separate size space. Location/subfolder/archive errors
use a short contextual summary, explicit retry, and expandable selectable technical details;
the underlying failure is retained, not treated as success.

The file list fits oversized saved metadata columns to its current pane without rewriting
preferences just because the window resized, bounds tiles to the available width, and clips
individual item painting so names/badges cannot draw over neighbouring items.
Three focused regressions cover narrow Settings footer/close interaction, long archive names,
and oversized columns at responsive breakpoints. The app suite passes 756 tests (10 ignored);
formatting, strict app Clippy and the rebuilt app pass. Settings, narrow About, archive root
and archive subfolder smoke pass on both actual renderers. Additional 960x600 captures exercise
Small/Medium/Large icons and Details with the right details pane open and 800px saved columns.
Snapshots and reports are retained in the session's `files\ui-polish-*` directories.

**UI usability follow-up, second slice (error presentation):** a shared formatter
(`ui/message.rs`) turns raw failure text into a one-line summary and keeps the original as
details. It skips PowerShell `At line:`/`CategoryInfo` lines, .NET/Python/Rust stack frames
and `thread … panicked at` headers, strips `error:` prefixes and `(os error N)` codes, completes
"…failed:" headings with their first item, shortens long lines on a word boundary, and turns
caught background-task panics into a plain "An internal error stopped …" sentence. The
`error_text` widget shows that summary with a collapsed, selectable, copyable **Details** section.
Status-bar notices and search errors are single-line truncated summaries with details on hover.
Operation toasts, the folder-failure page and 41 feature error labels (cloud, network, storage,
health, disk management/usage, checksum, compare, duplicates, pack, preview, search, saved
searches, tags, workspaces, palette, configuration recovery, sidebar, Settings
About/Plugins/Updates) use it. Raw output is never discarded.

The sidebar's permanent "Some locations are unavailable" warning on PCs without running WSL is
fixed: `\\wsl.localhost` reports `ERROR_NETNAME_DELETED` (64), or `ERROR_NO_NET_OR_BAD_PATH`
(1203), when WSL is stopped or absent. These now count as optional absence, like the existing
missing-share codes. Real access errors still surface. The archive view shows its internal
folder next to Up rather than beside Refresh, and counts read "1 item"/"N items".

Verification: 765 app tests (10 ignored) plus new formatter/widget tests, platform discovery
tests, strict workspace Clippy, formatting, workspace build, and all 14 smoke scenes on both
actual glow and wgpu renderers at 1024x760 pass. Screenshots confirmed no sidebar warning on
this host and the corrected archive layout.

Still open: a modern crash-report dialog for fatal UI-thread panics (panics in workers are
already caught and now readable); high-DPI and keyboard/accessibility passes; Settings glass
contrast; and confirmation in a rebuilt Sandbox install. Goal 05 remains open.
*(superseded 2026-12-25: Settings glass contrast is fixed, see Status.)*

**Sandbox renderer compatibility (2026-12-16):** after the imported installer run, the user
reported that the installed app opened as a black window with its default OpenGL renderer and
worked when launched with wgpu. Automatic rendering now keeps low-memory OpenGL on ordinary
desktops but selects wgpu/DirectX 12 for Windows Sandbox and Remote Desktop. Settings >
Appearance exposes Automatic, OpenGL and DirectX 12 choices, applied after restart; the
environment override remains available for diagnostics and CI. Focused policy and settings
migration tests pass, as do all 753 active app tests (10 ignored), strict workspace Clippy,
formatting, a rebuilt binary's automatic-Sandbox wgpu snapshot, and the Settings scene on
both actual renderers. A rebuilt installer still needs a fresh Sandbox launch to verify the
reported black-window regression end to end; Goal 05 remains incomplete.

**Goal 06 — Settings > About (2026-12-16, `2fa060f`):** implemented the approved description/author,
build/system/component information and preview-before-copy diagnostics without changing
Updates. The user approved `Copyright 2026 Saiful Islam Sakib` and Apache-2.0. The official
project `LICENSE`/`NOTICE` and a 708,715-byte `THIRD-PARTY-NOTICES.md` are included offline;
cargo-about 0.9.3 audited the app/helper/launcher Windows x64 MSVC graphs with
`--offline --locked --fail`. The 127 exact-text/SPDX groups include package/version
attribution; every package in the three normal runtime trees is reported, with build-only
dependencies allowed as extra notices. MPL-2.0, Ubuntu-font-1.0 and bzip2-1.0.6 were
checked in the generated bundle. The maintainer regeneration script is
`scripts/generate-third-party-notices.ps1`; end users do not need cargo-about.

`scripts/package.ps1` stages these files for the installed/portable app and update ZIP;
`scripts/test-installer.ps1` verifies exact hashes in an update-package fixture and compiles
the installer with owned stand-in binaries. `cargo test -p lucis-rover --bin LucisRover about`
(four tests), strict app Clippy, app build, `cargo fmt --all -- --check`, `git diff --check`,
and About/About-narrow smoke on both glow and wgpu pass.
No signed production release or installer execution is claimed. Logo and support/project
links remain deferred. *(superseded 2026-12-25: the logo shipped in `2515717`; Settings > About still has no project/support links, `features/settings/pages/about.rs`.)* Goal 05 remains the final release/regression gate.

**Goal 05 remains active:** the first hosted Regression exposed a 1200x760 versus 1024x760
viewport mismatch. Commit `4146b72` fixes the runner request; hosted Checks `49642857751`
and Regression `49642857676` both pass, and the uploaded reports confirm all 14 wgpu scenes
at 1024x760 plus narrow About at 640x400. Local formatting, strict workspace Clippy/build,
**1,326 tests (16 ignored)**, all 14 smoke scenes on both renderers, the 100k performance
gate and the compiled stand-in installer contract also pass. `BUILDING.md`, `UPDATES.md`,
`ARCHITECTURE.md` and `PERF.md` document the delivery/offline behavior.

**Sandbox evidence imported (2026-12-16):** archive
`C:\source\LucisRover-goal05-evidence.zip` matches SHA-256
`B4B1D9DA0BFF96561AD30CCF71AC19E4B251F97A84C3B9704C88A3B980591DA0`.
Original reports, installer/build logs and screenshots are preserved under
`docs\plans\optional-integrations\evidence\2026-12-16-sandbox`; see the
[Goal 05 assessment](plans/optional-integrations/05-verification.md#imported-sandbox-evidence-2026-12-16).
The export supports real clean silent install, repair rerun, installer upgrade with reused
binaries, uninstall, initial checked choices and explicit missing-WinGet/partial-Cloud handling.
The reported all-unchecked install has a compatible log, but its purported unchecked screenshot
still shows checked boxes; no zero-network-activity claim is accepted from that log alone.
The test installer bypassed rclone signature verification and substituted a README for its
license notice, so it is not production packaging/license evidence. Successful optional
installs, already/partially-equipped and offline states, individual opt-outs, genuine signed
updates and installed About/inventory checks remain pending. Goal 05 is not complete; no
imported installer or script was executed on the shared host.

**Completed slice: read-only archive tabs.** The user selected archive browsing in normal
tabs; remote backends are not part of this slice. Foundation `a062062` adds distinct native and
archive locations and a fallible, cancellable streaming listing interface. Native listings
retain their bounded batching; archive catalogs emit only typed virtual entries. Tabs keep
an empty native Pane and no filesystem current/selection. The shared archive view preserves
the standalone browser, and accepted temporary-copy Opens stay globally owned across tab
closure. Session/workspace restoration, native container paths, case-sensitive members,
Back/Forward, Up, F5, keyboard selection, close/reopen and actual-exit shutdown are integrated.
Select an archive and choose **Browse archive in tab**; Ctrl+Enter opens background tabs.

**Fresh final gate (2026-12-11):** the serial workspace suite passes **1,290 tests, zero
failures, ten intentionally ignored**, including 724 app and 53 Core cases. Formatting,
strict all-target workspace Clippy, workspace binary builds and whitespace checks pass.
All twelve smoke scenes pass on each actual renderer (**24 glow/wgpu scene runs**), checking
scene/count/readiness, stable frames, zero exit, exact persisted archive member/container,
unchanged ZIP bytes and no adjacent extraction output. Session restore, workspace restore,
close/reopen, internal history and leaving the root are exercised, not inferred from keys.

A separate 512-entry native probe verifies End/F5 retains the visible final selection and
the standalone browser still renders. It exposed a clipped footer; a red egui regression
now passes for tab/window and normal/narrow viewports, and fresh native images show the
footer inside both views. The original images and failing result are retained, not counted
as final success. The final binary also renders all 100,000 native fixture files and exits
zero; private/working-set samples at 2.5 seconds are 107.9/185.5 MiB. The isolated index gate
passes at walk 279.1 ms, cache write/read 40.3/98.1 ms and query-plus-sort 90.8 ms.
These are local debug observations, not archive latency or statistical performance claims.

Restart evidence is in session `files\post-refactor\`: `archive-workspace-final.log`,
`archive-strict-final.log`, `archive-build-final.log`, `archive-{glow,wgpu}-verified\`,
`archive-viewports\`, `archive-listing-100k\` and `archive-perf-final.log`.
Final app SHA-256: `2ACC71F2422710740186D21704BC0ACC6A9C652F42CFADFC49600E45FAEFFEE2`.
All temporary fixture trees are cleaned; reports, images and reproduction scripts remain.

**Limits and remaining priorities:** catalog/child bounds remain 200,000/10,000 entries.
The common interface covers listing, not universal provider metadata/read/mutation I/O.
History is internal to the archive; Back after leaving for a native folder does not return
to it. Writable archives and remote protocols are separate product work, not pending steps
in this selected slice. Temporary-file launches are injected in lifecycle tests; actual
associations and the remaining P1 integrations are not certified. Real
Bin/clipboard/WSL/admin/storage/network/cloud and case-sensitive-folder checks remain blocked
on their prerequisites. *(superseded 2026-12-25: all of these except cloud were run live on 2026-12-15/16, see "Live integrations" below and "Live WSL checks" above.)* No such
mutations, service installation or Developer Mode changes were performed. Passive startup
can request read-only WSL discovery.

**Hosted CI (2026-12-15):** the repository is private *(superseded 2026-12-25: public since 2026-12-17, see "Public open-source publication")* at
`github.com/Saiful-Islam-Sakib/LucisRover`, pushed over the `github.com-Saiful-Islam-Sakib` SSH
alias. The first two hosted rounds exposed three runner-only defects, all in tests, none in the
app: launcher fixtures hard-linked executables into `%TEMP%` on another drive (now
`CARGO_TARGET_TMPDIR`); the UI harness sent keys on a fixed timer, which a slow software-rendered
frame could outrun before a new archive tab began loading (steps now wait for in-flight work
and two completed frames, both bounded and red/green tested); and the symbolic-link test kept a
delete-sharing handle open, so the removed name lingered (a local junction probe confirmed this;
the handle is now released first). At `34c9da9`, Checks passes with **1,291 tests, zero
failures, ten ignored**, and Regression passes all twelve wgpu UI scenes and the index budget.
The hosted runner can create symbolic links, so the privileged create/copy/Undo/Redo round trip
really ran there; this machine still can't. Regression is not yet a release gate. *(superseded 2026-12-25: Release needs both Checks and Regression since `bfa3134`, `.github/workflows/release.yml`.)*
Evidence: session `files\post-refactor\ci-*`.

**Live integrations (2026-12-15, user-authorized, elevated shell):** the opt-in Recycle Bin
round trips (ordinary and long/special paths) and the multi-folder clipboard menu pass on this
machine. The live lock-holder test exposed a **real product defect**: when another program
held a file exclusively, Restart Manager also listed our own metadata identity handle, so
review always refused with "this app" and *End programs* never worked. Review now pins the
file's identity, closes its own handle during the lookup and re-verifies the identity before
and after; close re-checks identity the same way. A genuine self-hold (our own preview) is
still refused. The strengthened unit test fails with the old held handle (it lists our PID)
and passes with the fix; the live `ends_programs_that_lock_a_file` now passes. The old test
had accepted the refusal path, which hid the defect.

The owned 100,000-file content corpus test passes (build 230 ms, one body reread after a
watched change); the corpus was created for the run and deleted afterwards. A new live
`subst` test exposed a **second real defect**: the volume-path API rejects subst letters, so
Recycle was refused there, and the shell's recycle call through a subst letter *permanently
deletes* (the app already reported that honestly as "no recoverable Recycle Bin entry").
Volume lookups now resolve subst letters to their target folder, and recycling addresses that
folder so items land in the underlying volume's Bin; receipts keep the requested path. The test
round-trips both shell and identity-checked recycling, then removes its temporary letter.

Windows Search (owned folder in the user profile) and Everything 1.4.1 (installed with winget)
live queries pass. Windows Search would not start because the Event Log service was stopped;
both were started only for the run. A temporary local SMB share passes a new live test
(list, map a temporary letter, read, disconnect, no leftover mapping); the share was removed.
New opt-in tests with real case-sensitive NTFS folders confirm `a.txt`/`A.txt` stay distinct
entries and a move onto a differently cased sibling is a conflict, not a case-only rename.
(fsutil exits zero even when it fails, so the helper confirms the flag with a query.)

A disposable 64 MB VHDX exposed **two more real storage defects**. (1) The storage snapshot never
filled in a disk's backing image file (the dashboard's "Image file:" line never appeared); it
now reads it with `GetStorageDependencyInformation`, bounds-checking every returned string
against the reply size, and shows the host drive letter when there is one. (2) *Eject* on a
mounted VHD always failed with veto 8 (driver refusal); file-backed disks are now detached with
`DetachVirtualDisk`, the way Explorer ejects them. The new live test lists the image, mounts its
volume at an owned folder, removes that mount point, ejects, re-mounts through the shell
"mount" verb the dashboard uses, and ejects again. The VHDX was deleted afterwards. ISO images
(virtual optical drives) were not covered.

Ubuntu was installed for the WSL test (`wsl --install -d Ubuntu --no-launch`; docker-desktop
stays the default). A disposable 64 MB VHDX with one ext4 partition exposed a **fifth real
defect**: WSL mounting refused every virtual disk with "Windows didn't report a stable disk
serial", because VHDs have no descriptor serial. Linux shows the disk's SCSI NAA identifier
(VPD page 0x83) as its serial, and Windows exposes the same value through
`StorageDeviceIdProperty`. The storage snapshot now uses that identifier, bounds-checked, when
the serial is empty; matching still needs the exact identifier plus size, so a mismatch is
refused, not guessed. The live test attaches through the elevated helper, mounts and reads the
partition, remounts it writable, writes, verifies the bytes and detaches. It failed with the
old code and passes with the fix. The VHDX was dismounted and deleted afterwards.

Machine state after these runs: Event Log and Windows Search were restored to stopped;
Everything (winget) and Ubuntu remain installed.

**Validation evidence correction:** earlier `-Renderer wgpu` smoke runs did not establish
which renderer ran: the original PowerShell script did not declare that parameter. It now
rejects unknown arguments, selects the requested renderer in the child process, and verifies
the renderer from eframe's initialized creation context. New five-scene runs really use
`glow` and `wgpu`, respectively. Reports also assert the intended scene and completed entry
count; sending parseable keys is no longer sufficient. Both dual panes use fixture data.
Settings opens a separate native viewport; the root capture is not its screenshot.

Each invocation creates its own exclusive fixture/cache directories. Neither gate deletes
a previous run's fixed directory; the index benchmark no longer uses the shared
`mpix-bench.bin`. The UI script leaves its caller's environment intact and stops its own
app PID on timeout. Intentional negative cases reject bad renderer arguments, wrong scenes,
failed/incomplete listings, timeouts and missing live-test permission.

See `docs/BUILDING.md` for exact opt-in integration commands. Tests requiring the real Bin,
clipboard or lock-holder termination remain ignored and require a second explicit permission
switch. Do not blanket-run ignored tests or alter real disks to make a test green.

Earlier P0 evidence: 735 app/index tests pass (8 intentionally ignored), strict app/index Clippy
and formatting pass, and concurrent five-scene runs report their actual `glow`/`wgpu` renderer.
The isolated 100k-file gate reports walk 197.3 ms, cache 34.6/77.2 ms and query/sort 82.9 ms.
An impossible budget fails under a French numeric locale; missing authorization rejects all
four shared-state tests before they create files or touch shared Windows state. These are
targeted P0 checks, superseded by the full archive gate above, not hardware certification.

### Historical refactor checkpoint (superseded by the completion and follow-up entries)
**At this checkpoint:** Phases 0-2 were complete. Phase 3's known production worker families now use
the shared owned-task runtime. App composes nine root resources, and cross-feature mutation
admission is centralized. All 25 feature-view modules now have bounded state/context
and typed outcomes. Typed runtime configuration adoption and corruption/recovery protection
are complete; other architectural seams remain. Native recycle/Restore effects, protected moves and
partial operation history are complete. Regular-file copies now have producer-owned
verification/cleanup, guarded Undo/Redo and cross-volume source-removal continuation.
Hard-link/junction creation and junction-copy history now retain producer identities and native
reparse data. Symbolic-link ownership and legacy history migration are still pending.
Operation callbacks and owned plan/execute/archive/new-folder tasks preserve confirmed effects
through cancellation, late failures and actual thread exit; close/restart waits for persisted
history and saved transfer intents. Undo/Redo serialize with file mutations and retain original
history snapshots through completion/eviction. Auxiliary Miller-column listings now have owned
requests, shared visible-pane retention and refresh-safe generations. Shell icons/thumbnails have
bounded owned requests, native resource guards and refresh/eviction-safe texture identities.
Compression/extraction jobs now keep
creator-owned output handles, guarded per-entry history and a stable archive input snapshot.
Archive-browser Open uses unique owned temporary trees and guarded handoff/cleanup; catalog/Open
and primary listings now have named owned tasks. Typed overlay registrations centralize global
keyboard ownership and rendering order. Toolbar name/tag/content searches now own per-tab tasks
and bounded result snapshots. Navigation-tree child requests now have a headless owned cache,
actual-exit projection, scoped F5/listing/operation refresh and explicit failure/retry states;
Quick Access/drive/WSL discovery now owns one coalescing task with retained snapshots and
explicit Retry. Details previews now have renderer-independent, per-pane request/data
ownership; hidden pending requests cancel while accepted caches remain reusable.
Listing revisions refresh related same-path details without replacing unrelated caches.
Details kind/creation metadata is captured by the worker, not queried during rendering.
Go to folder completions now have a persistent headless query owner, context-aware input
identity, bounded native-aware enumeration and explicit diagnostics/Retry.
Folder-hover summaries now have an owned, eviction-safe cache with hidden-work cancellation
and explicit scan/partial-failure output. Related listing/F5 generations invalidate cached
summaries and errors without discarding unrelated folders.
Git status now has service-owned per-repository queries and an actual-live two-task
budget instead of detached workers/global results; disabled/offscreen work is retired,
including cancellation/time/output-bounded private Git subprocesses.
Repository ancestor/marker discovery also runs in that shared two-live-task budget,
with retained failures and a persistent Git-unavailable status hint. Related listing
revisions/F5 reject stale status results and bypass old backoff; explicit refresh can
retry Git installation/start failures without dropping unrelated caches.
Content snippets now have bounded owned native-aware reads, immutable path/query keys
and related listing/F5/operation freshness. Search-result refreshes retain query,
selection and a completed listing revision. Name-index maintenance now retains its
actual-live task through reconfiguration/shutdown, including scoped rebuilds and
explicit task/lock/watch/cache diagnostics. Nested folder readers are now supervised,
bounded and joined through cancellation/failure. Content coverage now checks actual
indexed folders, and failed content-store mutations/commits cannot become Ready.
Content maintenance now retains one actual-live writer through replacement, rebuild
and shutdown; its immutable settings and headless status use the shared task runtime.
Document extraction now reports corrupt ZIP/XML/PDF input and bounds total decompressed
Office XML. Shared native bounded source reads now serve snippets, matching and indexing;
index completeness/unknown stamps and optional backend diagnostics are still in progress.
The advanced-search drawer also retains one owned read through Stop/close/reopen,
with actual-exit projection and hidden-view failure reporting instead of global replies.
Properties fact/size discovery now uses a persistent latest-only read owner and bounded
progress snapshots; closing its window no longer discards ownership of an executing read.
Unavailable native metadata and partial enumeration now retain bounded diagnostics instead
of looking like successful empty files. Link-target status/navigation is captured by the worker.
WSL Properties reads are cancellation/time/output bounded; permission commands share a
bounded deadline and explicitly report possible partial or still-running Linux effects.
Attribute/Unblock/Linux edits now retain immutable accepted tasks through dialog closure;
normal quit/restart waits for actual exit and applies confirmed results alongside late failures.
File/Open with/terminal/elevated/new-window requests now retain owned tasks and per-request
receipts; ordinary close waits for dispatch to finish, not for launched applications to exit.
The native STA shell host and pointer refresh now retain named tasks, callback diagnostics
and actual-exit shutdown; they no longer depend on detached threads/global shell messages.
Health/storage and network reads and accepted mutations now retain feature-owned lifetimes,
including helper/process acknowledgments and normal-close protection. Plugin column batches
and accepted actions are also owned; the final global App payload channel has been removed.
Plugin discovery/sample installation now also retain owned lifetimes and partial receipts.
Component checks and accepted installers now retain feature-owned lifetimes, receipts and
explicit source/version diagnostics. Cloud key preparation now preserves existing files and
credentials on absence/read/randomness errors, with bounded native header inspection.
Contained process completion now retains native exit handles and rejects incomplete Windows
lifetime observations instead of trusting an empty job counter. The new running-process owner
now backs cloud mounts, bounded log draining and actual-exit ownership; it does not establish
an application-specific upload-flush guarantee.
Cloud metadata reads now distinguish missing files from malformed, unavailable, oversized,
future-version or ambiguous input. Persistent sidebar errors block changes/startup mounts until
explicit read-only Retry; metadata receipts and conflict recovery are still separate work.
Cloud saves now retain a typed revisioned snapshot, reject changed on-disk input, use unique
creator-bound staging and keep failures visible through normal close/metadata-only Retry.
Durable backend-intent receipts now survive failure/restart, with explicit known-outcome
verification and offline application. Conflicting snapshots have archive-first explicit recovery,
including corrupt-input retention and backend-untouched unknown-shortcut unlink. Request identities
distinguish different accepted intents; unknown credentials/accounts are never inferred.
Cloud prerequisites now reuse the accepted component installer instead of a detached duplicate.
Prerequisite discovery/startup now use one coalescing owned read, actual-exit projection and
explicit retryable diagnostics instead of detached workers/shared tool-result locks.
Cloud preparation/mount/log/watch work now has one named owner per accepted drive, retained
admission/letter reservations and nonblocking normal-close protection. Ordinary disconnect now
uses authenticated, peer-verified control: only confirmed read-only, clean VFS state can request
graceful exit. Writable or uncertain state retains the process/cache and pauses closing; the user
declined forced disconnect. Update checks/downloads/installation, startup cleanup and version
switching now have one named actual-exit owner, bounded receipts and normal-close protection.
Terminal startup/read/write/resize/close now retain named owned tasks and the original native
process handle. Close/Restart and normal quit retain the old session until native resources,
the original process and workers have actually finished; hidden polling reports failures.
Confirmed program-close requests now retain reviewed identities, original questions and accepted
work through actual exit. Windows Search scope probes and Everything status now have persistent
bounded owners and explicit diagnostics. Known production worker families are migrated; shared
accepted-work admission, resource composition, feature-view boundaries and command
registration are complete. Ordinary settings and saved searches now have protected
configuration owners. Operation history and transfer queues use explicit acknowledged
checkpoints through the same recovery registry. Linux mount records now share that
protection while retaining restart uncertainty and read-only rechecks. Update-key trust
now uses acknowledged protected snapshots and cooperating transaction ownership.
Launcher choices/failed-version rollback now use protected snapshots too. Installer version
selection and exact-byte configuration snapshots are protected. App updates now use bounded
native/raw transport and producer-owned no-replace publication; guarded retirement preserves
running versions and unknown or edited files. Startup health acknowledgment now preserves
foreign data and retains explicit failures. Typed persistence and recovery closure audits
are complete, including bounded retained-object publication retries.
Workspace native extraction is complete within its documented adapter
limits. Providers, remaining target/read integrity, Phase 5 and final system/regression are pending.

- R1.1 complete: all ten workspace crates inherit dependency versions and the existing default
  lint policy from the root manifest. Per-crate Windows features and archive feature sets are
  preserved. Compared Cargo's resolved dependency/feature graph before and after: identical;
  the lockfile is unchanged. Formatting, strict workspace Clippy and all 219 runnable tests pass
  (the same five opt-in app tests remain ignored).
- Next: Phase 2 feature/module boundaries. System and regression checks run again after
  the remaining phases; hardware/admin paths are not claimed tested without exercising them.
- R1.2 complete: one Windows string module now serves the app's plain strings and extended
  Win32 paths without conflating their semantics; hidden-console flags and the existing tool
  capture function live in `platform/process`. Strict Clippy and 102 runnable app tests pass.
  Main/Settings captures differ only at the elapsed-listing text and blinking search caret
  (170/238 pixels respectively), not layout. These measured volatile regions must be explicitly
  excluded from strict pixel gates rather than misreported as zero-difference captures.
- R1 process-policy fix complete: external-tool checks, short rclone commands and hidden plugin
  actions share bounded pipe capture with explicit wait/read/cleanup errors. Timeout and
  cancellation stop the private command job; descendants retaining a pipe no longer hang reader
  joins. Hidden plugin actions have a five-minute whole-action deadline and 8 MiB output cap
  (visible launches and long-lived cloud mounts retain their existing lifecycle).
  Four focused process regressions and all 106 runnable app tests pass; strict Clippy is clean.
- R1.3 directory-policy extraction complete: `AppDirs` owns config/data/cache discovery, atomic
  config-file access and bundled-tool layout; Session keeps forwarding compatibility methods.
  Index/content and cloud use the shared policy. External programs' WinGet/Scoop/Everything
  installation paths deliberately retain their OS-specific discovery (they are not app caches).
  Existing locations remain unchanged in this commit; portable index placement is the next
  separate fix. Directory-priority regressions and all 109 runnable app tests pass.
- Portable-cache fix complete: portable name (`index.bin`) and content (`content`) indexes now
  stay beside the executable, including when no Windows profile directories are available.
  Test overrides still take precedence; installed-mode locations are unchanged. Existing local
  caches are left intact for installed copies; the portable copy rebuilds its own caches.
  A separately launched portable executable produced both indexes and its session beside the
  marker, then self-closed successfully. Unchanged default settings are intentionally not saved
  until edited. The first cold debug-copy launch exceeded the 30-second smoke timeout; the
  diagnostic retry displayed its window and completed normally.
- R1.4 shared widgets complete: buttons, fields, headings, chips/pills, switches, cards/empty
  states, rows, badges and swatches live in `ui/widgets`, not the search feature. Existing visual
  variants (card margins, plain/gloss switches, pill sizes) are preserved; feature-specific
  filtering/status decisions remain thin adapters. Strict Clippy and app regressions pass.
  Ten pre/post scenarios have zero nonvolatile pixel differences; the verification manifest
  records the limited live Home-folder metadata and accessed-time exclusions.
  An existing checksum-window auto-size placement race reproduced with the same unchanged
  binary: repeat captures match each of the two placements exactly. It is not a widget regression.
- R1.5 naming cleanup complete: external-tool management is `tools`, and pane rendering is
  `views/pane_view`. The shared absolute timestamp formatter moved to `ui/formatting`, so
  Properties, operations and previews no longer depend on the pane renderer.
  Phase 1's final gate passes formatting, strict locked/offline workspace Clippy and all
  228 runnable workspace regressions; five opt-in app tests remain ignored.
  Module/type visibility and existing Settings labels are unchanged.
- R2.1 presentation grouping complete: shared presentation foundations are under `ui`, and
  pane/navigation/file-list/terminal components are under `views`. Temporary root re-exports
  keep existing callers consistent; modules used only for `impl App` need no alias.
  Formatting, strict app Clippy and the 109 runnable app regressions pass.
  This is a layout step, not a claim that native calls or feature dependencies are isolated yet.
- R2.1 service grouping complete: archive/checksum/cloud/index/content/Git/preview/search/tool/
  update/watch/WSL workers live in `services`; configuration models live in `services/stores`.
  Existing aliases and JSON formats are retained. The update public-key include still reads
  the same tracked public key after the move. Strict app Clippy and regressions pass.
- R2.1 Windows integration grouping complete: native shell/storage/search/network/media
  bridges are under `platform`; texture-cache ownership remains in `ui/icons`, and drag/drop
  interaction remains in `views`. Native/UI bridge separation and safety enforcement are
  still Phase 4 work. Strict app Clippy and regressions pass.
- R2.1 feature grouping complete: feature-owned modules live in named `features` folders;
  operation control and its view share the jobs folder. Plugin sample includes are anchored
  to the Cargo manifest, preserving their payloads through later moves.
  The layout gate passes strict workspace Clippy, all 228 runnable tests and the app build.
  Main, command palette and Settings captures match their references pixel-for-pixel.
  The initial palette capture used Go to folder's Ctrl+P, not Ctrl+Shift+P; Settings initially
  differed only at its deliberately focused search field. Correct command input and matching
  baseline focus give zero raw differences, without exclusions. Evidence is in the session's
  `refactor-screenshots/r2-layout` artifact.
- R2.2 duplicate state complete: scan ownership, keep rules, marked-path selection and deletion
  accounting live in `features/duplicates/state`; rendering and app forwarding stay in the view.
  State no longer imports egui. A shared duration-aware wake callback preserves immediate and
  delayed repaint requests without coupling workers to the renderer.
  Two focused regressions cover deterministic keep rules, whole-group deletion detection and
  marker/space-accounting alignment. Strict app Clippy and those regressions pass.
  Raw scan threads and mutex polling remain intentionally unchanged until Phase 3.
- R2.2 comparison state complete: compare results, collapsed/filter state, pane marks and
  live-watch scheduling are renderer-independent. The view supplies wake callbacks; file diff's
  return-to-compare path uses the same boundary.
  Two focused regressions verify root/side-scoped pane marks and tree filtering/collapse
  behavior. Formatting, strict app Clippy and the focused regressions pass.
- R2.2 checksum/editor state complete: checksum calculation/verdict state, rename preview
  caching, archive-name validation and disk-management request validation live beside their
  views without renderer imports. Checksum workers receive the shared wake callback.
  Six focused regressions pass, including three new checks for incomplete/list/pair verdicts
  and rename cache invalidation after extension changes or invalid-then-corrected regex rules.
  Formatting and strict app Clippy pass. Worker lifecycle and existing filesystem-error
  behavior remain unchanged; the final checksum-result/poll ordering race is a Phase 3 fix.
- R2.2 connection/Windows-feature state complete: archive catalog/navigation, cloud/network
  connections, storage models, Properties/Linux edits, tag edits and search-form validation
  have renderer-independent state modules. Native presentation and app forwarding stay in views.
  Cloud construction uses the shared wake seam; storage's disk-operation type points to
  disk-management state rather than its view.
  Nine focused regressions pass, including stale archive/health responses, catalog navigation,
  tag validation/application and the existing saved-search/date/size/network checks.
  Strict app Clippy and formatting pass. Privileged disk operations were not executed.
- R2.2 hybrid-feature state complete: workspaces, saved search folders, basket merge policy,
  toolbar-search evaluation and transfer/queue models now have state modules and explicit
  module facades. App-specific toolbar-search and operation orchestration live in controller
  files, not in the state or rendering modules. Public internal call sites remain compatible.
  Eight existing focused regressions pass after moving with their logic, including recursive
  search, queue ordering, workspace persistence and inline-rename ownership.
  Formatting and strict app Clippy pass. Persistence recovery and controller decoupling remain
  Phase 3 work; the current queue's silent save-failure behavior was not changed in this move.
- R2 rendering boundary complete: syntax parsing/spans live in `services/highlight` as RGB
  arrays; `ui/highlight` builds renderer layout jobs. Preview data no longer imports UI spans.
  Existing syntax/line-span tests and a focused style/tail adapter regression pass; strict app
  Clippy and the app build pass.
  Isolated Quick Look and two-file comparison captures show the intended syntax/difference
  views and match their pre-extraction references with zero raw changed pixels (no masks).
  Evidence is in the session's `refactor-screenshots/code-before` and `code-rgb` artifacts.
- R2.2 file-diff state complete: text/binary loading, difference projection, copying, undo
  and save guards are separated from rendering and use renderer-independent syntax spans.
  The view supplies dark-mode and wake values. Shared comparison/checksum status colours
  moved to `ui/theme/status`, removing cross-feature colour-helper imports.
  Two new regressions cover both copy directions/undo (including syntax and dirty state)
  and expanding hidden context without breaking difference-to-scroll mapping.
  Six focused comparison/checksum regressions and strict app Clippy pass. The built file-diff
  window still matches its reference with zero raw changed pixels.
- R2.2 plugin boundary complete: enabled-registry publication, preview dispatch, column
  descriptors/cache workers, execution and bundled samples live in `services/plugins`.
  Discovery/enabled/confirmation state belongs to the feature state; egui shortcuts, menus
  and dialogs remain in its view. Preview loading no longer depends on the plugin view.
  Column workers receive a renderer-independent wake callback, shared across each file-list
  render. Four focused plugin/preview regressions, formatting and strict app Clippy pass.
  Existing registry-poison and worker-failure behavior is unchanged in this extraction;
  explicit failure handling and owned task lifecycles remain Phase 3 work.
- R2.2 bookmark composition complete: editable bookmark identity/draft and create/commit/remove
  behavior live in feature state. Popup geometry, frame freshness and input focus remain in
  the view, with explicit composition rather than implicit dereferencing.
  Two new regressions cover path-based commit after reordering, store normalization/shortcut
  reassignment and stale drafts after removal; all six focused bookmark regressions pass.
  Formatting, strict app Clippy and the app build pass. The isolated bookmark popup matches
  its pre-composition reference with zero raw changed pixels, using a fixed fixture outside
  the changing session-artifact tree (`refactor-screenshots/cache-before` and `cache-composed`).
- R2.2 preview composition complete: request generations, loading/data/error state and syntax
  extraction belong to the feature model. The view owns textures and laid-out code and only
  rebuilds them for an accepted result. Workers use the wake callback and service syntax spans,
  so the obsolete rendering-layer span-function re-export was removed.
  A new generation/reset/stale-success/stale-error regression and all six focused preview/
  syntax regressions pass; formatting, strict app Clippy and the app build pass.
  Quick Look matches its controlled pre-composition reference with zero raw changed pixels.
  Cancellation and task failure reporting remain separate Phase 3 changes.
- R2.2 disk-usage composition complete: scan ownership, navigation, removal accounting and
  category summaries live in renderer-independent state. The window composes that model
  with geometry caches; treemap and sunburst layout/painting have separate cohesive modules.
  Two new regressions cover folder-only zoom/up/path resolution and reverse-order multi-node
  removal with totals/selection/focus invalidation. All five focused app/ops regressions pass,
  including the existing sunburst slices/hit-testing/colours and filesystem scan checks.
  Formatting, strict app Clippy and the app build pass. Both coloured sunburst and treemap
  match their controlled pre-composition references with zero raw changed pixels.
  Settings' pure search-filter state will be separated with its pages next; all other feature
  data/cache boundaries are complete. Raw scan threads and poison behavior remain Phase 3 work.
- R2.2/R2.3 Settings split complete: pure search-filter state, navigation, geometry, filtered
  widgets and update orchestration are separate from ten page modules. Shortcut recording
  remains presentation-owned; plugin page actions now belong to plugin state.
  Four new regressions cover contextual filtering/reset, shortcut reassignment and Windows
  chord rejection with input consumption. All eight focused Settings/keymap/plugin tests,
  formatting, strict app Clippy and the app build pass. Appearance, keyboard, size-units
  filtering and plugin-page captures match their references with zero raw changed pixels.
  Feature state/cache separation is complete; theme/file-list/App splits and the Phase 2
  workspace gate are next. App controller and cross-feature keyboard adapters remain Phase 3
  boundary work, not completed merely by this file split.
- R2.3 theme split complete: tokens, colour operations, palette construction, Windows
  appearance, style installation, glyphs, artwork, wallpaper and glass compositing have
  cohesive modules. Command/sidebar controls now share the existing `ui/widgets` facade,
  with old theme paths retained only as compatibility aliases.
  Formatting, strict app Clippy, five focused theme/Settings tests and the app build pass.
  Classic light, custom-accent dark, tinted-glass Settings and high-contrast captures match
  their references with zero raw changed pixels. Native appearance discovery remains inside
  the app until Phase 4's safe platform boundary. File-list and App splits are next.
- Grouped-list height fix complete (separate behavior-fix commit): a group with only one
  item inferred a zero row height because there was no following item. Layout now retains
  its supplied item height. The new regression failed at 0 versus 36 before the fix;
  both single-item and partial-grid scroll-span regressions now pass with strict app Clippy.
  The built app visibly renders/selects the sole grouped file in an isolated target fixture.
  Evidence: `refactor-screenshots/grouped-row-fixed.png`; fixture:
  `target/refactor-single-group-9bc05773` (owned test data, not user files).
- R2.3 file-list split complete: viewport/layout coordination, accessible row composition,
  Details/grid painting, hints, interaction, headers, menus and outcome routing have separate
  modules. Frame-scoped resources keep selection/cursor summaries and plugin wake callbacks
  outside per-row rendering; reusable exports remain available through the list facade.
  Formatting, strict app Clippy, both layout regressions and the app build pass.
  All ten isolated native scenes match with zero raw changed pixels: five view modes, grouped
  checkbox states, item menus, column resizing and cancelled inline rename. Fixture paths and
  SHA-256 contents are unchanged. Evidence: `refactor-filelist-configs/verification.json` and
  `refactor-screenshots/filelist-split`. App coordination and the Phase 2 workspace gate remain.
- R2.3 App split complete: construction, window-owned state, messages, preferences,
  navigation, lazy tabs/watchers, dispatch, keyboard handling, lifecycle, persistence,
  layouts and eframe hooks have responsibility-based modules behind the existing App facade.
  Private fields remain restricted to the app boundary; external internal APIs are unchanged.
  This is a cohesive file split, not completion of Phase 3's state composition, command table,
  typed overlay ownership, worker lifecycle or corruption recovery.
- Phase 2 gate complete: locked/offline workspace formatting, strict all-target Clippy and
  all 252 runnable regressions pass; five opt-in app tests remain ignored. The built app
  matches nineteen isolated native references with zero raw changed pixels, covering all
  file views, selection/menus/resize/rename cancellation, dual panes, tab reopening/switching,
  Go to folder, command palettes, classic/custom-dark/high-contrast and liquid layouts.
  The first dark palette replay differed only at keyboard-focus borders; matching the
  reference's Tab focus transfer restores exact pixels without masks or relaxed tolerances.
  Evidence and hashes: `refactor-app-configs/verification.json`, `refactor-screenshots/app-split`.
  Next: Phase 3, beginning with ordered checksum completion and shared task lifecycles.
- Checksum completion fix complete (separate behavior-fix commit): digest results and the
  terminal event now share one FIFO instead of an independently polled finished flag.
  Completion can no longer discard a digest queued between draining and checking that flag.
  Cancel keeps already-queued digests; an unexpected worker disconnect is shown explicitly.
  Three new protocol/cancellation/error regressions and all ten focused checksum tests pass
  with formatting, strict app Clippy and the app build.
  Native two-file completion displays both full SHA-256 digests matching independent
  `Get-FileHash` results and the expected different-files verdict. Evidence:
  `refactor-checksum-order/completed.png` and `expected-digests.json`.
  Raw thread ownership and the remaining current-row mutex are the next task-lifecycle step.
- R3 task-runtime foundation complete: `core/tasks` owns the shared duration-aware Wake,
  named tasks, cooperative cancellation tokens, nonreused generation IDs and explicit
  spawn/panic results. The app's Wake path remains a compatibility alias.
  Result polling waits for worker exit; dropping a live task cancels it and transfers its
  join handle to a process-lifetime cleanup service rather than waiting on the UI thread.
  Detached message-producing work keeps running. Cleanup joins only finished workers, so
  a blocked native call cannot hold up other cleanup, and the service blocks when idle.
  Six focused regressions cover exit/result ordering, gated non-blocking cancellation,
  active/late panic reporting, cleanup behind a blocked task, detach semantics and invalid
  names before work begins. Formatting and strict Core/app all-target Clippy pass.
  Feature and service worker migrations are next; this foundation alone does not replace
  the 71 pre-migration thread-spawn/Builder occurrences (including test code).
- R3 checksum task migration complete: the worker is named, cancellable and owned by the
  shared runtime. Current-row progress uses an atomic snapshot rather than a mutex.
  The model remembers the FIFO terminal event until the task actually exits, preserving
  final digests and named panic reporting. Cancel drains queued results without waiting.
  Spawn/protocol/panic failures are explicit and mark unfinished rows instead of leaving
  success-shaped or perpetually pending output; completed digests remain available.
  Two added lifecycle/failure regressions and all twelve focused checksum tests pass with
  formatting, strict app all-target Clippy and the app build.
  The isolated native capture displays both complete, independently verified SHA-256
  digests and the correct different-files verdict. Fixture contents are unchanged.
  Evidence: `refactor-checksum-tasks/completed.png` and `expected-digests.json`.
  Next: Quick Look ownership, then the remaining feature/service workers.
- R3 Quick Look task migration complete: the renderer-independent model owns its named
  task and polls only that task's result. Replacing or closing a request cancels/retires
  the old work without blocking; stale queued results cannot update the current preview.
  Global App preview messages and wrapping request counters are removed. The view alone
  rebuilds textures/code layout and releases those caches on close.
  Cooperative checkpoints precede loading/highlighting; an already-running bounded native
  extraction may still need to return before cleanup can join it.
  Two added regressions and the rewritten stale-request regression cover queued replacement,
  data/error reset, close with a late native-like result and explicit named panic errors.
  All seven focused preview tests, formatting, strict app Clippy and the build pass.
  Quick Look matches the fresh pre-migration capture with zero raw changed pixels and
  zero channel tolerance, without masks. Evidence: `refactor-preview-tasks/before.png`
  and `after.png`. Duplicate/comparison/disk-usage scan ownership is next.
- R3 duplicate-scan task migration complete: an owned named task replaces the raw thread
  and result mutex. Shared duplicate/comparison progress uses the same cancellation token
  as task ownership; comparison's existing worker is only adapted to that token API here.
  Retired scans cancel without waiting, and late output cannot update the model.
  Spawn/panic failures are displayed explicitly rather than becoming an empty success
  or a permanently running scan. Successful counts, groups and automatic keep rules remain.
  Three new state regressions and twenty focused app/Core/ops regressions pass with
  formatting, strict all-target Clippy for those packages and the app build.
  A real two-copy scan shows one group and the same keep selection, matching its baseline
  with zero raw changed pixels/no masks. Fixture hashes are unchanged. The fixture is
  outside the repository so changing Git-status text does not invalidate the comparison.
  Evidence: `refactor-duplicates-tasks/before.png`, `after.png` and `fixture-digests.json`.
  Owned fixture: `C:\source\LucisRover-refactor-duplicates-9bc05773`.
  Folder comparison and disk usage task ownership remain next.
- R3 folder-comparison task migration complete: the model owns a named task instead of
  a raw worker/result mutex. Replacement cancels the old scan and cannot apply its late
  output. Successful roots, counts, pane indexes and collapsed folders stay aligned.
  Quiet rescans retain existing marks while running or failing; task/domain failures
  end loading and show an explicit error, keeping the existing sync safety gate disabled.
  Three new state regressions and all ten focused app/ops comparison tests pass with
  formatting, strict app all-target Clippy and the build.
  The seeded native two-pane comparison displays the same four one-sided files and roots,
  matching its baseline with zero raw changed pixels and no masks (`refactor-compare-tasks`).
  Next: confirmed recycle accounting for scan views, then disk-usage task ownership.
- Dependency refinement: disk-usage ownership moves ahead of recycle accounting so completed
  scans can carry nonreused snapshot identities. Delayed operation receipts must not erase
  a newly scanned/reopened dataset. The accounting fix remains tracked, not silently omitted.
- R3 disk-usage task migration complete: the model owns its named scan and retains the task
  after Stop so the partial tree can still arrive. Replacements cancel/retire old work, and
  accepted results retain a nonreused generation alongside elapsed time and partial/error
  counters. Completed snapshots invalidate focus, selection and context-menu indices together.
  Task failures preserve the prior tree without claiming successful statistics; task and
  poisoned-progress failures are displayed explicitly.
  Four added regressions and all nine focused app/ops disk-usage tests pass with formatting,
  strict selected-package all-target Clippy and the app build.
  Both native chart modes match their references with zero raw changed pixels and no masks:
  262 B in two files, including the colored Code/builds sunburst legend. Fixture digests are
  unchanged. Evidence: `refactor-disk-usage-tasks/treemap-after.png` and `sunburst-after.png`.
  Next: confirmed recycle accounting, guarded by completed scan identity.
- Scan-view recycle accounting fix complete: duplicate and disk-usage entries stay visible
  until the job reports actual restore tickets. Only Trash jobs count, so copy/move overwrite
  tickets cannot remove new destination files. Confirmed partial/cancelled effects still apply.
  Trash jobs capture completed scan origins; changed, reopened or running snapshots refresh
  instead of accepting stale deletions. Native/case/display aliases prompt a conservative
  refresh, never deletion through a lossy comparison. Matching original roots close with an
  explicit notice. Disk-usage receipts resolve current indices, preserve the original focused
  folder as siblings shift, and refresh when a deleted file was aggregated.
  Duplicate removal now uses hashed paths and one-pass retention rather than repeated vector
  removals. Eight added regressions and 31 focused app/ops regressions pass with formatting,
  strict selected-package all-target Clippy and the build; the strengthened sequential-receipt
  and focus tests also pass. Three native duplicate/treemap/sunburst scenes match exactly,
  without masks, and duplicate fixture digests are unchanged (`refactor-recycle-accounting`).
  Tests use reported/fake tickets and owned executor fixtures, not the shared real Recycle Bin.
  The existing native adapter can still lose receipts if recycling partly succeeds before a
  native error/abort; retaining those confirmed native effects is tracked separately and is
  not inferred from missing paths. Next: remaining feature workers and bounded file-diff I/O.
- File-comparison I/O safety fix complete: Quick Look and comparisons share one bounded
  reader, including a probe byte that prevents stale metadata from allowing an oversized
  read. Comparisons inspect opened-file metadata and exclude concurrent Windows writers.
  Saves open existing files without truncation/creation, verify metadata and the original
  content signature under Windows sharing protection, and refuse missing or changed sources.
  Same-size/same-timestamp external edits cannot bypass the guard. Incomplete writes keep
  edits and report the risk explicitly; successful saves refresh their metadata/signature.
  Save All retains every attempted side's status instead of hiding a failure behind a later
  success. Shared archive test fixtures now create fresh, counter-disambiguated directories.
  Five new regressions and all 27 focused app/ops comparison, preview, archive and filesystem
  regressions pass with formatting, strict selected-package all-target Clippy and the build.
  The native syntax/difference view matches its fresh reference exactly without masks, and
  fixture digests are unchanged (`refactor-diff-io`).
  File writes are not claimed transactional; loader ownership and moving protected saves
  off the UI thread are the next separately tracked lifecycle steps.
- R3 file-comparison loader migration complete: loading is an owned named task, not a raw
  thread/result mutex. Replacing/closing cancels and retires old work without accepting late
  output; polling waits for actual worker exit and reports named spawn/panic failures.
  Request navigation/undo/scroll status resets together, including stale pending row jumps.
  Cooperative checkpoints surround bounded reads, per-file decoding/highlighting and the
  text/binary comparison stages. An in-progress native read or CPU stage may still finish;
  cancellation is not claimed to forcibly interrupt it.
  Four added lifecycle/cancellation regressions and all 16 focused app/ops comparison tests
  pass with formatting, strict app all-target Clippy and the build.
  The native syntax/difference view matches the prior I/O-fix reference exactly, without
  masks (`refactor-diff-tasks/after.png`). Protected saves off the UI thread are next.
- Saved-undo dirty-state fix complete: reproduced Undo restoring an obsolete clean flag
  after a copied difference was saved. Undo snapshots now retain the saved content baseline;
  if it changed, restored text is compared against the current saved bytes instead.
  Undo before saving still restores the original dirty flags, including mixed line endings
  that would otherwise be normalized by encoding. The real-file regression saves, undoes,
  then saves the original bytes back successfully. Both added regressions and all twelve
  app comparison tests pass with formatting, strict app all-target Clippy and the build.
  Next: owned protected save tasks, including uncertain-write outcomes and shutdown ownership.
- R3 protected comparison saves complete: reusable headless save requests verify the original
  metadata/content, encode, hash and write off the UI thread. Immutable shared text snapshots
  avoid cloning the entire edit on the UI thread. Cancellation is checked before mutation;
  an already-started write finishes rather than being interrupted midway.
  The model owns a named task and a FIFO of per-side outcomes until actual worker exit.
  Confirmed earlier saves survive a later worker panic; unreported started writes invalidate
  their saved baseline and retain dirty edits, including Undo after an uncertain write.
  Copy, Undo, path edits, reload and comparison replacement cannot discard an active save.
  Close/reload after saving waits for successful outcomes; failures retain the comparison.
  App close/restart now protects active saves and unsaved comparisons as well as transfers.
  Every repeated close remains gated while work is stopping. Declining or pausing quit clears
  a queued restart, and the quit dialog owns Escape instead of leaking it to the comparison.
  Nine added regressions and all 24 focused comparison, protected-I/O and quit-policy tests
  pass with formatting, strict app all-target Clippy and the build. The final built comparison
  matches its fresh reference with zero raw changed pixels and unchanged immutable fixtures.
  Native owned-file copy/save and copy/save/Undo/save workflows also pass byte-signature
  assertions, with the successful status visible (`refactor-diff-save-tasks`).
  The initial scripted click missed its action; a preceding pointer move fixed the replay,
  and the failed byte assertion was not treated as a passing smoke. CI replay hardening is
  tracked separately. Writes remain nontransactional. Next: native partial recycle receipts
  and the remaining feature/service worker lifecycles.
- Native recycle validation safety fix: the long/special-path round-trip test also uses the
  real Recycle Bin but lacked the opt-in annotation already present on the ordinary test.
  It is now explicitly ignored by default. Receipt regressions use owned fake-bin fixtures;
  the real Bin round trips require a separately authorized environment.
- Lossless native-path prerequisite complete: reproduced extended drive/UNC paths replacing
  unpaired UTF-16 filename units, including an owned-file write overwriting the different
  file named by its display alias. Extended paths now use native components rather than
  display strings. A shared lossless drive/UNC prefix remover serves filesystem and native
  volume/long-name results; generic volume namespaces are retained.
  Four added regressions and all 39 focused app/Core/ops path, filesystem and comparison-I/O
  tests pass with formatting, strict selected-package all-target Clippy and the app build.
  The owned native long-name lookup retains the exact filename and readable bytes.
  No real Recycle Bin operation was run. Native receipt identification is the next step;
  UI path drafts and other remaining lossy consumers are still tracked for migration.
- Native partial recycle receipts are complete: operation-correlated `IFileOperation`
  callbacks replace timestamp/original-name Bin discovery. Callbacks stage the actual
  created items; bounded native metadata is verified after the shell operation exits,
  avoiding its metadata writer lock. Confirmed direct/shell prefixes survive later
  failures and cancellation, while missing or uncertain outcomes are explicit.
  Requested and native-known aliases protect retries and refresh related scan roots;
  already-missing sources are skipped rather than claimed as recycled. Recreated
  overwrite targets are not recycled again. Unknown overwrite effects also force a
  rescan, never erasure of a replacement path; the job-boundary regression was red
  before that propagation fix. Descendant receipts retain partial Undo
  without claiming the requested folder was removed, and Undo restores parents first.
  Direct recycling reserves records without overwriting collisions, retains native
  filename units, checks cancellation/size errors and reports cleanup failures.
  The executor, job accounting and scan views consume the same typed partial results.
  Matching `windows-core` is now a direct dependency for the COM sink implementation;
  the lockfile adds only that dependency edge, with no package-version changes.
  Twenty-nine added regressions, 53 native/executor/accounting tests and 23 dependent
  scan-state tests (67 distinct cases) pass with formatting, strict selected-package
  all-target Clippy, the app build and whitespace checks.
  Owned fake-bin files and real filesystem shell-item objects exercise our callbacks;
  native `PerformOperations` against the real Bin was deliberately not run.
  Real Bin and process-termination tests remain opt-in. Next: remaining lossless path
  identities/drafts, restore partial-effect reporting and feature/service task ownership.
- Native operation identity/naming fix complete: five red regressions proved distinct
  UTF-16 names sharing replacement display text, an owned move overwriting the display-
  alias file without Undo, an extended-alias self-copy removing its source, and duplicate
  generation replacing native stem/extension units.
  Lexical comparisons now normalize native drive/UNC prefixes and separators while
  preserving non-Unicode encoded chunks; Unicode case folding retains the existing
  policy. They do not resolve filesystem links or claim physical-file identity.
  Shared collision naming accepts native names and appends suffixes without display
  conversion. Planning, Keep Both, conflicting folders and Restore retain native names.
  Six added regressions and all 70 focused app/ops cases pass with formatting, strict
  selected-package all-target Clippy, the app build and whitespace checks. Owned-file
  moves/Undo and copies assert original, replacement and collision bytes explicitly.
  No real Bin operation was run. Native UI drafts/persistence, case-sensitive provider
  identities and other application naming consumers remain separate tracked work.
- Native comparison path drafts are fixed: two red owned-file regressions proved loading
  and saving the wrong file through U+FFFD display substitution and trimming a literal
  trailing space. The shared renderer-independent `core/path_draft` retains selected
  native paths; explicit edits retain the existing quoted/pasted-path parsing policy.
  Comparison load/reload, side swapping and binary headings use the native draft value.
  An explicit edit can intentionally choose the Unicode display-alias file, rather than
  freezing the original selection. Three actual save/retarget regressions and two shared
  draft regressions pass; all 29 focused Core/app cases, formatting, strict selected-package
  all-target Clippy and the app build pass.
  The built comparison matches the verified save-task reference with zero raw changed
  pixels and unchanged immutable fixture hashes (`refactor-diff-path-drafts/after.png`).
  The first capture used Go to folder instead of the command palette and was rejected;
  the correct Ctrl+Shift+P replay opened the actual comparison view. Other native text/
  persistence consumers and the remaining Phase 3 worker/seam work are not yet complete.

- Native Restore effects are protected: two red owned fake-bin regressions reproduced an
  existing destination being overwritten and post-restore metadata cleanup silently failing.
  A native no-replace move now rejects collisions atomically, retains extended/native paths
  and rejects embedded NUL before FFI. No copy/delete fallback or administrative flags are used.
  Typed Restore receipts distinguish confirmed data restoration from metadata cleanup failure.
  Confirmed results and inverse steps are retained before cleanup warnings are surfaced in the
  sticky result notice. Warnings do not enter data-operation retry or prevent Undo/Redo history
  from advancing; genuine restoration failures remain errors.
  Three added regressions and all 95 selected operation/native/job cases pass (three real-Bin/
  process tests remain ignored), with formatting, strict selected-package all-target Clippy,
  the app build and whitespace checks (shell 2372). Assertions cover actual restored, original
  and competing file bytes, retained Undo, lock diagnostics and malformed-path aliases.
  Only owned fake-bin data was mutated; the real Recycle Bin was not exercised.
  Multi-item partial Undo/Redo and a potential move destination race remain separately tracked,
  along with the remaining Phase 3-5 task, persistence, provider and platform work.

- Move destination race protection is complete: an owned injected recreation after recycling
  reproduced unreceipted replacement of the new destination. Execution now uses the native
  atomic no-replace platform seam instead of replacing `std::fs::rename`.
  It probes safely before conflict handling; unsupported backends fail explicitly before
  deleting/recycling a destination. Existing conflict policies, directory merging and the
  explicit cross-volume copy/delete branch remain. A collision after recycling retains the
  old destination's Restore ticket and leaves incoming and competing bytes untouched.
  Four added regressions cover that race, unsupported-platform safety, actual native case-only
  rename/Undo and file/folder Keep Both clashes. All 99 selected operation/native/job cases
  pass (three ignored), with formatting, strict selected-package all-target Clippy, the app
  build and whitespace checks (shell 2378). No real Bin or spare-volume operation was run.
  Partial Undo/Redo and the remaining lifecycle/architecture work are still tracked.

- Undo/Redo completion policy now belongs to the headless operation Journal, not App.
  The existing success/error/cancellation checks and inverse handling are unchanged in this
  extraction; the App only routes the result and offers the returned Undo availability.
  The owned native cleanup-warning regression additionally verifies actual restored data
  advances Undo history and retains its confirmed Redo. All 24 selected operation/native/job
  regressions pass (three ignored), with formatting, strict selected-package all-target Clippy,
  the app build and whitespace checks (shell 2381).
  Partial-history behavior is deliberately not changed in this refactor; the next separate
  safety item can now exercise the exact production completion policy without constructing App.

- Partial operation history is retained: three owned red cases proved confirmed recycle
  receipts were dropped when no whole step completed and partial Undo/Redo queued completed
  data again. Reports now retain remaining work separately from confirmed inverse operations.
  Already-absent Trash targets stay settled across retries, without being claimed as recycled.
  Cancellation preserves unattempted work; empty-folder cleanup failures are no longer
  silently counted as successful removal.
  Journal completion accumulates confirmed inverses across attempts, persists its partial
  direction and retries only remaining tickets/paths. Legacy journals without that field
  remain readable. Intervening operations retain unfinished Undo inverses and preserve partial
  Redo effects as a live history entry. Unknown mutations block automatic history replay rather
  than skipping past their effects. Partial Undo/Redo notices are explicit.
  Seven added regressions cover actual file restoration/recycling, persisted continuation,
  cancellation, intervening changes, unknown effects and recreated initially-absent paths.
  All 106 selected operation/native/job cases pass (three ignored), with formatting, strict
  selected-package all-target Clippy, app build and whitespace checks (shell 2388).
  Ops tests inherit the existing workspace JSON dependency as a dev-only dependency; no
  package versions changed. Only owned files/fake-bin data were mutated.
  Copy verification/partial-write effects and remaining worker, persistence and architectural
  seams are separate tracked work; this is not completion of Phase 3 or the final system gate.

- Native copy boundary protection is complete after three owned red cases reproduced wrong
  size accounting through trailing-dot aliases, NUL-truncated destination creation and an
  actual non-unwinding process abort from a progress callback.
  Copy uses native-aware metadata and shared checked path encoding; protected moves reuse
  the same NUL validation. Progress panics are retained inside the Rust callback, request
  native cancellation and become explicit errors after the native call returns. Panic payload
  formatting is shared with the task runtime.
  Four added regressions assert trailing-dot/space source bytes and sizes, both NUL path
  positions, panic containment and cancellation after bytes have been copied, including
  removal of owned partial output. All 118 selected Core/operation/native/job cases pass
  (three ignored), with formatting, strict selected-package all-target Clippy, app build
  and whitespace checks (shell 2392); the original three failures are in shell 2391.
  The abort probe runs in one bounded owned child process, with parent-owned fixture cleanup;
  no unrelated process, real Bin, partition or administrative operation is used.
  This closes only the native boundary child task. Destination verification/cleanup ownership,
  cross-volume partial copy effects and the remaining Phase 3-5 seams are still incomplete.

- Portable copy creation is protected after two owned red cases reproduced truncation of an
  existing destination and loss of the source during an extended/native self-copy.
  The fallback uses a shared native-aware create-new helper, matching the Windows adapter's
  no-replace contract; collisions fail before any truncation. Existing copy/metadata behavior
  is otherwise unchanged in this item.
  Both added regressions and all 114 selected operation/native/job cases pass (three ignored),
  with formatting, strict selected-package all-target Clippy, app build and whitespace checks
  (shell 2397). Red behavior is in shell 2396; shell 2395 was only a test-placement compile
  failure and is not counted as behavioral evidence.
  Copy verification/cleanup ownership and cross-volume partial effects remain separate work.

- Safe platform foundation is complete as a prerequisite, not completion of Phase 4.
  `lucis-rover-platform` depends only on Core, serde and Windows, not Ops or egui; the app
  retains compatibility forwarding. Shared Windows strings, native error categories and
  protected moves are extracted without changing their existing policies.
  Native file references retain actual objects across pathname replacement, reopen guarded
  readers, compare volume/file IDs, reject changed source entries and discard owned objects
  by handle, including read-only copies without changing a foreign replacement's attributes.
  Final-component entry checks do not follow reparse points; reopened readers verify identity.
  New unsafe sites have safety explanations and the crate denies undocumented unsafe blocks.
  Three new owned reference regressions, both moved string regressions and forty dependent
  native/job cases pass (three opt-in cases ignored), with formatting, strict all-target Clippy,
  app build and whitespace checks (shells 2405/2407). No existing dependency versions changed.
  At this foundation commit, three Core ownership cases were red (shell 2400); the following
  dependent copy item resolves them. The full workspace/final gate has not run.
  Remaining unsafe adapters, worker ownership, providers and other Phase 3-5 seams are pending.

- Regular-file copy ownership and history are complete. Both native and portable producers
  return actual source/destination references and typed partial errors. Verification reads
  those objects; failed/cancelled cleanup removes only the owned object. Source read leases
  protect copied bytes while permitting matching source removal. Known retained partial
  output keeps a guarded inverse and warning; unconfirmed effects block replay.
  Producer handoff/retry guards cannot adopt or overwrite a foreign replacement.
  Native callback handling now belongs to the platform crate rather than the app.
- `TrashOwned`, `MoveOwned` and `FinishMove` persist expected object identities. A failed
  cross-volume source removal retains the confirmed destination inverse and retries only
  guarded source removal after content verification, even with ordinary copy verification
  disabled. Partial Journal completion replaces the temporary copy-only inverse after the
  source is removed. Restart, same-size/same-time edits and foreign replacements are covered.
  Native Restore returns its actual destination identity, preserving copy protection through
  subsequent Undo/Redo rather than reopening and adopting a mutable destination pathname.
- Native matching moves use a checked, counted full destination name and a null root handle.
  The relative-root form returned ERROR_INVALID_PARAMETER in the owned experiment (2412);
  it was rejected, not silently retried in production. Actual native-name/collision tests pass.
  Guarded recycling reuses direct Bin record reservation and moves the matching source by
  handle. Direct data collisions created after reservation never overwrite existing data;
  unused metadata cleanup is also object-bound.
- Undo compaction combines only adjacent independent recycle requests. It no longer turns
  newly created folders into whole-tree Trash requests, preserving later foreign children
  and overlapping copy/Restore ordering. Empty source cleanup remains pending after a failed
  child move, but unrelated nonempty folders stay without permanently blocking history.
  Job/scan accounting treats uncertain copy effects as rescan-only, not confirmed deletion;
  folder-size invalidation and tags understand guarded move history.
- Final item gate: **122 passed / three ignored** (85 Ops, nine platform, 28 app/native/job),
  formatting, strict selected-package all-target Clippy, app build and whitespace checks
  pass (2423). The original red evidence remains 2400; 2419/2420 were interim green gates.
  Compile/API experiments and outdated test adapters were corrected before the final gate;
  they are not claimed as prior-behavior red evidence. Fixtures use owned files/fake bins;
  no real Bin, unrelated process, spare disk or elevated operation was exercised.
  This is not a new workspace/final regression total: the last full phase-boundary gate
  remains Phase 2's 252 runnable/five ignored. Native link creation/partial effects, legacy
  unguarded history migration, lossless native-path persistence, remaining workers and the
  other Phase 3-5 seams remain pending. Unix mutation guarantees are not claimed; guarded
  adapters without support fail explicitly. Direct guarded recycling needs an initialized Bin.

- Operation callback failure safety is complete before migrating mutation workers.
  Four owned red cases reproduced dropped completed-copy inverses, lost partial recycle
  receipts, abandoned verification output and unreported effects after a platform panic.
  Progress/conflict/error callback boundaries now cancel explicitly without unwinding through
  held copy receipts. Confirmed effects and remaining work survive; failed verification still
  cleans only the owned output. A producer panic with no returned outcome retains earlier
  inverses but marks its paths unconfirmed and blocks automatic Journal replay.
  The job accounting treats these paths as rescan-only, never proof of deletion.
- Step path visitation is shared by uncertainty reporting and folder-size invalidation;
  the existing invalidation behavior is unchanged. Opaque panic payloads are retained
  instead of running arbitrary destructors at a failure/native callback boundary.
  This intentionally retains rare non-string payload resources until process exit;
  ordinary string panic messages are preserved without that retention. The controlled
  formatter red case escaped its boundary and aborted its own test process during recursive
  payload cleanup; the final case returns normally without executing that destructor.
- Five new executor cases and one Core formatter case pass. The selected gate has
  **162 passed / three ignored** (35 Core, 90 Ops, nine platform and 28 app/native/job/size).
  Formatting, strict selected-package all-target Clippy, app build and whitespace checks pass.
  Fixtures use owned files/fake bins; no real Bin, unrelated process or elevated operation
  was exercised. Worker result FIFO/actual-exit gating, archive creation/cleanup ownership,
  legacy history/native-path persistence and the remaining Phase 3-5 seams/final gate
  are still pending. This is not a new full-workspace or system-regression claim.

- Atomic creator-handle prerequisites for archive/link work are implemented in the platform
  crate. Documented user-mode `NtCreateFile` returns the actual new directory/file handle;
  child creation is relative to that directory handle, not a mutable pathname. Creation
  rejects existing entries, parent/stream/separator/NUL child names and final-parent reparse
  points. Native UTF-16 names and trailing dots/spaces remain lossless.
  Cleanup targets the creator handle and refuses nonempty directories instead of traversing
  later foreign children. Identity capture queries that same handle and may fail explicitly
  without losing ownership. Writers borrow the handle, keeping cleanup ownership intact.
- Four new owned platform regressions assert top-level/nested directory replacement, file
  replacement, collision preservation, invalid child paths, native names and empty-only
  cleanup. Initial directory-reference/reopening experiments blocked rename or cleanup;
  the final API retains the original creator handle directly rather than adopting paths
  or keeping those extra reopened directory leases. Those experiments are not old-product
  behavioral red evidence. Windows binding features changed; no versions or lockfile changed.
  Targeted tests: **130 passed / three ignored** (90 Ops, 13 platform, 27 app/native/job).
  Formatting, strict selected-package all-target Clippy, app build and whitespace checks pass.
  Archive compression/extraction still need to consume this API; no archive gap or Phase 4
  completion is claimed here. No real Bin, unrelated process, disk or elevated action was used.

- Created-folder history is now producer-guarded. An owned red case reproduced Undo
  removing a different empty folder placed at the created path. Creation records
  `RemoveDirOwnedIfEmpty` with the actual creator identity; Undo verifies that entry in
  its removal handle and never traverses nonempty directories. Redo's new creation gets
  a fresh guard, including after JSON history handoff. Existing legacy path-only history
  is not retroactively assigned an identity.
  Creation identity/cleanup failures are explicit; uncertain creation cancels instead of
  letting Retry adopt the current folder and write dependent children. Unsupported
  producer-owned creation adapters fail before mutation.
  Two new regressions and **127 selected cases pass / three ignored** (92 Ops plus
  35 app/native/job/size/archive). Formatting, strict selected-package all-target Clippy,
  app build and whitespace checks pass. No real Bin/admin action was used.
  Archive creation/cleanup/history and owned mutation-worker routing remain next.

- Archive-job ownership/history is complete after four owned regressions reproduced lost
  terminal reports, cancellation deleting foreign replacements/children, and whole-tree Undo
  recycling later foreign contents. Compression retains its actual output creator; extraction
  creates children relative to its retained directory handles. Cleanup runs children-first
  against those objects, not recursive mutable paths. Failed cleanup is explicit and retains
  guarded inverses when identity/path can still be confirmed; otherwise replay is blocked and
  affected paths are rescan-only. A replaced root is never adopted for subsequent writes.
- Archive progress and codec panics are contained while output owners remain available.
  Final notification failure preserves completed bytes and Undo. Completed extraction history
  separately guards files and empty-only directories, including JSON Undo/Redo handoff.
  Catalog and extraction use independent readers of the same stable input object.
  Archive destination naming preserves native units; all six writable formats round-trip
  through non-Unicode/special parent and destination names. Unrepresentable entry/source names
  are rejected explicitly instead of silently substituting display aliases; timestamp failures
  are warnings rather than ignored errors.
- Eight new cases and the strengthened existing round trip pass. The final selected gate has
  **155 passed / three ignored** (92 Ops, 13 platform, 50 app/native/job/size/archive), with
  formatting, strict selected-package all-target Clippy, app build and whitespace checks.
  A mid-file root-rename injection is blocked by the new write lease; replacement-root cases
  therefore also exercise the real pre-child creation boundary, without relaxing that lease.
  No real Bin/admin action was used. Archive-browser single-file temporary extraction remains
  a separately tracked ownership gap; this is not a claim that all archive workers or the
  remaining Phase 3-5/final-system seams are complete.

- Read-only operation diagnostics no longer unwind confirmed outcomes. Two owned red cases
  reproduced dropped partial recycle receipts and confirmed Restore cleanup being incorrectly
  classified as an unknown mutation when lock-holder lookup panicked. The lookup is contained
  independently; its explicit failure is included in the original error/warning shown to the
  user, without erasing the original native error or changing their Retry/Skip/Cancel policy.
  Actual bytes, remaining work and guarded Undo/Redo are verified. **136 selected tests pass /
  three ignored** (94 Ops, 42 app/native/job/archive), with formatting, strict all-target
  selected-package Clippy, app build and whitespace checks. No real Bin/admin action.
  Affected-pane/size refresh and actual-exit mutation-worker ownership remain next.

- Operation refresh now uses a shared, native-unit-preserving scope built from requested
  steps, confirmed history/results, remaining work and all three uncertainty categories.
  Related current-folder panes reload even with no returned inverse/output, including permanent
  deletion and unconfirmed effects. Visible panes select confirmed outputs only; background
  tabs retain selection. Related search requests cancel/invalidate without clearing queries or
  saved labels. Precomputed ancestor keys avoid a cache-by-operation-path cross-product scan.
- Two owned red cases reproduced pending-size invalidation being skipped and stale workers
  repopulating a cleared cache. Folder sizes now own a named, cancellable streaming task with
  channel queues instead of an immortal raw thread and poisoned-mutex paths. Every queued
  outcome retains its request object, so it cannot impersonate a replacement request for the
  same path. Newest batches retain listing order; hidden/invalidated requests cancel, and
  disabling keeps ownership until actual exit. Queued completed sizes survive a later worker
  failure, which stops explicitly with a refresh-to-retry notice. Native reads remain
  cooperatively cancellable, not forcibly interruptible.
- Six worker cases, four scope/actual-listing cases and one search-invalidation case cover the
  change; the ancestor-scope case replaces the previous narrower folder-size helper test.
  **147 selected tests pass / three ignored** (94 Ops, 53 app/native/job/size/refresh/archive),
  with formatting, strict selected-package all-target Clippy, app build and whitespace checks.
  Native-name aliases, actual file metadata/bytes and selection are asserted using owned data.
  No real Bin/admin action was used. Auxiliary Miller-column listings and icon/thumbnail caches
  still need their own owned generations/invalidation, separately tracked with the remaining
  workers. Mutation-worker FIFO/actual-exit/shutdown migration is next.

- Native operation JSON is fixed as a prerequisite to persistence-aware shutdown. Three red
  cases proved default `PathBuf` serialization rejected valid native filenames in every-step
  history, an actual copied file's restart/Undo/Redo and the saved transfer queue.
  Core now owns a reusable adapter: ordinary strings remain byte-for-byte compatible; native
  Windows UTF-16 (or Unix bytes on Unix) has an explicit OS tag. No trimming, display conversion
  or lexical normalization is used. Invalid NUL/overflow/foreign-OS representations fail
  explicitly rather than becoming another pathname.
- All operation path fields, producer guards, recycle tickets and queued transfers use the
  adapter. Four new Windows cases pass, including actual native/trailing-dot-space file bytes,
  guarded Undo/Redo across three persisted history handoffs and untouched display-alias data.
  **175 selected tests pass / three ignored** (35 Core, 97 Ops, 43 app/native/job/archive),
  with formatting, strict selected-package all-target Clippy, app build and whitespace checks
  (2394). No dependency changes, real Bin or administrative operations.
  The Unix adapter has a conditional regression but was not executed on this Windows host.
  Other stores, corruption recovery/versioning, legacy unguarded history, worker migration and
  the remaining Phase 3-5/final gates are still incomplete.

- Two operation-lifecycle policy boundaries are protected before managed workers report
  infrastructure failures. Red cases proved that cancelling during an Overwrite answer could
  permanently delete the old target on a no-Bin adapter, and that an unknown Undo with no
  returned remaining work exposed older history. Execution now rechecks cancellation/pause
  after conflict resolution and before applying the answer. Irreversible Undo stays a live
  history barrier even without a remaining-work report.
  Both new regressions pass, including actual old-target bytes and the unknown barrier across
  JSON restart/intervening changes. **142 selected tests pass / three ignored** (99 Ops,
  43 app/native/job/archive), with fmt, strict selected-package all-target Clippy, app build and
  whitespace checks (2397; red evidence 2396). No real Bin/admin action.
  Mutation worker FIFO/actual-exit/persistence guards and the remaining Phase 3-5/final work
  are still pending.

- R3 mutation-worker ownership complete: plan/execute/archive/new-folder workers are named,
  feature-owned tasks instead of detached threads/global App job messages. A bounded FIFO keeps
  progress/questions ordered and retains terminal receipts through actual thread exit, including
  a failing final wake. Cancel escapes unanswered questions and backpressure; disconnected
  questions fail explicitly. Dismissal/repeated close cannot replace or abandon an active worker.
  Missing mutating outcomes block history replay and request conservative rescans; known
  zero-effect spawn failures preserve unattempted Undo/Redo and accepted transfer intents.
  History/queue write failures are visible and gate close/restart. Close saves/fixes persistence
  before cancelling, freezes the accepted transfer list, and retains it through retry or Keep
  running instead of replacing it with an empty post-cancel queue. New mutations/queue pumping
  are stopped while closing; outcomes remain owned until applied and persisted.
  Nine focused regressions and **180 selected tests pass / three ignored** (99 Ops, 81 app/
  native/job/size/refresh/archive/comparison-save), with formatting, strict selected-package
  all-target Clippy, app build and whitespace checks (2400/2402).
  Isolated native copy/compress/extract and new-folder/rename flows assert actual bytes/history;
  separate Undo and restart/Redo captures assert the intermediate empty-folder removal and
  guarded recreation, not merely the final screenshot. Evidence: `refactor-operation-tasks`,
  including `verification.json` (2404-2406). No real Bin/admin/process termination was used.
  Active-history ordering/eviction is the next separate safety item. Column/icon generations,
  browser extraction ownership, other workers and all remaining Phase 3-5/final gates remain.

- R3 active-history ownership complete: Undo/Redo wait for active file operations, pause queued
  execution and block new mutations/other history actions until their outcome is applied.
  Cancellation and a finished-but-unacknowledged worker do not release that ownership.
  The toast shares the same headless availability policy. Ordinary transfers still run in
  parallel; queued execution resumes afterward and review intents remain available.
  A Core-owned pending snapshot retains the original entry, direction, unattempted steps and
  prior partial inverses. Completion restores an evicted entry with an explicit sticky warning,
  merges confirmed receipts and persists the normal Undo/Redo direction; unknown effects keep
  a replay barrier. Raw id-only completion is now crate-private, so app callers cannot silently
  discard returned effects when the original entry is missing. Spawn failures use the retained
  steps even after eviction. A missing history snapshot is an explicit conservative failure.
  Three Core eviction/partial/restart/barrier cases, one actual-worker ownership case and the
  strengthened Undo/Redo spawn-failure case pass. Selected gate: **184 passed / three ignored**
  (102 Ops, 82 app/native/job/size/refresh/archive/comparison-save), formatting, strict Ops/app
  all-target Clippy, app build and whitespace checks (2409-2410).
  Isolated native creation/Undo and restart/Redo assert actual empty-folder removal/recreation
  and persisted guarded history (`refactor-history-order/verification.json`, 2411).
  No real Bin/admin/process termination. Native links, browser extraction, column/icon and other
  workers, legacy history, persistence recovery and remaining Phase 3-5/final gates remain.

- R3 auxiliary column ownership complete: a renderer-independent service owns named cancellable
  listing tasks instead of raw threads/path-only global App replies. Replacing, invalidating,
  refiltering or evicting a request cannot apply late results to a new same-path slot. Results
  wait for actual exit, including final-wake failures. Immutable shared listings avoid moving
  whole vectors through the renderer.
  Frame-scoped retention uses the union of both visible panes, fixing their mutual eviction/
  re-request loop. Actual pane listing generations invalidate related parent/preview columns
  after refresh/watch changes; F5 and confirmed/unconfirmed operation scopes use the same
  native-safe hierarchical policy. Unrelated listings retain their cached data.
  Native/special names use the shared OS path and parent-relative entry construction. Open/
  spawn/panic failures are visible instead of appearing empty; partial enumeration retains
  valid entries plus a bounded explicit diagnostic. Failures require refresh, not a hot retry.
  Cancellation is cooperative around enumeration/sorting, not forcible native-I/O interruption.
  Six new cases and **69 selected tests pass** (35 Core, 34 app column/job/refresh/size), with
  formatting, strict Core/app all-target Clippy, app build and whitespace checks (2415-2416).
  The single-pane native reference matches with **zero raw changed pixels/no masks**; a
  separate dual-pane capture visibly retains both parents/previews and fixture hashes are
  unchanged (`refactor-column-tasks/verification.json`, 2417-2418).
  Native links, archive-browser extraction, icon/thumbnail and other workers, legacy history,
  persistence recovery and remaining Phase 3-5/final gates are still pending.

- R3 shell icon/thumbnail ownership complete: at most two named tasks retain their capacity
  through actual thread exit, including cancelled native calls and final-wake failures. A
  newest-first queue keeps at most 400 pending requests. There are no immortal COM workers,
  shared queue mutexes or global `Msg::Icon` replies. Opaque retained tickets prevent stale
  same-path results from entering replaced or evicted slots.
  Shared listing revisions cover both visible panes, including watch refreshes. F5, operation
  scopes and page refreshes invalidate/retry the relevant caches; unrelated and shared type
  icons remain cached. Eviction bounds all completed outcomes (including unavailable/failed
  images) to 1,500 entries and accounts at most 128 MiB of source RGBA; this is not a bound on
  total process/GPU/native-provider memory. In-flight requests are cancelled, not resurrected,
  when their cache generation is removed. Native calls are not forcibly interrupted.
  The renderer-independent platform boundary owns COM initialization, HICON/HBITMAP/DC cleanup,
  checked dimensions/allocation and native string validation. The shared UI adapter preserves
  premultiplied versus unmultiplied alpha. Quick Look/property callers balance COM initialization
  and propagate infrastructure failures; ordinary unsupported thumbnail handlers remain optional.
  Spawn errors pause new requests until refresh; current and retired task panics remain explicit.
  An owned red case proved the Windows shell can thumbnail a different, trimmed display alias
  for trailing-dot/space parents; verbatim shell requests instead failed with error 87.
  Normalization-sensitive names are therefore explicitly unsupported by the shell-image
  adapter rather than silently displaying the wrong file. Built-in icons and native filesystem
  operations remain available; this does not claim Windows shell handlers support every native
  or long path. Ordinary/extended ordinary BMP requests retain identical pixels.
  Nine new managed-cache and four native COM/image cases pass. Selected gate: **67 passed**
  (17 platform, 50 app icon/column/preview/media/job/refresh/size), formatting, strict selected
  all-target Clippy, app build and whitespace checks (2428/2434; earlier native red 2422-2424
  and the newly verified unavailable-handler result 2426).
  Native TIFF Quick Look/Windows properties match with zero changed pixels/no masks.
  An actual live PNG overwrite changes the displayed gradient to red and matches reopening
  the updated files with zero raw changed pixels (2435). Temporary PNG cleanup and original
  fixture hashes are verified. Main/F5 scenes have exactly two one-unit RGB differences in
  the native TXT icon fold; channel tolerance 1 passes, but these are **not raw-zero** claims.
  The initial mismatched real-pointer hover was rejected and replayed explicitly.
  Evidence: `refactor-icon-tasks/verification.json` and `matched-differences.json` (2436).
  No real Bin/admin/unrelated-process termination was used. Full platform extraction, native
  link effects, browser extraction, other workers, legacy history/persistence recovery and
  remaining Phase 3-5/final system/regression gates are still pending.

- R3 guarded hard-link/junction effects complete: owned red cases reproduced hard-link Undo
  recycling a foreign replacement, a junction resolving to its lossy UTF-16 display alias and
  junction copying incorrectly requiring symbolic-link privileges (2441). Native counted-name
  hard-link creation captures the actual source identity without replacing existing names.
  Junction production retains the original directory creator, verifies its reference against
  that live identity and sets bounded native reparse data without lossy target conversion.
  Target preparation also preserves trailing-dot/space names before absolute-path resolution.
  Destination parents must be ordinary directories; unsupported/reparse parents fail explicitly.
  Guarded removal refuses ordinary/replaced entries; validated snapshots preserve raw UTF-16,
  relative flags and dangling targets through JSON Undo/Redo. Hard-link Undo uses guarded
  recycling because its name might later be the last link to the data.
  Junction copies preserve their actual link kind, not target contents. Cross-volume moves use
  protected copy/source-removal continuation; retry after JSON restart neither copies again nor
  retains a superseded copy-only inverse. Unsupported cross-volume link kinds fail explicitly
  rather than silently reporting a copy as a successful move.
  Directory reference reopening uses the retained object's current native volume name and
  verifies its live identity before cleanup. Owned native-name/renamed-output tests preserve
  foreign replacements and target bytes. No ownership is inferred from an arbitrary later path.
  Twelve new cases plus strengthened round trips pass. Final selected gate: **215 passed /
  three ignored** (35 Core, 106 Ops, 23 platform, 51 app/native/job/archive/refresh), formatting,
  strict selected-package all-target Clippy, app build and whitespace checks (2450).
  Cross-volume error 17 was injected on an owned single-volume fixture; no real spare disk,
  Bin, admin/Developer Mode change or unrelated process termination was used.
  Symbolic creation/copy still uses the legacy unowned boundary and is **not complete**;
  privilege-unavailable symbolic tests do not establish an actual symbolic round trip.
  Archive-browser extraction, other workers, legacy history, persistence recovery and the
  remaining Phase 3-5/final workspace/system gates are still pending.

- R3 temporary archive-output ownership complete: two owned red cases proved opening the same
  entry overwrote edits in an earlier copy and corrupt streams left partial files (2453).
  Every Open now reserves a new create-only temporary root. Existing output code creates
  descendants relative to retained creator handles, never replacement paths. Actual creator
  references survive codec/cancellation failures and children-first exact cleanup; foreign
  replacements/children are preserved and cleanup errors are explicit.
  Archive catalog/Open readers retain the actual opened file with ordinary writers excluded
  during decoding. Completed temporary files release writer handles before handoff. Short
  identity-checked read leases pin ordinary output names while allowing external reads/writes.
  Failed handoffs clean owned data; unknown launch effects retain the copy and warn. Accepted
  copies stay in the user's temporary storage for the external app to read/edit, rather than
  being deleted on browser/app close. This deliberately does not implement a cache-eviction
  policy for accepted external copies or control asynchronous external-app behavior.
  A shared bounded archive pump now handles cancellation separately from retriable Interrupted
  errors. The first implementation's cancellation test caught an Interrupted retry-spin; only
  that owned test process was stopped and its specifically resolved fixture removed. A native
  test also proved metadata-only handles did not enforce deletion sharing; real read access
  now pins names. Root replacement is injected before child creation, since ordinary Windows
  directory rename refuses the completed tree's retained child handles (2455-2463).
  Nine added cases cover independent opened copies, real partial output, cancellation/panics,
  failed/unknown/accepted handoffs, file/root replacement, native source/parent names and actual
  reader sharing. **204 selected cases pass / three ignored** (106 Ops, 23 platform, 75 app
  archive/native/job/refresh), with formatting, strict platform/app all-target Clippy, app build
  and whitespace checks (2463-2464). No actual default-app launch, real Bin, admin change or
  unrelated process termination was used. Unix path pinning fails explicitly and was not run.
  Archive browser/open named-task ownership remains next; symbolic ownership, other workers,
  legacy history/persistence and the remaining Phase 3-5/final system gates are still pending.

- R3 archive-browser task ownership complete: catalog and accepted file Opens now use named,
  feature-owned tasks instead of raw threads, global catalog replies and wrapping request IDs.
  Replacing/closing a browser cancels only its catalog; accepted Opens retain independent
  ownership. Catalog cancellation is checked before decoding and before processing entries,
  including unsafe/skipped entries. Native/parser stages remain cooperatively cancellable.
  Open completion receipts survive late task/wake failures and are applied only after actual
  exit. A missing receipt never confirms a launch; concurrent failure notices are combined
  rather than replacing each other in the toast. Retired catalog failures remain visible.
  Normal app close/restart blocks new archive work, persists operation data before cancelling
  accepted Opens, and waits for extraction, exact temporary cleanup and started launches to
  finish. Keep running re-enables acceptance without pretending cancelled work was uncancelled.
  The quit dialog explains pending archive work. Accepted/uncertain external copies retain
  the preceding temporary-storage policy; no eviction or forcible native interruption is added.
  Eight lifecycle cases plus a catalog cancellation regression cover stale results, actual-exit
  ordering, real partial-output cleanup, browser/app close and confirmed/unknown launch results.
  **56 focused app cases pass**, with formatting, strict app all-target Clippy, app build and
  whitespace checks. Native TAR browsing displays both safe entries and the skipped unsafe
  entry; actual folder navigation displays `/docs/` and `readme.txt` (22 B). Fixture SHA-256
  remains unchanged. Evidence: session artifact `refactor-archive-tasks`.
  The 1140x430 archive-window comparison has exactly two one-unit RGB changes in the native
  TAR icon visible through the glass background, not a raw-zero match; tolerance 1 passes
  with no masks. The first replay's changed navigation-tree backdrop was rejected, then the
  owned directory topology was matched. Default-app launches are injected in lifecycle tests;
  the native pending-Open quit dialog/default associations were not exercised. No real Bin,
  admin/global change or unrelated process termination was used.
  Remaining listing/service/feature workers, symbolic ownership, legacy history/persistence
  and the other Phase 3-5/final workspace/system gates are still incomplete.

- R3 primary directory-listing ownership complete: an owned red case reproduced a worker
  wake panic leaving a listing permanently in progress (2480). Core Lister now owns one named
  task and per-request batch receiver. Globally nonreused task generations replace the wrapping
  local counter; replacement/drop cancels and retires old work without accepting its output.
  Terminal success/failure follows every queued batch and actual thread exit. Spawn errors
  become the pane's explicit filesystem error instead of panicking the UI.
  Sixteen queued batches bound stalled consumers; retiring the sole receiver releases blocked
  producers. Native paths, early streaming, skipped-metadata counts, refresh and selection
  policies remain. Cancellation surrounds native enumeration boundaries, not forced I/O.
  Four new lifecycle cases cover the reproduced panic, stale output, actual-exit/FIFO ordering
  and cancellation under backpressure. **39 Core and 13 dependent app cases pass**, with fmt,
  strict Core/app all-target Clippy, app build and whitespace checks (2482/2488/2492).
  Native primary/F5 views retain the selected `right.rs` and both fixture hashes. Both full
  screenshots have six measured one-unit RGB differences confined to the two native RS icon
  folds; tolerance 1 passes with no masks, not a raw-zero match.
  The owned 100k-file workload completes with all entries: the old debug binary reports 573 ms,
  final pipeline runs report 485/463 ms, and rounded private bytes remain 100 MiB. An initial
  two-batch experiment caused producer stalls (1363/836 ms) and was rejected before commit.
  These local worker-time samples are not end-to-end latency guarantees or CI thresholds.
  See `docs/PERF.md` and session artifact `refactor-listing-tasks`. The explicitly created
  `target\refactor-listing-perf-9bc05773` fixture is retained for final regression and must be
  cleaned then; it contains exactly 100,000 ordinary empty files. No real Bin/admin/global
  change or unrelated process termination was used. Other workers and the remaining Phase
  3-5 safety/persistence/architecture/final system gates remain incomplete.

- R3 dialog/keyboard registry complete: each typed registration declares its global-key policy
  and rendering callback together. A local declarative macro generates unique slot IDs and the
  ordered table, removing the separate sixteen-condition modal gate and frame render list.
  Dialogs/shortcut capture still precede the palette and focused terminal; modeless windows keep
  their existing policy. Every renderer is still called in the original order, including hidden
  views that poll/finalize work. Per-view key handling remains view-owned.
  Models deliberately remain feature-owned instead of moving long-lived comparisons, jobs and
  accepted archive Opens into disposable UI trait objects; App grouping/narrow environments
  remain the separate R3 decomposition item.
  Two focused routing/render-order regressions, formatting, strict app all-target Clippy, build
  and whitespace checks pass (2498). Native primary navigation and Checksums after attempted
  Ctrl+Shift+P/Home both match before with **zero raw changed pixels**, no masks (2500).
  The selected `right.rs` stays selected and its displayed SHA-256 matches the independently
  verified unchanged fixture bytes (`refactor-overlay-registry/verification.json`).
  Other workers, symbolic/legacy history, persistence and Phase 3-5/final gates remain incomplete.

- R3 toolbar-search ownership complete: name/index, tag and content searches now use per-tab
  named tasks instead of raw threads, ignored spawn errors and global result messages.
  Two queued full snapshots bound stalled consumers; polling processes at most that queue
  length and only finalizes after actual exit. Final/partial data survives a late task failure
  with an explicit status error; missing final results cannot leave a permanent busy state.
  Enter, invalidation, replacement, clear and tab drop retire old requests and release blocked
  producers. All tab requests are polled, including inactive tabs; changed-folder output cannot
  project into a new location. Cancellation surrounds directory-entry/index-result processing,
  without claiming interruption inside native/index/extractor calls.
  Four added lifecycle cases and the strengthened actual-worker invalidation case pass, with
  all **13 selected cases** (seven search, four operation-refresh, two overlay), formatting,
  strict app all-target Clippy, build and whitespace checks (2503).
  Native name/content/tag scenes match before with **zero raw changed pixels**, no masks (2504).
  Name/content find `right.rs`; content retains its matching-line snippet. The isolated tag
  store is empty and correctly returns zero rows; no global tags/configuration were changed.
  Both fixture SHA-256 values are unchanged. Evidence: `refactor-box-search-tasks/verification.json`.
  The name-index/content services themselves, other workers, symbolic/legacy history,
  persistence and the remaining Phase 3-5/final gates are still incomplete.

- R3 navigation-tree worker ownership complete: a renderer-independent child cache owns one
  named request per path. Invalidating drops the old task/receiver, so late same-path output
  cannot refill a new cache. Pending refreshes do not spawn duplicates and keep previous rows
  until actual exit; failed refreshes retain those rows with an explicit error.
  Spawn/read/panic failures and partial enumeration now surface as notices plus persistent
  inline diagnostics/Retry, rather than successful empty leaves or automatic retry loops.
  Root paths, natural directory-only ordering and existing hidden/protected/link policy remain.
  Cancellation is checked around enumeration/sorting boundaries, not forced through native calls.
  Six new cache/lifecycle/enumeration cases and **14 selected cases** (six tree, six columns,
  two overlay) pass, with formatting, strict app all-target Clippy, build and whitespace (2509).
  The suspected native trailing-dot/space parent alias issue **did not reproduce** in the old
  loader (2508); its passing owned regression is retained, not presented as a bug fix.
  Native primary and explicitly expanded project-tree scenes match before with **zero raw
  changed pixels**, no masks, and unchanged two-file hashes (2511).
  Evidence: `refactor-navtree-tasks/verification.json`. Native error/Retry clicking is not claimed
  exercised by those normal scenes. F5/operation-related tree invalidation is the next separate
  verification/fix; sidebar Places and other worker families, native identity, persistence and
  the remaining Phase 3-5/final gates are still incomplete.

- Navigation-tree freshness is fixed separately after a native reproduction showed F5/the
  watcher updating the main file list while its expanded navigation parent remained an empty
  leaf. Shared listing revisions and explicit F5/operation scopes now retire related requests
  and coalesce replacements once per frame. Previous rows, expansion and unrelated caches
  survive; no transient ancestor-cache clearing clamps the scroll position.
  At most eight actual-live tree tasks run, including cancelled native I/O awaiting exit.
  Further refreshes/new requests wait; retired infrastructure failures are explicit.
  Three added regressions cover actual-pane refresh, offscreen operation scopes, same-path
  late output, same-frame coalescing, unrelated retention and actual-exit-bounded queuing.
  All **21 selected cases** (nine tree, six columns, four operation scopes, two overlay),
  formatting, strict app all-target Clippy, build and whitespace pass (2516).
  The native live replay now shows `refresh-probe` in both views, with the original parent
  expanded and `right.rs` still selected; both fixture hashes survive and the empty probe is
  removed. The ordinary main scene has **zero raw changed pixels**, no masks (2517).
  Evidence: `refactor-navtree-refresh/verification.json` and `live-refresh.ps1`.
  The live scene exercises watcher/F5 together, not their independent timing; the actual-pane
  headless case isolates listing-generation refresh. Native operation-dialog replay and Retry
  clicking are not claimed here. Places, remaining workers and Phase 3-5/final gates remain.

- Sidebar Places discovery now owns a named renderer-independent task instead of a raw
  thread/global message. New refreshes cancel obsolete work, coalesce and wait for actual exit
  before starting another, bounding even noninterruptible discovery to one live request.
  Spawn/panic/missing-result failures retain the previous snapshot and expose explicit notices
  and persistent Retry in the sidebar/This PC. Normal refresh retains rows; explicit Rescan
  preserves its prior clear-and-load behavior. Typed known-folder values share one UI adapter.
  Three new lifecycle cases and **14 selected cases** (three Places, nine tree, two overlay),
  formatting, strict app all-target Clippy, build and whitespace pass (2523).
  Native primary pixels match exactly; Quick Access/This PC labels, ordering and layout remain.
  This PC is **not** a raw-zero match: the first pair differs by 2,299 pixels only inside the
  native C-drive image. An explicit F5 gets its real image and leaves 76 image-only pixels,
  maximum RGB delta 8; all pixels outside that image match (2525-2528). No masks were applied.
  The pre-change captures also show Windows' asynchronous E_PENDING/fallback versus ready
  image states. The first early capture had a transient shell-image error toast and was not
  accepted as the settled reference. Provider-ready image determinism remains R4 work.
  Fixture digests are unchanged. Evidence: `refactor-places-tasks/verification.json`.
  Native Retry clicking, actual WSL mounts and admin/hardware paths are not claimed.
  Existing drive/registry/WSL discovery error policies are unchanged; their adapter review
  and the observed blank WSL UNC-root caption are separately tracked. Other Phase 3-5/final
  work remains incomplete.

- Shared latest-only read-query ownership is implemented in Core before the remaining
  metadata migrations. `LatestQuery` keeps one actual-live task plus one replaceable pending
  closure, retires/cancels obsolete work without accepting its result and starts the newest
  request only after actual exit. Retired failures and deferred spawn failures both survive
  the same poll; immediate spawn failure cannot leave a phantom pending request.
  The API explicitly excludes mutating jobs because old query values are discarded.
  Three added concurrency/error cases and all **10 Core task cases**, formatting, strict
  Core all-target Clippy and whitespace pass (2530). No production caller is migrated by this
  foundation commit, so no UI/native behavior change or screenshot gate is claimed.
  Reuse in Places/details/completion is next; metadata workers and other Phase 3-5/final
  seams remain incomplete.

- Places now uses Core's shared latest-query owner instead of a second task/pending
  state machine. Accepted snapshots, explicit Retry/Rescan, missing-result diagnostics
  and retired failure notices are preserved. Feature tests cover snapshot retention,
  replacement, late failure/recovery and missing output; generic scheduling/spawn coverage
  remains in Core. All **14 selected app / 10 Core cases**, formatting, strict Core/app
  all-target Clippy, app build and whitespace pass (2533).
  The isolated native main scene matches the accepted Places reference with **zero raw
  changed pixels**, without masks (2534-2535). The first comparison invocation used
  incorrect parameter names; the saved capture was compared using the script's actual
  `Expected`/`Actual` parameters, without recapturing. Evidence:
  `refactor-places-tasks/reuse-verification.json`. Details/completion/hover metadata workers
  and the remaining Phase 3-5/final gates are still incomplete.

- Details previews now have renderer-independent data/request ownership, composed with
  per-pane texture caches. Shared latest-only queries reject old A-to-B-to-A results and
  retain actual-exit ownership; hidden/narrow/inactive panes cancel pending reads, and
  reopening resumes an interrupted read without erasing accepted cached data. Separate
  pane owners prevent one pane replacing the other's request. Global path-only details
  messages/raw worker threads are removed. Load/infrastructure/retired failures are explicit;
  cancellation checks surround the existing bounded loader, not its native/plugin calls.
  Three added cases and all **10 selected details/preview/overlay cases**, formatting,
  strict app all-target Clippy, app build and whitespace pass (2537). The isolated native
  selected-file details scene has **zero raw changed pixels**, no masks; both fixture
  SHA-256 values are unchanged (2538; `refactor-details-tasks/verification.json`).
  Same-path F5/watcher freshness and remaining synchronous details metadata reads are
  separately tracked, not silently included in this ownership migration. Completion,
  hover summaries and the remaining Phase 3-5/final gates are incomplete.

- Same-path details freshness is fixed separately after a live native reproduction:
  the file list showed the changed 91-byte file while details still displayed the
  original 30-byte preview/size. Shared listing revisions now retire related old reads
  and coalesce the next visible request; unrelated/repeated generations retain their
  cache. F5, watcher and operation-triggered pane reloads share this boundary.
  Two added cases, including real file bytes/metadata and actual-pane selection retention,
  and all **22 selected details/preview/tree/operation/overlay cases** pass, with formatting,
  strict app all-target Clippy, build and whitespace (2541).
  The repeated native edit now shows the updated preview and 91 bytes in both places;
  selection remains. Watcher activity and F5 are exercised together, not independently
  timed. The ordinary details reference remains **raw-zero**, without masks (2540-2542;
  `refactor-details-refresh/verification.json`). Only a newly created owned probe directory/
  file was changed, then removed nonrecursively. Remaining details metadata I/O, completion,
  hover summaries and the other Phase 3-5/final gates are incomplete.

- Details rendering no longer queries the filesystem for folder kind or creation time.
  The owned read captures a native-aware metadata snapshot alongside the existing bounded
  preview; metadata failure retains usable preview data and an explicit diagnostic.
  Loading icons use the pane's existing entry snapshot. Accepted metadata stays fixed
  until the related listing refreshes, rather than doing per-frame native/network reads.
  The actual-byte/refresh regression now checks this snapshot boundary. All **12 selected
  details/preview/overlay cases**, formatting, strict app all-target Clippy, build and
  whitespace pass (2545).
  Empty-folder details match with **zero raw changed pixels**; the file scene differs by
  **666 pixels only in the listing elapsed-time label** (0 ms versus 32 ms), inclusive
  bbox `[1645,1095,1752,1107]`, every other pixel unchanged (2544, 2546-2547).
  No masks or recaptures were used and no raw-zero file-scene claim is made. Both fixture
  hashes survive; the exclusive empty-folder fixture was removed nonrecursively.
  Evidence: `refactor-details-metadata/verification.json`. Completion, hover summaries
  and the remaining Phase 3-5/final work are incomplete.

- Go to folder completions now have renderer-independent owned state and bounded enumeration.
  The persistent owner retains one actual-live slot across palette close/reopen; hidden
  polling reports retired failures, and changed query/base/mode cancels obsolete output.
  Native base paths participate in request identity, including same-query A-to-B-to-A
  navigation. Global string-only completion messages/raw threads are removed.
  Enumeration preserves native child paths, scans at most 20,000 entries including read
  errors and keeps the existing 30-match cap. Read/inspection/partial/truncation failures
  now have explicit bounded diagnostics and Retry rather than empty-success results.
  Known typed folders and partial children survive relevant enumeration failures.
  The old reused-PID test fixture is replaced by exclusive timestamped ownership/cleanup.
  Five added cases plus the migrated completion case and all **13 selected completion/
  details/overlay cases**, formatting, strict app all-target Clippy, build and whitespace
  pass (2549). The native exact-path-plus-six-folders scene matches with **zero raw changed
  pixels**, no masks; a missing-path scene visibly shows its read error and Retry, with
  both fixture hashes unchanged (2550; `refactor-completion-tasks/verification.json`).
  Retry recovery is exercised against real owned folders headlessly, not by a native
  Retry click. Hover summaries and the other Phase 3-5/final gates remain incomplete.

- Folder-hover summaries now have a renderer-independent owned cache and one actual-live
  latest-only query. Replacing/leaving a hover cancels pending work without losing its
  exit/failure ownership; evicted/obsolete keys cannot be repopulated by late output.
  The existing 256-entry clear policy and normal top-four name/size presentation remain.
  Global folder-tip messages/raw threads are removed. Native-aware scanning checks
  cancellation and the existing 50k-entry/1.5-second cooperative budgets; native I/O
  itself is not forcibly interruptible. Read/inspection/overflow/limit failures retain
  explicit diagnostics; partial size is an "at least" lower bound, never a false
  empty-folder success. The transient fixture helpers also have atomic collision guards.
  Six added cases and all **19 selected hover/completion/details/overlay cases**,
  formatting, strict app all-target Clippy, build and whitespace pass (2553).
  The native 45-byte nested folder summary and surrounding UI match with **zero raw
  changed pixels**, without masks; the exclusive fixture was removed using exact
  file/empty-directory deletes (2552, 2554; `refactor-folder-tip-tasks/verification.json`).
  Related-listing/F5 hover-cache freshness and cached-error retry are the next separate
  functional item; other workers and the remaining Phase 3-5/final gates are incomplete.

- Folder-tip freshness is fixed separately after a native stale-cache reproduction:
  the Size column refreshed to 95 B while the hovered summary stayed at 45 B.
  Shared listing revisions now invalidate related accepted/pending summaries before
  polling; late same-path output cannot re-enter the cache. Unrelated/repeated generations
  retain their caches. Cached failures explicitly say to Refresh and the changed listing
  generation permits retry without an automatic failure loop.
  Two new cases exercise actual-pane reload/selection, real file bytes, cached read-error
  recovery and queued obsolete results. All **28 selected hover/details/tree/operation/
  overlay cases**, formatting, strict app all-target Clippy, build and whitespace pass
  (2557). The repeated native edit shows 95 B in both the tooltip and column; watcher
  activity plus F5 are combined, not independently timed (2556, 2558).
  The ordinary 45-byte reference remains **raw-zero**, without masks; fixture files/
  empty directories were removed exactly/nonrecursively and the two persistent fixture
  hashes survive. Evidence: `refactor-folder-tip-tasks/refresh-verification.json`.
  Details/completion/hover metadata request ownership is complete. Other worker families,
  application composition, persistence and the remaining Phase 3-5/final gates are not.

- Git status worker ownership is complete: per-repository named latest-query owners
  retain actual-exit bounds across cancellation, reject retired output and report late
  infrastructure failures. Two live requests cover both visible panes; navigating or
  disabling badges cannot bypass that budget. Existing refresh/backoff, branch parsing,
  badges, folder roll-up and ignored-name dimming remain. Failures are explicit and
  identical repeated errors do not produce per-frame notifications.
  Four added lifecycle cases and both moved parser cases cover independent repositories,
  recent-cache reuse, cancelled actual-live capacity, active/retired panic handling and
  missing-executable suppression. All **11 selected Git/Places/overlay cases**, formatting,
  strict app all-target Clippy, build and whitespace pass (2561).
  The owned native repository retains `main — 4 changes`, Added/Untracked letters,
  folder dot and dimmed ignored file (2560, 2562). Seven pixels differ by one RGB unit,
  all in the native `.gitignore` blank-file icon fold, bbox `[422,415,429,422]`;
  every other pixel matches. This is not a raw-zero pass; no masks or recaptures (2563).
  Owned repository contents are asserted and its exact temporary tree is cleaned.
  Evidence: `refactor-git-tasks/ownership-verification.json`.
  Git subprocess cancellation/time/output bounds, synchronous root discovery and F5
  freshness are explicitly separate next items; other Phase 3-5/final work remains.

- Git subprocess bounds are complete as a separate behavior/safety item. Status reads
  reuse the shared private-process runner with cooperative cancellation, a 30-second
  timeout and the existing 16 MiB combined output limit; owned children/descendants are
  stopped/reaped, not unrelated processes. Nonzero status without stderr has an explicit
  exit-status error. Cancellation/time/output errors no longer masquerade as a missing
  Git executable or a successful truncated status snapshot.
  One new Git cancellation/classification case plus all **11 selected Git/process
  cases**, formatting, strict app all-target Clippy, build and whitespace pass (2565).
  Existing shared runner cases exercise actual owned timeout/cancel/output/inherited-pipe
  behavior; the new Git case verifies cancellation before launch.
  The native repository still shows the same branch/four changes/badges; only the same
  seven one-unit native blank-file-icon fold pixels differ from the original reference,
  bbox `[422,415,429,422]`, with every other pixel unchanged and no masks/recapture
  (2566; `refactor-git-tasks/process-verification.json`). Exact owned repository cleanup
  and file-byte assertions pass. Root-discovery I/O and F5 freshness remain next.

- Git root discovery is now a renderer-independent owned read, not synchronous ancestor
  metadata in tab/frame updates. Discovery and status share the same two actual-live
  slots, including cancelled I/O until exit. Cached nonrepositories remain cached;
  root invalidation cannot drop pending ownership or accept a just-obsolete marker.
  Native metadata inspection failures are explicit, cached against retry loops and
  refreshable. Existing share/WSL/page exclusions remain unchanged.
  Three added cases exercise owned worktree markers/ancestors, off-thread/absent-cache
  projection, failed lookup retry and a real inner-marker removal with queued old data,
  including mixed discovery/status capacity. All **16 selected Git/process/overlay
  cases**, formatting, strict app all-target Clippy, build and whitespace pass (2568).
  Native normal Git data, badges, dimming, layout and text remain identical (2569).
  **4,396 changed pixels** are confined to the four native/fallback file-icon images,
  bbox `[402,410,432,611]`, max RGB delta 210; every other pixel matches. This is not
  raw-zero, and no masks/recaptures were used. Provider-ready deterministic image gating
  remains explicitly tracked in R4; this commit does not change image code/policy.
  An isolated child environment without Git visibly shows persistent **Git unavailable**
  plus the start failure. Only that child's inherited PATH is changed; host settings and
  global Git config are not. Exact owned fixtures are byte-asserted and cleaned.
  Evidence: `refactor-git-tasks/discovery-verification.json`. Status-cache/F5 freshness
  remains a separate next functional item; other Phase 3-5/final seams are incomplete.

- Git freshness is fixed separately after **three genuine red cases** reproduced
  accepted status staying behind backoff, queued obsolete status being accepted after
  F5, and a missing-executable latch surviving refresh (2571).
  Shared listing revisions now invalidate related root/status reads before polling.
  F5 scopes invalidation to the current folder/repository and bypasses old refresh
  timing while retaining unrelated caches and actual-live cancellation ownership.
  An availability epoch prevents an older unrelated start failure from disabling a
  newer explicit executable retry. Listing-cache notices are combined instead of
  overwriting one another inside that frame stage.
  Five added cases include owned file-backed status inputs, an actual Pane reload/
  selection check, unrelated/repeated-cache retention and the late-availability race.
  All **47 selected Git/details/hover/tree/operation/overlay/process cases**, formatting,
  strict app all-target Clippy, build and whitespace pass (2577).
  Native owned-file creation plus watcher activity/F5 shows six rows, `main — 5 changes`,
  Untracked on `late.txt`, and the original `.gitignore` selection retained (2578).
  This verifies integration, not independently isolated watcher/F5 timing.
  Normal native rendering again has only seven one-unit icon-fold pixels different
  from the original, bbox `[422,415,429,422]`; every other pixel matches, no masks.
  The attempted native slow-monitor red replay was **rejected**: an existing command-scope
  fsmonitor override prevented the owned local hook. It was not changed/bypassed
  (2572-2576); deterministic production-service red cases are the race evidence.
  Exact owned fixtures are byte-asserted/cleaned; temporary rejected BMP removed.
  Evidence: `refactor-git-tasks/refresh-verification.json` and `rejected-slow-probe.json`.
  The Git worker/discovery/freshness family is complete; indexing/content/snippet and
  other workers, remaining Phase 3-5 seams and final workspace/system gates are not.

- Shared document extraction now accepts an already-open reader while the existing
  path API forwards to the same bounded codec pipeline. This pure prerequisite lets
  upcoming native-aware snippet reads retain their selected file object rather than
  reopening a display/path alias. Limits, parsing and output truncation are unchanged.
  All **six content regressions**, formatting, strict content/app all-target Clippy and
  whitespace pass (2581). Tests use an exclusive temporary root that is cleaned exactly.
  The selected `content:friend` native baseline visibly retains the expected greeting
  line and unchanged two-file hashes (2580; `refactor-snippet-tasks/before.png`).
  Owned snippet requests and their protected native reads are next; no caller migration
  or remaining Phase 3-5/final completion is claimed by this foundation.

- Content snippets now have immutable native-path/term keys, one actual-live owned read,
  a newest-first 400-entry pending queue and a 1,500-entry cache. Both panes retain their
  independent query contexts; hidden/evicted work cannot repopulate replacement entries.
  The immortal sleep loop, mutable shared terms and wrapping generations are removed.
  Native-aware opened-file readers preserve selected names and bound document/text input;
  unknown-extension text retains its existing larger character window. Read/task failures
  have explicit cached/inline diagnostics rather than false no-match results or retry loops.
  Six new cases and all **11 selected snippet/content/search cases**, formatting, strict
  app all-target Clippy, build and whitespace pass (2584). Exclusive test storage is cleaned.
  The native selected matching line and full scene match with **zero raw changed pixels**,
  no masks, and unchanged two-file hashes (2585, strict comparison 2587).
  Evidence: `refactor-snippet-tasks/ownership-verification.json`. Cancellation is cooperative,
  not forcible native/parser interruption. Same-path listing/F5 freshness and failed-cache
  retry are the next separate functional item; legacy indexed-search reads/index workers
  and remaining Phase 3-5/final gates are not complete.

- Search-result refresh routing is fixed separately after the native snippet probe exposed
  F5/watcher retaining a **27 B** result for an actual **38 B** file (2589). Tabs now route
  result refreshes to the search owner, preserving query/label/selection; ordinary folders
  retain their directory reload. Retained nonreused search-task generations identify related
  refreshes to shared listing caches instead of permanent result generation zero.
  One new actual-file/Pane/revision case and all **66 selected search/listing-cache cases**,
  formatting, strict app all-target Clippy, build and whitespace pass (2591).
  Native replay now shows/selects **38 B** while the old matching line remains, isolating
  the still-unfixed snippet cache (2592; `refactor-snippet-tasks/results-refresh-verification.json`).
  Watcher and F5 are combined, not timing-isolated. The exclusive file/root are cleaned
  nonrecursively. Related snippet invalidation/retry is next; other workers and all remaining
  tracked Phase 3-5/final gates are incomplete.

- Snippet same-path freshness is fixed separately after native results showed correct
  **38 B** metadata with the old cached matching line (2592). Shared directory/search
  revisions invalidate related accepted/pending/error contexts before polling; explicit F5
  and operation scopes also reject obsolete work without bypassing actual-exit ownership.
  Cached failures are refresh-retryable, while repeated/unrelated revisions retain caches.
  Two new cases and all **30 selected snippet/search/operation cases**, formatting, strict
  app all-target Clippy, build and whitespace pass (2594).
  Native live replay now shows the actual refreshed matching line/38 B with selection
  retained; watcher/F5 are combined, not timing-isolated. The ordinary scene remains
  **raw-zero**, no masks, with unchanged persistent fixture hashes (2595). Exclusive
  temporary storage and live file/root are cleaned exactly/nonrecursively.
  Evidence: `refactor-snippet-tasks/refresh-verification.json`. Snippet ownership/freshness
  is complete; name/content index and other workers, remaining Phase 3-5 seams and final
  workspace/system/regression gates are not complete.

- Name-index maintenance now owns its named task and scoped rebuild through actual exit.
  Disable/re-enable/admin changes coalesce without overlapping cache writers; failed workers
  retain readable snapshots and require changed intent to restart. Per-frame driving replaces
  settings-change-only polling, and ordinary close waits for the background worker without a
  transfer confirmation. Shared data/status/diagnostic/dirty locks report poisoning explicitly.
  Native watcher callback failures are contained at their thread boundary and retain the root
  diagnostic; bounded change/replay queues request a full rebuild on overflow. Cache and watch
  failures are visible. Search and the existing content reader propagate fallible name access.
  Seven new service cases and one fallible-search case pass with all **34 selected name/search/
  content/job cases**, formatting, strict app all-target Clippy, build and whitespace (2602).
  Owned real-folder tests cover live additions, overflow rebuild, durable cache and shutdown;
  corrupt cache, blocked cache parent and missing watch roots have explicit diagnostics.
  Native two-file indexed search still shows selected `right.rs`, 132 B and "from the index";
  the entire before/after scene is **raw-zero**, no masks, and both fixture hashes survive.
  The helper observed process exit (2603), but did not yet assert its exit code;
  the later exit-checked replay is recorded below.
  Evidence: `refactor-index-workers/verification.json`. Index roots are restricted to the
  exclusive fixture; no real drive scan/admin action is exercised. The underlying scoped
  directory-reader pool still needs separate failure/cancellation supervision; content writer
  ownership and remaining Phase 3-5/final workspace/system gates are not complete.

- The native capture helper now rejects nonzero app exits before converting a captured
  image and includes the exit code in successful output. An owned mock reproduced the
  old false success for exit **42** (2611); exit 42 is now rejected and exit zero accepted,
  with no real mock process launched (2615).
  A real, isolated indexed-search replay asserts **exit=0**, selected `right.rs`/132 B,
  cache creation and unchanged fixture hashes (2612). Its strict comparison has **66**
  changed pixels, all in the elapsed digit (1 ms versus 2 ms), bounding box
  `[1607,1096,1614,1107]`; every other pixel matches (2614). No masks or recapture.
  Earlier pixel references remain valid, but observed process termination alone must
  not be described as a successful exit-code assertion.
  Evidence: `refactor-index-workers/harness-exit-verification.json`. This strengthens
  the existing harness; full asserted native CI/performance/system coverage remains pending.

- Nested name-index readers are supervised after two bounded owned-child red probes
  reproduced indefinite waiting on a reader panic and startup failure after one reader
  started (2606). Named scoped readers now have explicit spawn/panic/queue outcomes,
  bounded result delivery, cancellation-aware collection and close-before-join guards.
  Cancellation waits for executing reads, and late errors survive receiver closure.
  Folder-level read failures retain readable siblings with bounded partial diagnostics;
  the name service retains distinct cache/watch/scan notes instead of overwriting them.
  Rebuild results are explicitly joined on normal/error/cancel paths. The index crate
  reuses Core's hardened panic formatter through one workspace dependency edge; no
  package versions changed. The benchmark consumes the same fallible build contract.
  Three new regression cases plus their bounded child entry point and all **32 selected
  cases** pass (16 app, ten Core, six index), with formatting, strict selected-package
  all-target Clippy, app build and whitespace (2608).
  Native `checked.png` matches raw-zero (2610); the independently exit-checked replay
  exits zero and differs only in the 66 elapsed-digit pixels recorded above (2612/2614).
  Selected data, isolated cache and persistent fixture hashes survive.
  The retained owned 100k-file workload indexes 100,001 records in **158.9 ms**, with
  cache save/load 29.2/56.4 ms (2617; `docs/PERF.md`). This is one local debug observation,
  not a statistical improvement or CI threshold. Exclusive temporary test/cache roots
  are cleaned; only the already-retained 100k corpus remains for final regression.
  Evidence: `refactor-index-workers/walk-verification.json`. Native entry-name/metadata
  limitations, content writers, other workers and all remaining Phase 3-5/final gates
  remain incomplete; no real-drive traversal/admin action was exercised.

- Content-index integrity is fixed separately before writer ownership. Two real owned
  regressions reproduced a failed durable-state commit being overwritten by Ready and
  an out-of-scope search incorrectly claiming an indexed empty result (2621).
  Coverage now requires an actual indexed directory; unsupported/outside folders walk.
  Store open/clear/remove/put/commit failures propagate instead of continuing to Ready.
  Both regressions and all **31 selected content/name/search/snippet cases** pass, with
  formatting, strict app all-target Clippy, build and whitespace checks (2622).
  The native isolated content replay explicitly exits zero, preserves selected
  `right.rs`/132 B, its matching greeting, both caches and the fixture hashes (2624).
  Its 86 changed pixels are solely the elapsed digit (7 versus 8 ms), inclusive bbox
  `[1607,1096,1614,1107]`, max RGB delta 139; every other pixel matches (2625).
  No masks/recapture or raw-zero claim. Evidence:
  `refactor-content-workers/integrity-verification.json`. Legacy extraction/metadata
  suppression, raw worker ownership, other workers and all remaining Phase 3-5/final
  gates remain incomplete. No real-drive scan or administrative action was exercised.

- Concurrent content validation exposed a name-index regression-test synchronization
  gap (2629): Ready is published before its subsequent cache-save diagnostic.
  The bounded test now waits for the actual expected load/save/watch diagnostic as
  well as readiness, then still asserts it. No production behavior changed.
  All **52 selected app lifecycle/search/job cases** and strict app/content all-target
  Clippy pass (2631). That command subsequently found a separate content-library
  metadata-write failure; the library/build gate was not declared complete.

- The content-cache foundation now bounds Windows atomic metadata replacement retries
  for native access/sharing/lock denials, without replaying document insertion or an
  entire commit. Persistent failures still return errors and keep the old metadata;
  other errors are not retried. Four waits total at most 150 ms per replacement.
  Concurrent rapid-commit tests exposed native error 5 twice (2631/2634). An owned
  deny-delete lease deterministically reproduces that metadata replacement failure
  (2636); the original external blocker in the concurrent observations was not identified.
  The adapter preserves mmap reads, native index locks and watcher behavior.
  `Store::close` explicitly drains Tantivy indexing/merging before releasing its writer;
  a 16-commit/reopen/search case retains all 17 documents across the handoff.
  Four added library cases and all **10 content-library / 52 selected app cases**,
  formatting, strict selected all-target Clippy, app build and whitespace pass (2638).
  Owned temporary evidence/test roots are cleaned. No dependency versions changed.
  Evidence: `refactor-content-workers/cache-verification.json`. App service ownership
  is the next separate commit; cache-corruption recovery and other Phase 3-5/final
  gates remain incomplete.

- Content-index ownership is complete. One named actual-live task remains owned through
  disable/name-service/exclusion replacement, rebuild and ordinary close/restart.
  New settings coalesce and parse only when starting their immutable request; an old
  cancelled reader cannot claim complete coverage. Failed/unexpected work stays failed
  without per-frame restarts, while Rebuild explicitly retries stopped failures.
  Headless shared status replaces egui context/raw detached threads and mutex unwraps.
  Store cleanup drains even after a maintenance/wake panic; early/late errors are retained
  together, including an open failure followed by a terminal wake failure. Fallible
  consumers report errors; advanced search retains direct-walk fallback with a diagnostic.
  Close waits for both index owners without inventing a transfer modal.
  Five added service regressions exercise held actual exit, rapid intent changes,
  failure/rebuild retry, real indexing/search/exclusions, writer-lock release, poisoned
  state and real store/wake failures. All **52 selected app cases**, formatting, strict
  app all-target Clippy, build and whitespace pass (2641); the ten library cases passed
  the preceding selected-package gate (2638).
  Native `after.png` matches `fixed.png` with **zero raw changed pixels**, no masks (2639).
  The final built replay explicitly exits zero, preserves selected `right.rs`/132 B,
  matching greeting, both caches and fixture hashes (2642). Its only 75 changed pixels
  are the elapsed digit (8 versus 6 ms), inclusive bbox `[1607,1096,1614,1107]`, max
  RGB delta 139 (2643); every other pixel matches, no masks/recapture.
  Evidence: `refactor-content-workers/ownership-verification.json`. All temporary
  validation roots are cleaned. Legacy extraction/metadata suppression and other
  workers/Phase 3-5 seams remain; no real-drive/admin/hardware action was exercised,
  and the final full workspace/system/regression gate has not yet run.

- The advanced-search drawer retains its active root when reopened from a different
  folder. A headless regression reproduced the original relabeling (2649); the toggle
  policy is now state-owned and cannot replace a still-running request's root.
  All **four focused drawer cases**, formatting, strict app all-target Clippy, build
  and whitespace pass (2650). The native two-result scene explicitly exits zero,
  preserves both fixture hashes and matches the original with **zero raw changed
  pixels**, no masks/recapture (2647, 2651-2652).
  Evidence: `refactor-advanced-search-tasks/root-verification.json`.
  This is the separate functional prerequisite; the drawer's detached worker and
  global completion message have not yet been migrated. Other Phase 3-5/final
  workspace/system gates remain incomplete.

- Advanced-search worker ownership is complete. Its persistent headless state retains
  one named task through Stop/close/reopen, keeps returned partial results and blocks
  replacement until actual exit. Immutable request/engine snapshots replace raw
  threads, redundant running flags and the unkeyed global completion message.
  Frame polling continues while hidden; spawn errors reach the drawer, and work/late
  wake failures stay visible and notify once instead of leaving a permanent spinner.
  Three added lifecycle/backend cases plus the strengthened active-root regression
  exercise held actual exit, rejected overlap, partial-output retention, real backend
  pre-read cancellation, hidden polling, early/late failure/retry and real filesystem
  diagnostics. All **ten selected drawer/backend cases**, formatting, strict app
  all-target Clippy, build and whitespace pass (2654).
  Native `after.png` explicitly exits zero, preserves both fixture hashes and matches
  `fixed.png` with **zero raw changed pixels**, no masks/recapture (2655, 2657).
  Both expected result rows/sizes remain visible. Native pending Stop/close races
  are covered by controlled headless workers, not claimed exercised by this small
  native scene. Cancellation remains cooperative around native/backend boundaries.
  Evidence: `refactor-advanced-search-tasks/ownership-verification.json`.
  Properties/other workers and the remaining Phase 3-5/final gates are incomplete.

- The shared task API now offers `try_outcome`: a returned value or original work
  failure remains separate from a later thread/wake failure. Accepted helper actions
  can therefore retain confirmed completion without hiding an infrastructure error.
  Existing `try_take` and retired-task error precedence are preserved; both paths
  share the same actual-exit gate and nonblocking collection.
  Two added regressions hold terminal exit, preserve completed output through a wake
  panic, retain both early/late errors and verify the legacy precedence.
  All **44 Core / 29 selected dependent app cases**, formatting, strict Core/app
  all-target Clippy and whitespace pass (2660). No dependencies changed.
  This is a shared prerequisite only: production callers have not opted into the new
  outcome API yet. Properties' owned-file native baseline explicitly exits zero and
  preserves fixture hashes (2659); no Windows Properties launch or permission change
  was exercised. Evidence: `refactor-properties-tasks/task-outcome-verification.json`.
  Properties ownership and other remaining Phase 3-5/final gates are incomplete.

- Properties fact/size discovery is now caller-owned. One persistent latest-only read
  retains executing native work through Refresh/close/reopen, rejects obsolete same-path
  output and coalesces pending requests. Native collection is thread-free; a one-snapshot
  nonblocking progress channel replaces shared mutable state and render-time mutex unwraps.
  Progress wakes the owner; final projection waits for actual exit. Read/task failures
  retain partial facts with an explicit incomplete-details notice and no permanent spinner.
  Five added cases cover actual native file/folder facts, held terminal exit, rapid
  replacement/reopen, cancelled native collection, late retired failure, bounded progress,
  active failure and explicit retry. All **14 selected Properties/search/overlay cases**,
  formatting, strict app all-target Clippy, build and whitespace pass (2663).
  Native `after.png` exits zero with unchanged fixture hashes, 132 B size, file identity
  and Windows Properties option (2664). Its only **209 changed pixels** are the live
  Accessed minute, 09:34 versus 09:41, inclusive bbox `[850,636,872,650]`, max RGB delta
  195 (2666-2667). Every other pixel matches; no masks/recapture or raw-zero claim.
  Evidence: `refactor-properties-tasks/read-verification.json`.
  This completes reads only. Native fact-error suppression/render-time probes,
  unbounded WSL commands and metadata-edit task/shutdown ownership remain separate
  tracked items; Properties as a whole and other Phase 3-5/final gates are incomplete.

- Properties native-fact integrity is fixed separately after the owned missing-file red
  regression (2669). Missing metadata cannot become a successful zero-valued Item; genuine
  empty files remain valid and mixed selections retain readable sizes. Directory/entry
  errors have bounded path-specific diagnostics and cannot disappear through iterator
  flattening. Link target kind/availability and relative-target resolution are captured
  by the worker; Properties rendering/actions no longer probe filesystem metadata.
  Three added cases cover missing/empty/partial inputs, bounded iterator failures with
  readable siblings/cancellation, and actual file/folder/missing target snapshots.
  The legacy native attribute/ADS/hard-link test now uses an exclusive create-only fixture.
  All **nine selected Properties/native cases**, formatting, strict app all-target Clippy,
  build and whitespace pass (2673); the initial native-entry type mismatch (2670) was a
  compile failure, not red behavioral evidence. Owned test roots are cleaned (2677).
  Native `facts.png` exits zero with unchanged two-file hashes and the Windows Properties
  option (2674). Its only **448 changed pixels** are live Accessed text, 09:41 versus
  10:04, inclusive bbox `[823,636,872,650]`, max RGB delta 195 (2675).
  Every other pixel matches; no masks/recapture or raw-zero claim.
  Evidence: `refactor-properties-tasks/facts-verification.json`.
  WSL property command bounds, accepted edits/shutdown ownership and all other pending
  Phase 3-5/final gates remain incomplete. No real WSL/symbolic creation or privilege change.

- Bounded command capture now exposes raw `std::process::Output` without changing the
  existing text API. Text capture forwards through the same private-job/cancellation/
  timeout/output-limit/cleanup policy; WSL can adopt it without lossy UTF-8 round trips.
  One new owned-child case preserves exact UTF-16/binary bytes on both streams and a
  nonzero exit status. All **five process cases**, formatting, strict app all-target
  Clippy and whitespace pass (2679), including timeout/cancellation/output-limit and
  inherited-pipe descendant cleanup. No real WSL command or host setting was changed.
  This prerequisite does not yet bound Properties' WSL commands; their adoption and
  accepted edit/shutdown ownership remain next, with other Phase 3-5/final gates pending.

- WSL Properties commands now use raw bounded private-job capture. Metadata receives
  the read owner's cancellation flag and a 30-second limit; accepted chmod/chown share
  a five-minute deadline instead of two unbounded clients. Existing read-root and
  requested default-user/root edit policies are preserved. All owner/group input is
  validated before any chmod, and errors retain earlier completion and partial-effect
  diagnostics. Stopping a Windows WSL client cannot prove Linux work stopped; timeout/
  capture failures say so explicitly and prohibit assuming a safe automatic retry.
  The owned red case (2681) also proved non-ASCII UTF-16 output corruption. BOM and
  NUL-interleaved UTF-16 now decode without corrupting native Unicode or normal UTF-8.
  Four added WSL cases cover decoding, real command construction/cancellation wiring,
  prevalidation, shared deadlines, partial errors and both edit identities using
  injected capture only. All **22 selected WSL/process/Properties cases**, formatting,
  strict app all-target Clippy, build and whitespace pass (2682).
  Evidence: `refactor-properties-tasks/wsl-verification.json`.
  No real WSL, chmod/chown, mounts, privileges or host settings were exercised.
  Mount/distribution command policies remain untouched. Accepted Properties edit/
  shutdown ownership and other Phase 3-5/final gates remain incomplete.

- Properties edit ownership is complete. Native attributes, Unblock and immutable Linux
  submissions run in one persistent named task, not the UI/detached thread. Closing or
  replacing the window cannot abandon accepted work. `try_outcome` retains confirmed
  success/domain errors alongside late exit failure; missing results remain explicitly
  unconfirmed and require refresh before retry. Native Linux paths that cannot be
  represented losslessly are rejected before any permission command.
  Completion refreshes related panes/searches/caches/sizes through the shared Changes
  policy without selecting unconfirmed results. New operations/Undo/Redo/queued work and
  comparison saves cannot overlap an accepted Properties change. Ordinary close/restart
  blocks new edits, waits for actual exit and pauses on edit failure; Keep running
  retains accepted work. The native Windows Properties button is preserved.
  Six new cases and **67 selected Properties/native/WSL/process/jobs/comparison/refresh
  cases pass** (2687); formatting, strict app all-target Clippy, build and whitespace pass
  (2689). An initial held-wake fixture blocked its own UI-thread tick (2685); fault
  injection is now worker-thread-only, not claimed as a product red regression.
  Native `edits.png` exits zero with unchanged two-file hashes (2690). Its **124 changed
  pixels** are 118 Accessed-digit pixels (10:04 versus 10:24, bbox `[851,636,860,650]`,
  max delta 195) and six one-unit native-icon-fold pixels (2692); every other pixel matches,
  no masks/recapture or raw-zero claim.
  Three extra owned native replays exit zero and assert Read-only false/true/false,
  unchanged 42-byte SHA-256 and exact nonrecursive cleanup (2693, 2695-2696).
  Evidence: `refactor-properties-tasks/edit-verification.json`.
  WSL and its permissions are injected, not exercised; pending-edit native quit UI is
  not claimed covered by these completed-action replays. Filesystem-object-bound
  Properties targets remain a separate Phase 4 identity seam; other workers, remaining
  Phase 3-5 seams and final workspace/system/regression gates remain incomplete.

- Application launch ownership is complete. Four detached App workers and synchronous
  new-window spawning are replaced by immutable accepted requests with per-action FIFO
  start/result receipts. Errors remain visible while later requests are pending; confirmed
  returned results survive later panic/wake failures. Unconfirmed effects and unstarted
  requests are distinguished rather than automatically retried.
  Normal close/restart blocks new requests and waits for actual worker exit; failure pauses
  closing and Keep running preserves accepted work. Launched apps remain independent;
  this does not wait for them to close or claim they are ready. Forced owner drop cancels
  unstarted requests without terminating a native dispatch already in progress.
  Five new injected lifecycle cases and **42 selected launch/jobs/Properties/comparison
  cases pass** (2700), with formatting, strict app all-target Clippy, build and whitespace
  (2701). Both isolated native scenes explicitly exit zero with unchanged owned hashes;
  **zero raw changed pixels**, no masks/recapture (2699, 2702-2703).
  Evidence: `refactor-external-launch-tasks/app-verification.json`.
  No real associations, Open with, UAC, external terminal or extra app windows were launched;
  native pending-launch quit UI is not covered by the settled scene. The native STA shell
  menu/Properties host remains the next lifecycle item. Native argument/target identity
  is tracked separately for Phase 4; other workers/Phase 3-5/final gates remain incomplete.

- Native shell dispatch safety/lifetime is complete. A service-owned STA task and bounded
  pointer-refresh tasks replace the immortal/unreported host and detached pointer thread.
  FIFO start/result/reply events retain accepted request outcomes through late failures;
  startup errors, unknown effects and never-started requests are explicit, not retried.
  A private owned kernel event wakes the native loop instead of publishing a possibly
  stale HWND. COM uses the shared apartment guard; hidden-window/COM teardown precedes
  actual thread exit. Rust callback panics cannot unwind through the Win32 procedure,
  failed callbacks stop further dispatch, and a drop guard restores reentrancy state.
  Normal close/restart blocks new requests, waits for dispatch and actual host/helper exit,
  and pauses on failure. Keep running restarts only after the old host exits. Native menu
  commands arriving during closing pause it before App routing; their notices are retained
  alongside worker errors. Windows Properties/menu entry points remain connected.
  This is a safety/lifetime fix, including required callback/cleanup changes, not a pure move.
  Five added cases and **16 selected shell/launch/job cases pass** (2707), including an
  owned bounded callback-panic child and real private STA/window start/stop/restart with
  injected actions. Formatting, strict app all-target Clippy, build and whitespace pass
  after final notice routing (2710; initial full gate 2708). Binding-name compile errors
  (2705-2706) are not behavioral red evidence.
  Native idle-host shutdown explicitly exits zero, preserves both fixture hashes and
  matches the launch baseline with **zero raw changed pixels**, no masks (2709/2711).
  The final build independently exits zero and matches raw-zero after the notice-only
  change (2713); no image was overwritten or recaptured to hide a difference.
  Evidence: `refactor-external-launch-tasks/shell-verification.json`.
  No real menu verb/association/clipboard/UAC operation was invoked. Synchronous shell
  invocation is requested, but **CMIC_MASK_NOASYNC is advisory**: extension/application
  background work is not proven stopped by return. Real native dialogs/third-party async
  compatibility and original/native target binding remain Phase 4 seams, not claims made
  by injected actions. Health/storage and other workers, remaining Phase 3-5/final gates
  are still incomplete.

- WSL distribution discovery is bounded before storage query migration. The existing
  read-only `wsl --list --quiet` request now uses raw private-job capture with a 30-second
  read deadline, the shared output cap and caller cancellation. Unicode decoding,
  internal-distribution filtering, ordering and default-user policy are unchanged;
  cancellation, timeout, excess output and nonzero/empty-error exits are explicit.
  Two new injected discovery cases and **27 selected WSL/process/Properties cases pass**,
  with formatting, strict app all-target Clippy, build and whitespace (2715).
  Existing process cases exercise real owned child cancellation/timeout/output/descendants;
  the WSL discovery cases inject capture and do not invoke WSL.
  The current detached storage caller still supplies a noncancelled flag; persistent
  query ownership/cancellation is the next item, not claimed by this prerequisite.
  Evidence: `refactor-storage-tasks/discovery-verification.json`.
  Validation-scope clarification: ordinary native application startup already requests
  read-only WSL distribution discovery. Prior "no real WSL" native-replay wording does
  not establish absence of that startup request; Linux metadata/permission/mount actions
  remain injected/unexercised. No Linux termination guarantee is inferred from stopping
  a Windows client. Native inventory/SMART partial diagnostics and delayed device identity
  are separately tracked for Phase 4. Other Phase 3-5/final gates remain incomplete.

- Storage inventory ownership is complete. Independent latest-only snapshot and WSL
  discovery owners replace the detached serial thread/global replies; each retains one
  actual-live read and one pending replacement. Rescan/device bursts coalesce without
  applying obsolete same-device results, and WSL cannot hold the disk snapshot hostage.
  Accepted inventory remains visible after native/task failure with persistent diagnostics
  and Rescan; existing failed-distribution clearing/selection policy is preserved.
  Normal close cancels these reads, waits for actual exit and exposes Keep running while
  waiting; resuming requeues interrupted discovery without abandoning its old thread.
  Executing native snapshot calls are only cooperatively cancellable at their boundaries.
  Five new cases and **33 selected storage/health/WSL/job cases pass** (2721); final close-
  wait integration passes all 22 selected storage/job cases, formatting, strict app
  all-target Clippy, build and whitespace (2722). The first held-wake fixture incorrectly
  assumed exact task thread names; explicit injected worker identity corrects it (2720),
  not product red evidence. The first native script lacked a seed property and failed
  before launch (2718); its exact empty config was removed before the baseline (2719).
  Native before/after explicitly exit zero with both fixture hashes unchanged and
  **zero raw changed pixels**, no masks (2723). The dashboard retains one disk/three
  volumes and the same partition layout. No Health, mount/eject, disk-management or UAC
  action was selected; normal read-only startup discovery still occurs.
  Evidence: `refactor-storage-tasks/inventory-verification.json`.
  Pending-read native quit UI is not covered by the settled capture. Native inventory/
  SMART diagnostic completeness and device identity remain separate Phase 4 items.
  Drive-health/admin and accepted storage action ownership are next; other Phase 3-5/
  final workspace/system gates remain incomplete.

- Drive-health source precedence is fixed separately before request ownership. A real
  model regression reproduced administrator temperature/wear replacing the drive's own
  facts when the helper finished first (2725: 80 versus expected 35). Native facts now
  win in either completion order while administrator-only counters remain available.
  The new order regression and all **five selected app/storage SMART cases pass**,
  with formatting, strict app all-target Clippy, build and whitespace (2726).
  Reports are injected/pure; no hardware SMART read, UAC, WSL or disk mutation occurs.
  No renderer change/native Health capture is claimed. Evidence:
  `refactor-storage-tasks/health-precedence-verification.json`.
  Same-disk stale replies, owned read lifetimes, helper transport bounds and all other
  remaining Phase 3-5/final gates are still incomplete.

- Drive-health request ownership is complete, independently of remaining helper IPC
  work. One persistent latest-native query and one accepted administrator task replace
  detached threads/global disk-number replies. Nonreused view generations reject old
  same-disk reports through close/reopen/refresh; accepted administrator reads outlive
  their window without entering a replacement window or spawning overlapping UAC reads.
  Returned data/domain failures survive distinct late task failures; confirmed counters
  remain usable. Closed/refreshed administrator completions are explicitly reported.
  Normal close blocks new reads, cancels native queries and waits for actual thread exit/
  accepted administrator return; Keep running resumes native reads in the same generation,
  retaining the administrator target. Administrator failure pauses closing.
  Five new lifecycle cases and **32 selected app/storage cases pass** (2730); the final
  seven health cases, formatting, strict app all-target Clippy, build and whitespace pass
  (2731). A malformed close-condition patch was corrected after formatting rejected it
  (2728); this is not behavioral red evidence. Native storage/idle-health integration
  explicitly exits zero, preserves both hashes and matches with **zero raw changed pixels**,
  no masks (2732). It does not open Health or exercise SMART, UAC or pending-read quit UI.
  Evidence: `refactor-storage-tasks/health-ownership-verification.json`.
  The helper still has unbounded response reads and a synchronous connect-cancellation
  race; an accepted helper call may therefore hold its worker until the backend returns.
  Native query calls also remain boundary-cancellable only. This item owns dispatch/
  actual worker lifetime, not proof of helper-process exit or physical-device identity.
  `r3-helper-transport` remains a health-family prerequisite; accepted storage actions,
  other workers and all remaining Phase 3-5/final gates are incomplete.

- Bounded Windows process capture is now reusable from the platform crate, ahead of
  helper adoption. The implementation and all five existing process regressions moved
  with Git history; the app retains a forwarding facade and behavior is unchanged.
  Public safe capture/raw-output/error APIs retain cancellation, deadlines, output caps
  and existing cleanup policy. Added only the platform crate's required Windows features;
  no versions or resolved packages changed. All **30 selected cases pass** (five platform,
  25 app Git/WSL), with formatting, strict selected all-target Clippy, app build and
  whitespace (2735). This extraction alone does not change helper commands/IPC.
  Evidence: `refactor-storage-tasks/process-extraction-verification.json`.
  Inspection identified the existing spawn-then-job-assignment containment race: an eager
  descendant may start before its parent enters the private job. The existing delayed-
  descendant case is not proof against that race. Its separate fix is tracked as
  `r4-process-start-containment` before helper adoption; no universal containment claim.
  Helper transport, storage actions, other workers and remaining Phase 3-5/final gates
  remain incomplete.

- Captured command startup is now contained before command entry. The owned exact-job
  probe reproduced execution before assignment against the old runner (2738); commands
  now start suspended, enter their private job, and resume only the verified sole thread
  of the still-live original process. Cancellation/deadline checks also precede resume.
  Unexpected thread/setup states fail explicitly and stop the owned process; std Command
  retains native argument, environment and current-directory handling. This uses stable,
  documented ToolHelp/thread APIs, not nightly startup attributes or reconstructed quoting.
  All **32 selected cases pass** (seven platform, 25 app Git/WSL), with formatting,
  strict selected all-target Clippy, app build and whitespace (2739). The first probe
  attempt (2737) had a binding import error and is not behavioral red evidence.
  Evidence: `refactor-storage-tasks/process-containment-verification.json`.
  Only exact owned children/private jobs were used; no helper/UAC, WSL, disk action,
  unrelated process termination or native UI replay. Helper IPC/lifetime, storage actions,
  other workers and remaining Phase 3-5/final gates remain incomplete.

- The platform now supplies owned overlapped one-client pipe I/O as the helper transport
  prerequisite. Pinned operation state and borrowed buffers remain alive through completion;
  timeout/cancellation target and drain the exact operation, without a connection thread
  or a cancellation-before-call race. Native names, first-instance and remote-client rejection
  are retained. Five new exclusively owned-pipe cases cover early/pending connection,
  bidirectional bytes, deadline/pre-cancel, read-buffer reuse, backpressured-write cancellation
  and EOF. All five, formatting, strict platform all-target Clippy and whitespace pass (2743).
  No production caller has adopted it yet; helper request framing, bounds, acknowledgments
  and actual-process lifetime follow separately. No UAC, actual helper, hardware/disk action,
  real WSL or unrelated process was used. Remaining Phase 3-5/final gates are incomplete.

- Administrator health PowerShell now adopts shared contained raw capture with a
  30-second deadline and 16 MiB output cap instead of unbounded `.output()`.
  Existing script/counter projection and explicit native errors are retained.
  Two injected command/bounds/failure cases and seven process cases pass, with formatting,
  strict helper all-target Clippy, helper build and whitespace (2745). Added the existing
  platform dependency edge only; no versions or packages changed. No PowerShell hardware
  query, UAC, actual helper, WSL or disk action was invoked. Mutating helper commands
  intentionally did not acquire a destructive timeout. IPC and actual helper-process
  lifetime remain the next prerequisite; remaining Phase 3-5/final gates are incomplete.

- Helper communication ownership/bounds are complete. One-use sessions adopt the safe
  overlapped server, verify the client PID against the retained still-live original process,
  require newline-complete frames, cap requests at 8 KiB/responses at 64 KiB, and close the
  pipe before waiting for actual helper exit. This replaces the synchronous connection
  thread/cancellation race and unbounded response allocation. Session cleanup retains this
  lifetime even during unwinding. Native elevated launch now has a safe lossless checked
  path/parameter boundary and balanced COM; no UAC was exercised.
- Confirmed responses remain separate from late process-exit errors. Health keeps returned
  counters alongside both helper and task exit errors, without corrupting the JSON payload.
  Missing/invalid mutation acknowledgments explicitly warn about unconfirmed/partial effects.
  Accepted mutation responses deliberately have no automatic timeout: long full formats
  must not be killed as though they had no effects. Helper failures now exit nonzero.
  Helper framing rejects EOF-only requests before dispatch and bounds outgoing responses,
  retaining confirmed success/failure status if its descriptive payload is oversized.
- Fast MFT reads now receive index cancellation, a ten-minute read deadline and one shared
  conservative 512 MiB retained-record/name allocation budget across volumes; failure falls
  back explicitly to ordinary indexing. This is not a process-RSS guarantee or forced
  interruption of a native filesystem call.
  Nine added cases and all **21 selected cases pass** (13 app, three helper, two index,
  one platform, two storage), with formatting, strict five-package all-target Clippy,
  app/helper builds and whitespace (2747). Owned fake child helpers cover verified peers,
  actual exit, distinct exit-7 acknowledgments, truncated/excess/stalled replies and rejected
  unexpected clients. Pure framing/budget cases and injected health cover the rest.
  Evidence: `refactor-storage-tasks/helper-transport-verification.json`.
  No actual helper service/UAC/hardware SMART/real WSL/disk mutation or native UI replay.
  This completes the health request/transport family, not native SMART/device diagnostics
  or target identity. Accepted storage-action ownership, mutating command output/WSL
  lifetime policies, other workers and remaining Phase 3-5/final gates are incomplete.

- Accepted helper commands now reuse contained capture without an automatic timeout or
  overflow-triggered kill. Their stdout/stderr retention is bounded while excess bytes
  continue draining until primary-process exit; truncation is explicit and fatal I/O errors
  report unconfirmed effects. Disk-management PowerShell and helper WSL attach/detach adopt
  this policy; existing disk/system/mount validation remains. Read-only capture keeps its
  cancellation/deadline/excess-output failure contract.
  Windows/WSL text decoding is shared; helper diagnostics now preserve mixed non-ASCII
  UTF-16 instead of using the old ASCII-only heuristic.
  Four added cases/all **51 selected cases pass** (23 app, nine helper, two index,
  15 platform, two storage), with fmt, strict five-package all-target Clippy,
  app/helper builds and whitespace (2749). The bounded parent/owned child probe emits
  256 KiB with zero/1 KiB retained limits and still writes the exact owned completion file
  and exits seven. Only that owned fixture/process tree is used; helper commands are injected.
  No real disk, UAC, actual helper service, WSL or unrelated process mutation.
  App-side WSL mount transaction diagnostics/rollback and feature-level storage ownership
  remain next; primary Windows exit is not proof every Linux/service effect has stopped.
  Other workers and remaining Phase 3-5/final gates remain incomplete.

- App-side WSL mount transactions now have an injected read/mutation/helper boundary.
  Read probes use 30-second/16 MiB contained capture; accepted Linux writes drain bounded
  retained output without a destructive deadline. Results preserve actual access mode,
  output truncation, confirmed helper acknowledgments and separate helper-exit failures.
  Failed/unconfirmed attachment never continues merely because a disk later appears.
  Unknown mount/remount effects never trigger automatic detach or mode restoration.
  Cleanup requires our confirmed attachment, no Linux write execution and a fresh unused
  disk check. Remount inspection cannot create a directory; recovery is limited to a
  definitely not-started new-mode command, an unoccupied target and verified restored mode.
  Later read failures retain earlier possible effects instead of reporting a clean failure.
  Storage notices retain persistence errors alongside success rather than overwriting them.
  Ten new scripted cases/all **51 selected app cases pass**, with fmt, strict app all-target
  Clippy, app build and whitespace (2755). Two development cases first exposed overbroad
  uncertainty bookkeeping in the new implementation (2754), not additional legacy red evidence.
  Evidence: `refactor-storage-tasks/wsl-effects-verification.json`.
  All WSL/helper effects are injected; no host WSL, disk action, UAC, actual helper,
  unrelated process or native UI replay. Feature-owned action lifetimes, persistent unknown
  mount-state presentation/rechecking and shutdown/persistence guards remain the next item.
  Delayed device identity, other workers and remaining Phase 3-5/final gates are incomplete.

- Accepted storage actions now own one named task and immutable eject/image/helper/Linux
  intent through actual exit and result application. The Storage window can close without
  losing work; overlapping storage mutations are rejected explicitly. File operations,
  metadata edits and comparison saves cannot overlap accepted storage changes. Normal
  app close/restart blocks new requests and waits; Keep running retains the original work,
  while domain/helper/late-worker/persistence failure pauses closing.
  Global storage messages/raw threads and the now-unused helper Result-only facade are gone.
- Linux mount records distinguish unknown state from last-known read-write flags. Unknown
  effects survive persistence, including disks without serials; restored records always need
  explicit verification. Read-only Check mount never attaches, creates directories or writes.
  A check is a current-facts snapshot, not proof an earlier Linux command stopped.
  Unresolved partitions protect the whole disk against new Linux mutations; existing Linux
  records also block disk-management/eject changes until checked/unmounted. These checks use
  current model identity, not the stronger delayed physical-object guards still tracked in R4.
  Confirmed outcomes survive helper/task late failures. Save errors remain visible, gate close
  and retry saving the accepted state without repeating the action. Image success means
  dispatch only ("Mounting..."), not a claim that the image has finished mounting.
  Eight new lifecycle/state cases plus two read-only WSL cases and the strengthened inventory
  case pass; all **96 selected cases**, fmt, strict app all-target Clippy, build and whitespace
  pass (2763). Earlier test-placement/style failures are development errors, not product red
  evidence (2758/2761).
  Native passive Storage replay exits zero with unchanged owned fixture hashes (2764).
  Its only **225 changed pixels** are live C: free capacity, **198 versus 194 GB** and its
  progress fill, inclusive bbox `[1094,833,1127,871]`, max RGB delta 133 (2765).
  Every other pixel matches; no masks, recapture or raw-zero claim.
  Evidence: `refactor-storage-tasks/action-ownership-verification.json`.
  No real eject/mount/partition/SMART/UAC/helper/association action was selected. Native
  startup still requests read-only WSL discovery. Pending-action quit UI and Linux controls
  are covered by injected lifecycles/state, not privileged native interaction.
  The health/storage worker family is complete; native diagnostics/device identity, corrupt
  store recovery, other worker families and remaining Phase 3-5/final gates are incomplete.

- The native network adapter now lives in platform behind the unchanged app facade.
  Windows API allocation/string contracts have safety explanations under the platform
  undocumented-unsafe deny lint. Only existing Windows features moved across the crate
  boundary; versions and discovery/connection/credential policies are unchanged.
  Both relocated/dependent network cases, fmt, strict platform/app all-target Clippy,
  app build and whitespace pass (2768). No actual discovery, credentials, mappings,
  disconnect, native UI or host configuration was invoked for this pure extraction.
  Evidence: `refactor-network-tasks/platform-verification.json`.
  COM balancing, explicit native read diagnostics/cancellation and request ownership
  remain the next coupled item; no network family/final-system completion is claimed.

- Network read integrity is fixed before worker migration. COM initialization is balanced
  on the discovery thread, native text/buffers have unwind-safe owners, and failures no
  longer become successful empty discovery. Confirmed computers/share pages survive later
  errors or cooperative cancellation. Invalid native text/NUL computer names are explicit;
  distinct hosts with the same friendly caption are no longer merged.
  The page retains partial data with persistent diagnostics/Retry, and failed discovery
  does not start automatic retry loops. Share enumeration requests 64 KiB preferred pages;
  the resume token remains opaque, including unchanged tokens that still enumerate entries.
  Five added cases/all eight selected app/platform cases, fmt, strict platform/app
  all-target Clippy, build and whitespace pass (2772). The earlier binding-signature
  compile error (2770) is not a legacy behavioral reproduction.
  Tests use scripted pages/native owned strings and fresh COM-only threads; no actual
  network discovery/share query, credential, mapping, disconnect or native UI invocation.
  Evidence: `refactor-network-tasks/read-integrity-verification.json`.
  Native calls remain noninterruptible while executing. Adapter cancellation is present,
  but the old raw callers still pass a noncancelled flag until the next ownership item.
  Other workers and remaining Phase 3-5/final gates are incomplete.

- Shared latest-only queries now offer outcome-preserving polling: confirmed read/domain
  results and independent late failures remain available together; retired values stay
  explicitly diagnostic-only. Existing `poll` behavior/error precedence is unchanged.
  Two new cases, all fourteen Core task cases and 55 selected dependent app cases,
  fmt, strict Core/app all-target Clippy and whitespace pass (2774).
  No production caller has opted into the new seam yet; network ownership is next.
  No actual network/native UI/credential/mapping action was invoked.
  Evidence: `refactor-network-tasks/query-outcomes-verification.json`.
  Remaining worker families and Phase 3-5/final gates are incomplete.

- Network discovery/share reads now use persistent latest-only owners, including the first
  production outcome-preserving query caller. One discovery task and two actual-live share
  queries retain their slots through cancellation and actual exit; pending work is bounded
  and coalesced. A 64-entry nonblocking preview stream cannot lose terminal computer data.
  New/F5/offscreen requests reject old same-key results; both visible server pages retain
  independent requests. Refresh keeps old rows visible, and partial/late failures preserve
  diagnostics without replacing data with empty success.
  Normal close blocks read submission immediately, cancels and waits; Keep running resumes
  interrupted reads without abandoning the old slots. Closed-page loading markers cannot
  strand a later visit, including interrupted refreshes of already-cached rows.
  Six new memory/injected lifecycle cases and 44 selected app/Core/platform cases pass
  (2777); final 24 selected app cases, fmt, strict app all-target Clippy, build and whitespace
  pass after the close-submission guard (2778). Core/platform strict gates pass 2777.
  No live network discovery/share query, credential, mapping, disconnect or native network
  UI/quit replay was invoked; lifecycle cases hold actual workers through their final wakes.
  Evidence: `refactor-network-tasks/read-ownership-verification.json`.
  Executing native calls remain boundary-cancellable only. Accepted sign-in/map/disconnect,
  FTP/sharing-settings launches, other worker families and Phase 3-5/final gates remain.

- Network mutation inputs are protected before connection-worker adoption. Selected UNC
  server/share roots remain native paths/UTF-16 instead of lossy display strings; checked
  native buffers reject embedded NUL, and invalid drive letters fail before WNet dispatch.
  Missing provider-error details cannot turn a failed request into an error saying success.
  Invalid sign-in targets now have an explicit notification. Two new builder/diagnostic
  cases plus all fourteen selected app/platform network cases, fmt, strict platform/app
  all-target Clippy, build and whitespace pass (2780).
  Tests exercise the actual input builders/parsers, never live WNet calls, even for
  invalid input. No actual network/credential/mapping/disconnect/native UI operation.
  Evidence: `refactor-network-tasks/connection-input-verification.json`.
  Live protocol compatibility, delayed mapping identity and native-dialog lifetime remain
  separate platform work; accepted connection/launch ownership is next. Other Phase 3-5/
  final gates remain incomplete.

- Accepted network connection actions now use one feature-owned named task and immutable
  sign-in/map/disconnect intent, not detached threads/global replies. Completion waits
  for actual exit and retains native results alongside independent late failures.
  Missing acknowledgments explicitly warn about unknown effects and never auto-replay.
  Normal close/restart blocks new connections and waits; Keep running cannot replace
  accepted work. File operations/history/queues, Properties edits, comparison saves,
  storage changes and archive Opens serialize against accepted connections. Busy/error
  feedback is persistent, and map drafts cannot change beneath a submitted request.
  FTP Explorer and sharing-settings dispatch reuse the existing accepted launch owner;
  FTP success is announced only after the actual dispatch returns.
  Six new connection cases plus one launch case and all 126 selected cases pass
  (106 app, fourteen Core, six platform; 2783). Formatting, strict platform/app
  all-target Clippy, app build and whitespace pass (2783-2784).
  All connection/launch effects are injected: no actual discovery, shares, credentials,
  mapping, disconnection, Explorer/control/UAC launch or native pending-request quit UI.
  The parent token is a borrowed HWND identity, not a native-window lease; normal-close
  retention is enforced, while native-dialog compatibility and delayed/forced mapping
  identity remain separate Phase 4 work. No network screenshot/pixel claim is made.
  Evidence: `refactor-network-tasks/connection-ownership-verification.json`.
  Network worker ownership is complete. Other worker families, App/persistence/platform/
  provider work and the Phase 3-5/final workspace/system gates remain incomplete.

- Plugin command arguments are lossless before worker migration. Two pure actual-command
  red cases reproduced a substituted non-Unicode PowerShell script path and recursive
  expansion of literal `{dir}`/`{name}` filename text (2787).
  Argument plans now retain native OS strings, including selected names, script/plugin
  directories and embedded template fragments. Expansion visits the template once, never
  treating inserted path text as new tokens. Existing ordinary Unicode, quoting, multi-item
  and per-item behavior remains covered. Both new cases and all thirteen selected cases
  pass (eleven plugin library/two app); fmt, strict plugin/app all-target Clippy, app build
  and whitespace pass (2788). No process/script or native UI was launched; command builders
  only, with no fixture mutation.
  Evidence: `refactor-plugin-tasks/native-arguments-verification.json`.
  This protects prepared arguments, not delayed filesystem-object identity or the behavior
  of external shells/programs. Column/action worker ownership and the remaining Phase 3-5/
  final gates are incomplete.

- Plugin columns now have one actual-live named batch worker, a sixteen-result FIFO,
  newest-first bounded pending requests and native-path/ticket identities. Clear, plugin
  changes, offscreen rows, F5/listing generations and operation scopes reject old output
  without releasing an executing worker's slot. Confirmed cells survive later worker/wake
  failures; missing cells become explicit retryable errors, not infinite pending markers
  or empty-success values. Normal close blocks/cancels/waits and Keep running safely
  requests visible cells again. The renderer no longer locks or spawns column workers.
  Existing 50,000-entry/2,000-queued limits remain; retained result/error strings also
  have a 64 MiB cache budget (not a total-process memory limit). Native snapshot opening
  and a shared already-open prefix reader serve column/preview file input; Wasm fuel,
  input and memory limits remain unchanged. Errors have a warning cell/tooltip and notice.
  Six new cases plus all nineteen selected app/thirteen library cases pass (2790).
  Strict plugin/app all-target Clippy and fmt pass after replacing the deprecated UI
  identity method (2791); app build/whitespace pass (2793). The existing scan fixture
  now exclusively creates its timestamped root instead of pre-deleting a PID-only path;
  that case and final strict gates pass (2798).
  Native before/after explicitly exit zero with unchanged owned image bytes, selected
  192 B PNG and the correct `64 x 32` Dimensions value (2792/2794). An initial helper
  invocation used its tolerance defaults; the strict comparison (2796) finds exactly four
  one-unit RGB differences in the native PNG file icon, bbox `[410,372,423,389]`.
  Alpha and every other pixel match (2797); no masks, recapture or raw-zero claim.
  Evidence: `refactor-plugin-tasks/column-ownership-verification.json`.
  Only isolated file reads/sandboxed Wasm were exercised; no user scripts, associations,
  credentials, mounts, disk mutations or UAC. Ordinary startup may request read-only WSL
  distribution discovery. Pending-read quit/error tooltips are headless-covered, not
  claimed native UI coverage. The owned `columns-fixture` is retained in session artifacts
  for final regression. Accepted plugin actions and remaining Phase 3-5/final work remain.

- Accepted plugin actions now retain one named task and immutable native selection,
  action/configuration and folder intent through actual exit. Argument planning runs off
  the UI thread; captured execution keeps its existing five-minute/8 MiB stdout policy.
  Normal close/restart blocks new actions and waits without cancelling accepted scripts;
  Keep running cannot replace the original work. File jobs/history/queues, Properties,
  comparison saves, storage/network requests, archive Opens and sample installation
  serialize against owned execution/dispatch. Windowed programs remain independent:
  successful dispatch no longer claims their execution finished or output was captured.
  Domain results and independent late failures are retained together. Confirmed clipboard/
  notification output cannot overwrite a late error. Missing or failed reports explicitly
  warn about possible partial external effects and never automatically replay the action.
  Known folder/selection scopes refresh panes, related caches and folder sizes after
  requested success or uncertain failure. Busy/error state persists in Plugin Settings,
  and failure pauses normal closing.
  Six injected lifecycle cases cover frozen native command arguments, changed drafts,
  actual-exit close/Keep running, domain/late failures, spawn failure, lost partial-effect
  acknowledgment and windowed dispatch. All 111 selected app plus thirteen library cases
  pass (124 distinct; 2802/2805); after the final installation-admission guard the fourteen
  plugin cases, strict app all-target Clippy, formatting, build and whitespace pass (2806).
  Strict plugin-library all-target Clippy also passed (2802). The first test compile used
  a non-exported helper (2801); the corrected cases build actual exported Commands, not
  behavioral red evidence.
  The final isolated native replay explicitly exits zero, preserves the owned PNG/hash/
  192 B/64 x 32 result, and matches the pre-action-owner scene with **zero raw changed
  pixels**, channel/changed-pixel tolerance zero, no masks or recapture-to-match (2806).
  An earlier replay (2803) preceded the final refresh/admission/close-wording edits.
  Evidence: `refactor-plugin-tasks/action-ownership-verification.json`.
  Execution is injected; no actual plugin script, association/clipboard/UAC/mount or shared
  account change is exercised. Dependent tests mutate only their owned files/attributes;
  ordinary native startup can request read-only WSL discovery. Close/Keep running
  ownership and persistent errors have injected model tests; pending-action quit and
  Settings error UI were not exercised through native interactions.
  Batch failure does not provide per-run stdout/effect receipts or transactional rollback;
  arbitrary scripts/programs are trusted external code, and captured paths are not object
  leases. Synchronous plugin scanning/sample installation and registry diagnostics are
  separately tracked. Column/action ownership and global App message removal are complete;
  other Phase 3-5 work and final workspace/system/regression gates remain incomplete.

- Sample installation now preserves existing plugin namespaces before catalog ownership
  migration. Three owned red cases reproduced overwritten customized scripts, writes
  through an existing junction and a file-name collision aborting the remaining install
  (2808). New packages use atomic create-only directories and creator-relative files;
  final identities are checked before reporting them installed. Cleanup removes only
  actual owned unfinished objects, never foreign replacements/nonempty directories.
  Existing folders/files/junctions are reported as preserved, with no writes or automatic
  enabling. Known completed packages and cleanup errors survive later write failure.
  Newly installed packages alone are enabled, including confirmed prefixes on failure.
  This intentionally replaces the old destructive overwrite/re-enable behavior;
  the button tooltip and `PLUGINS.md` explain the safer policy.
  Six new cases and all twenty focused app cases pass; fmt, strict app all-target Clippy,
  app build and whitespace pass (2811). The first implementation treated native reparse
  error 4395 as an ordinary failure; native no-follow inspection after failed create now
  identifies a preserved existing entry (2809). A parent-rename injection failed with
  access denied before its intended race (2810); the corrected real created-file
  replacement verifies guarded cleanup and explicit nonempty-directory diagnostics.
  The isolated native Settings button is exercised with a preceding pointer move and
  persisted-data assertions (2812/2814). Both processes explicitly exit zero; all four
  missing samples/seven files match bundled SHA-256 values, while the existing custom
  manifest/script hashes remain unchanged and its id stays disabled. The owned PNG
  hash also survives. No actual plugin script/association/UAC/mount was invoked;
  native startup can still request read-only WSL discovery.
  Evidence: `refactor-plugin-tasks/sample-safety-verification.json`.
  This is a functional safety fix, not a pure move or transactional installer. New
  output uses the safe creator's ordinary-parent contract; unreadable/unsupported
  creation is explicit. Synchronous discovery/installation, registry diagnostics and
  other Phase 3-5/final workspace/system gates remain incomplete.

- Enabled plugin state now belongs to its feature owner. Immutable snapshots flow
  explicitly through columns, menus, toolbars, palette, key dispatch, shortcut checks,
  Details and Quick Look requests. The process-global `OnceLock<RwLock<...>>` registry
  and its silent poison/default/ignored-publication paths are removed rather than
  replaced with another mutable global. Accepted reads/columns retain their captured
  modules; existing preview caching/refresh policies are unchanged in this extraction.
  File-list menus reuse the existing frame environment/outcome instead of adding
  another independent parameter list. No dependency or native API change.
  Two new regressions verify independent owners/captured menu/shortcut sets and actual
  sandboxed hex versus builtin text previews of the same owned file. All 44 distinct
  selected app cases pass (37 plus eight, one overlapping; 2817/2818), with fmt,
  strict app all-target Clippy, build and whitespace (2818).
  Native columns explicitly exit zero with PNG/hash/192 B/64 x 32 unchanged and
  zero raw changed pixels at zero channel/percentage tolerance, no masks (2819).
  Evidence: `refactor-plugin-tasks/snapshot-verification.json`.
  No actual scripts/associations/admin/mount mutations; startup may list WSL.
  Scanning/installation remain synchronous. Async initial discovery will require
  plugin-revision-aware preview freshness as a separate functional prerequisite;
  discovery diagnostics/ownership and other Phase 3-5/final gates remain incomplete.

- Plugin-revision preview freshness is fixed before asynchronous catalog loading.
  Two actual red cases reproduced an accepted builtin preview and a queued same-path
  read surviving a newly enabled module (2822). Details now includes the immutable
  enabled revision in its refresh decision; obsolete output cannot populate the new
  view, and its independent late failure remains explicit. Open Quick Look reloads
  its original path with current plugin/theme input and clears presentation caches;
  closed windows stay closed. Shared empty revisions and unchanged published sets
  retain ordinary cache reuse, without per-frame retries.
  Three added cases and all forty selected app cases, formatting, strict app all-target
  Clippy, build and whitespace pass (2824). The Quick Look fixture initially assumed
  the bundled hex manifest handled `.wasm` (2823); it does not, so the test now opts
  that read-only fixture into the in-memory manifest explicitly. This was corrected
  setup, not another production bug. Owned input bytes and bundled asset bytes survive.
  Evidence: `refactor-plugin-tasks/preview-revision-verification.json`.
  This item is verified through actual filesystem/sandboxed-Wasm/state lifecycles;
  no new native-window replay or user-script/association/admin/mount action is claimed.
  Discovery/installer ownership and diagnostics are next; remaining Phase 3-5/final
  workspace/system gates are still incomplete.

- Plugin discovery/input integrity is complete before asynchronous ownership. The actual
  app red case (2826) silently disabled the previous catalog when the root was a file;
  root/read/partial/cancelled failures now remain explicit, with previous usable data
  retained. A first partial scan can expose readable rows with its persistent warning.
  Reload/install notices no longer overwrite discovery failure with successful counts.
  Individual invalid plugins remain broken rows, and a missing root remains normal empty.
  The new oversized-valid-manifest policy case was red at 2827.
  Discovery now bounds entries/candidates/diagnostics and uses cancellable, chunked
  per-file/catalog-budget reads before parsing/compilation. Native-aware snapshot opens
  are shared with Ops without changing its guarded read/save behavior. Per-file Windows
  sharing and native dot/space-name/alias behavior have actual owned-file coverage.
  Nine added cases and all **104 selected cases pass** (20 plugin library, 63 app,
  four Ops and 17 platform; 2830/2831), with formatting, strict four-package all-target
  Clippy, app build and whitespace. The single new plugin-to-platform lockfile edge
  changes no versions. Isolated plugin compilation exposed a missing platform-owned
  Windows Registry binding feature (2828); the manifest now declares it explicitly
  instead of relying on app feature unification. That compile failure is not behavioral
  red evidence.
  Evidence: `refactor-plugin-tasks/scan-integrity-verification.json`.
  Tests use exclusive temporary files and read-only bundled Wasm, not user scripts,
  associations/UAC/real WSL/disk mutations. No new native-window replay is claimed.
  Limits include bounded probe reads and do not promise total compiled-memory bounds,
  atomic multi-file snapshots or interruption inside native/compilation calls.
  Discovery/installation are still synchronous; actual-exit query/accepted-management
  ownership is next. Other Phase 3-5/final workspace/system gates remain incomplete.

- Plugin discovery/management ownership is complete. One actual-live latest query
  performs bounded scanning/Wasm compilation off rendering, coalesces replacements
  and preserves current/retired domain and late failures. Normal close cancels/waits;
  Keep running resumes only the latest captured input. Enabled snapshot publication
  remains on the feature boundary, with the prepared preview-revision refresh policy.
  One accepted management task owns immutable sample/folder requests through actual
  exit. A bounded per-package receipt FIFO preserves confirmed installation prefixes
  after later panic; terminal partial reports and independent late failures also survive.
  Existing custom entries/settings remain unchanged. Other mutations/plugin actions
  serialize, late submissions are rejected, accepted work is not cancelled/replayed,
  failure pauses close, and related panes/caches refresh. Folder location/creation
  failures are explicit; successful navigation retains its captured pane.
  Eight added cases and all **157 selected app cases pass** (2834), with formatting,
  strict app all-target Clippy, app build and whitespace. The initial focused 31 cases
  passed at 2833; its unused re-export warning was removed before the final strict gate.
  Native columns exit zero, retain PNG/hash/192 B/64 x 32 and match the accepted snapshot
  scene with **zero / 2,052,000 raw changed pixels**, zero tolerances/no masks (2835).
  Three further native Settings replays explicitly exit zero (2837): installation
  preserves both custom hashes/disabled id and verifies all four new ids/seven bundled
  files; Open folder actually creates/navigates to the owned directory and persists
  its tab; an invalid-directory sentinel remains unchanged with the diagnostic visible.
  All use the same final executable; actions settle the pointer before clicks.
  Evidence: `refactor-plugin-tasks/discovery-ownership-verification.json`.
  No plugin scripts/associations/admin/mount mutations were selected; ordinary startup
  can request read-only WSL discovery. Pending-management native quit UI is not claimed;
  actual close/Keep running/callback failure contracts are exercised headlessly.
  External windowed programs remain independent; paths are not object leases and
  package installation is not transactional/power-loss durable. The entire plugin
  worker family is complete. Cloud/tools/update/terminal workers and the remaining
  App/persistence/platform/provider/docs/final workspace/system gates are still open.

- Component-check integrity is complete before installer/worker migration. Three injected
  behavioral reds reproduced failed checks appearing successful, malformed bundled responses
  appearing current and a system-rclone update being offered to the bundled copy (tools
  execution 2829). Checks now retain readable offers alongside explicit source errors and
  per-component freshness. Failed sources preserve previous offers as unverified, not current;
  changed selected paths invalidate related offers. Bundled checks use the actually selected
  bundled executable, never the unrelated system package. Missing version facts from command
  failures remain explicit; WSL version reads now use cancellable 30-second/16 MiB raw capture.
  Nine added cases and all **33 selected app tool/WSL cases pass**, with formatting, strict
  app all-target Clippy, app build and whitespace checks (tools execution 2830).
  WinGet's exact no-matches listing status is recognized; other exit failures retain native
  diagnostics. Its upstream listing can downgrade source failures to warnings, so Settings
  exposes bounded source output and says "reported", not a guarantee of "up to date".
  Evidence: session `refactor-tools-tasks/read-integrity-verification.json`, including the
  upstream source commit. All new command outcomes are injected; no host installation,
  update, registry/UAC/WSL command or new native-window replay was performed.
  Shared tools ownership is deliberately next, before cloud so cloud can reuse one installer.
  Existing accepted-install destructive timeouts, unchecked elevation/native facts and raw
  tool workers are not claimed fixed by this read-integrity item. Other Phase 3-5/final
  workspace/system gates remain incomplete.

- Accepted process-tree completion is fixed before component installers adopt the shared
  mutation capture. An actual bounded owned-parent/child red probe reproduced the delegated
  child being killed when its primary exited (tools execution 2833). Accepted capture now waits
  until the private job has no active Windows processes, then finishes draining output before
  cleanup; late child output is retained. Read-only commands keep their existing timeout,
  cancellation, output-limit and descendant-stop policy.
  One new behavioral regression plus two child entrypoints, all **55 selected cases** (13
  platform process, nine helper, 33 app tools/WSL), formatting, strict three-package all-target
  Clippy, app/helper builds and whitespace checks pass (tools 2834/2835).
  Evidence: `refactor-tools-tasks/mutation-descendants-verification.json`.
  The child writes only an exclusive fixture, and cleanup targets its exact named files/root.
  No host installer, actual helper/UAC, WSL/Linux/disk operation or native app window was used.
  This proves contained Windows-process lifetime, not Linux/service/broker lifetime outside
  that job. Fatal native capture failures still report unconfirmed effects; accepted commands
  intentionally have no destructive automatic timeout. Component native facts/elevation and
  accepted installers, then worker ownership/cloud reuse, remain next. Other Phase 3-5/final
  workspace/system gates are still incomplete.

- Component installation/native-fact safety is complete before worker ownership. Accepted
  WinGet/bundled-rclone installers now use retained-output-bounded mutation capture instead
  of destructive read timeouts. Failures retain partial/unconfirmed effects; truncation and
  successful stderr remain explicit, and the read-only empty-list status is never installation
  success. WSL/registry elevation preserves visible windows while owning/checking its returned
  process and exit code. Messages promise installer completion, not component readiness.
  Long-path registry failures are unknown, not disabled; startup/Settings retain diagnostics
  and correctly describe compatible-program/filesystem limits.
  The existing version reader's actual red case dropped the fourth field (tools 2837).
  Extracted native API prototypes also exposed compatibility-adjusted version facts and
  literal-native-path failures (2838/2840); those prototypes were discarded, not shipped.
  A safe bounded PE resource reader now uses the selected opened native file, preserves all
  four on-disk fields and never loads an image or searches an alternate DLL name.
  Ten new cases and all **65 selected cases pass** (19 platform facts/process, nine helper,
  37 app tools/WSL), with formatting, strict three-package all-target Clippy, app/helper builds
  and whitespace checks (tools 2842). An intermediate binding compile error (2839) and the
  corrected array-chunk Clippy findings (2841) are not behavioral reds.
  Evidence: `refactor-tools-tasks/install-integrity-verification.json`. Version checks read
  system CMD and exclusive native-name/extensionless copies; process tests use owned children.
  No host installation/update, registry write/UAC, actual helper, WSL/Linux/disk operation or
  new native-window replay was performed. Captured Windows descendants are retained, but
  external services/brokers/Linux work are not thereby proven finished; visible elevation
  owns the returned process, not an arbitrary external process tree.
  Component worker ownership/cloud reuse is next. Remaining Phase 3-5/final workspace/system
  regression gates are still incomplete.

- Shared component management ownership is complete. A renderer-independent snapshot and
  one latest-only read owner replace raw threads/shared result locks. Replacements coalesce,
  obsolete data cannot apply, command reads receive cancellation and retired/late failures
  remain explicit. Settings emits typed actions and performs no registry reads/shared locking.
  Accepted immutable install/update/long-path requests wait for old reads to actually exit,
  then use one named owner with a bounded per-component FIFO. Confirmed prefixes, native
  warnings and failed checks survive later panic; missing acknowledgments invalidate freshness
  and never trigger automatic replay. Confirmed installers invalidate offers rather than guess
  equivalence between package versions and four-field file versions. An unopened Components
  page no longer leaves Update Everything without an installed-component snapshot.
  File operations/history/queues, saves, Properties, storage/network/plugin work and archive
  Opens serialize with component installation. Normal close/restart waits for accepted work
  and actual read exit; Keep running retains original work and safely resumes interrupted
  reads. Failures pause closing. The last installation result remains separately visible even
  if automatic rediscovery subsequently fails.
  Twelve new cases/all **132 selected app cases pass** (2850); the final strengthened receipt/
  rediscovery case and all 27 component cases, fmt, strict app all-target Clippy, build and
  whitespace checks pass (2853). Initial parsing/needless-borrow errors (2847/2849) were
  corrected, not behavioral red evidence. Native before/final processes explicitly exit zero,
  preserve both fixture hashes and match with **zero raw changed pixels**, zero tolerances/
  no masks (2846/2853). The intermediate scene also matched exactly (2850/2851).
  Evidence: `refactor-tools-tasks/ownership-verification.json`. All mutation tests are
  injected; no host installation/update, registry write/UAC, credential/account/mount change
  or pending-installer native quit UI is claimed. Native passive startup/component discovery
  can request read-only WSL list/version commands. Native calls are boundary-cancellable only;
  external services/brokers/Linux lifetimes and delayed executable identity remain outside
  this owner. Cloud's duplicate installer is still legacy and must next adopt this owner,
  together with cloud outcome integrity/worker lifetimes. Updater/terminal/App/persistence/
  platform/provider/docs and final workspace/system regression remain incomplete.

- Cloud encryption-key integrity is complete before accepted configuration/task migration.
  Safe platform adapters distinguish a genuinely missing credential from access/session/native
  failures, validate native blobs/targets and own credential allocations. Secure RNG failures
  propagate instead of generating clock-derived keys or IDs. Checked, owned current-user token/
  SID lookup also replaces the old Recycle Bin helper without suppressing its native error.
  Existing 64-hex-character application keys and the ordinary credential target are retained.
  Invalid/empty credentials never become permission to replace a key. Missing keys beside
  nonempty plain/encrypted configurations now stop explicitly without moving either the
  configuration or an existing `.unreadable` recovery copy.
  A per-user native mutex serializes cooperating-process key initialization through encryption;
  timeout happens before credential/config changes, not by terminating another process. Header
  inspection holds a read snapshot and reads only the marker; new files use create-new, so
  competing files cannot be truncated. A late credential-write error retains its uncertainty,
  and an explicit later attempt rereads any stored key instead of regenerating it.
  Native Unicode configuration names retain their extended-path argument; unsupported invalid
  UTF-16/NUL and ambiguous drive-relative backend paths fail before credential access.
  Native override-target construction no longer falls back to another namespace on invalid
  UTF-16. The internal password helper disables CMD AutoRun; actual encryption is unexercised.
  Thirteen added cases include one supervised child entrypoint. **42 selected cases pass /
  three ignored** (38 app, four platform; execution 2857), with formatting, strict two-package
  all-target Clippy and the app build. After strengthening backend-path/alias handling, all
  fourteen cloud cases, formatting, strict app all-target Clippy/build/whitespace pass (2859).
  Execution 2856's missing adjacent safety comment was corrected; it is not behavioral red
  evidence. Tests use injected key stores/failures, owned byte-asserted files, a read-only
  current-process token query and an isolated named-mutex child. They never read/write real
  Credential Manager records or invoke rclone, remote accounts, mounts, installation or UAC.
  No new native UI/system-regression claim; full workspace/final gates remain pending.
  Evidence: session `refactor-cloud-tasks/key-integrity-verification.json`.
  This does not claim race-free external config writers or crash/power-loss recovery.
  Accepted encryption/create/update/delete still need mutation capture and explicit effects;
  legacy verification rollback/removal ordering, worker/process ownership and shared component
  reuse are the next cloud items. The remaining Phase 3-5 work is not complete.

- Contained running-process ownership is complete as a platform prerequisite. Shared suspended
  startup/checked job assignment and available-byte pipe reads now serve capture and the new
  worker-owned `RunningProcess`. Each poll retains bounded newest-output tails and drains at
  most 16 KiB per stream; no log/watch reader threads or UI-thread waits are introduced.
  The original-handle regression failed in the first prototype (2861): empty job accounting
  did not mean every retained process handle was signaled. This corrects the earlier
  process-tree completion claim; a counter alone is not an actual-exit acknowledgment.
  A private completion port is associated before assignment. Live reported members are
  verified against the retained job and held through native handle signaling; completed
  observations are checked against the job's cumulative process count. Windows notifications
  are best effort, so lost/invalid/unverifiable observations or exhausted tracking budgets
  report unconfirmed completion rather than success. Explicit stop targets only the retained
  private job, never a PID; Drop performs emergency cleanup and logs failures. Setup errors
  and panics also retain/stop the original suspended process before entry.
  Seven added cases include one child entrypoint. Original parent/descendant handles are
  asserted immediately after explicit stop (before Drop), emergency Drop and natural exit.
  Missing-notification injection cannot acknowledge an empty job; bounded 0/1 KiB tails,
  excess output, delegated completion and already-exited setup cleanup are covered.
  All **94 selected cases pass** (64 app, 21 platform, nine helper), formatting, strict
  three-package all-target Clippy, app/helper builds and whitespace checks pass (2868).
  Execution 2862 was corrected binding/import compilation, not behavioral red evidence.
  The 2864 missing-notification fixture initially assumed CMD waited for its final child;
  its bounded counter-settle step was corrected (2867), without weakening the assertion.
  No host installation/update/UAC, credentials/accounts/mounts, WSL/Linux/disk operation,
  real Recycle Bin, unrelated process termination or native UI replay was exercised.
  Evidence: session `refactor-cloud-tasks/process-lifetime-verification.json`.
  This is not a security sandbox, external-assigner/service/broker/Linux lifetime guarantee,
  crash recovery or an application flush acknowledgment. Cloud adoption, queued-upload
  protection, metadata/effects and shared installer reuse remain open, along with other
  Phase 3-5 items and the final full workspace/system/regression gate.

- Configuration-directory native naming is fixed before cloud metadata-read migration.
  Two owned red cases reproduced reading the trimmed directory alias and actually overwriting
  that alias's different JSON bytes (2870). Shared `AppDirs` reads and atomic temp/rename writes
  now use the existing native path preparer without changing discovery/portable/cache policy,
  JSON formats or serialization. Both dot/space parents preserve their own contents and leave
  the ordinary sibling untouched. The two new cases/all **31 selected cases pass**, formatting,
  strict app all-target Clippy, build and whitespace pass (2871).
  Evidence: session `refactor-cloud-tasks/config-path-verification.json`.
  Only exact owned temporary files/directories were created/cleaned; no live settings,
  credentials/accounts/mounts/UAC/WSL/disk/Bin/native UI were used. This does not fix the legacy
  fixed temp-name collision, corruption recovery, revision tracking, missing-folder save policy
  or arbitrary external writers. Those remain the separate JSON-store/persistence work.
  Explicit cloud metadata input/Retry protection is next; other Phase 3-5/final gates remain.

- Cloud metadata input protection is complete. A shared bounded native snapshot reader now
  distinguishes missing files from I/O/JSON errors without echoing invalid field values.
  The cloud document keeps legacy version compatibility, rejects future versions, missing
  connection arrays, duplicate/invalid remote IDs and invalid display/drive fields, and
  preserves existing input/recovery bytes. Missing configuration roots and serialization
  failures are explicit rather than successful empty saves.
  Startup mounts and configuration actions are blocked after failed loading. The sidebar
  retains its diagnostic and explicit read-only Retry; a failed Retry remains blocked,
  successful Retry does not connect, and rereading loaded state cannot discard live edits.
  Five new cases and all **35 selected app cases** pass, with formatting, strict app
  all-target Clippy, app build and whitespace checks (2873).
  Two isolated native replays explicitly exit zero: the actual Add Cloud command stays
  blocked with the bad JSON unchanged, and an actual Retry click loads an explicitly repaired
  empty document without rewriting it or creating backend configuration. The error/Retry
  and recovered Add row/success notice are visually verified; both fixture hashes survive.
  The initial Ctrl+P replay opened Go to folder, not the command palette, so it was rejected
  and is not action coverage. Evidence: `refactor-cloud-tasks/metadata-input-verification.json`.
  No actual credentials/rclone/account/mount/installation/UAC/disk/Bin mutation was selected;
  passive native startup can request read-only WSL listing. This is input protection, not
  revisioned persistence, corrupt-file recovery, metadata receipts or cloud task ownership.
  Those and the remaining Phase 3-5/final workspace/system gates are still incomplete.

- Creator-bound file publication is complete as the configuration-writer prerequisite.
  The existing counted native handle-rename primitive is shared by guarded moves and
  created regular files; staging-path replacement cannot substitute foreign bytes.
  No-replace remains the default policy supplied by callers; replacement is explicit and
  unconditional, not a destination compare-and-swap. Native filenames/NUL validation,
  actual creator identity and delete-sharing failures remain explicit.
  The credential lock now reuses a safe named-mutex owner with unchanged credential
  naming, timeout/contention policy and same-thread release. New configuration writers can
  reuse it without depending on Credential Manager.
  Three new publication cases and all **103 selected cases pass / three ignored**
  (65 app, nine Ops, 29 platform), with formatting, strict selected-package all-target
  Clippy, app build and whitespace checks (`config-publication-gate`).
  Owned files/native objects and the existing owned lock child are the only effects.
  No live credentials/accounts/mounts/Bin/UAC/installer/disk/WSL/native app UI was selected.
  Evidence: `refactor-cloud-tasks/config-publication-verification.json`.
  This adds reusable primitives, not a migrated JSON writer or a power-loss/external-writer
  guarantee. Protected metadata/store adoption, cloud effects and other Phase 3-5/final
  workspace/system gates remain open.

- Loaded cloud metadata-save protection is complete. The reusable typed `JsonStore` keeps
  checked dirty/saved revisions and the loaded content signature, with bounded JSON
  encoding/reading. Unique create-only staging is flushed and published by its actual creator;
  fixed legacy `.tmp` entries and native display aliases are not adopted or overwritten.
  Cooperating JsonStore writers serialize by current-user/actual-parent identity, not
  pathname text, without UI-thread lock waits. Changed/corrupt/deleted input is retained.
  Native readback must confirm published bytes; an uncertain successful publication can be
  acknowledged on Retry without replacing its file object again.
  Cloud state retains the original loaded store instead of rediscovering a fresh baseline.
  Save errors keep live rows, remain visible with metadata-only Retry, block further
  configuration/connect work and gate normal close/restart. Failed saves no longer proceed
  into the automatic disconnect/reconnect path. Existing mounted-drive Open/Disconnect
  remain available. No backend action is replayed by persistence retry.
  Six new cases and all **52 selected app cases** pass, with formatting, strict app
  all-target Clippy, app build and whitespace (`cloud-metadata-persistence-verified`).
  Cases assert actual old/new/native bytes, lock contention/delete sharing, retained edits,
  bounded writes and actual-file identity across unconfirmed readback/retry.
  Final isolated native blocked-command and repaired-file Retry replays both explicitly
  exit zero, preserve fixture hashes/input bytes and create no backend configuration;
  persistent error/Retry and recovered Add/manual-connect notice are visually verified.
  The new save-error/quit behavior is covered headlessly, not by a native pending-save UI.
  Initial test-only cloned-slice Clippy findings were corrected; they are not behavioral reds.
  Evidence: `refactor-cloud-tasks/metadata-persistence-verification.json`.
  The writer requires the existing creator adapter's ordinary final-parent/native identity
  support. Cooperative locking/optimistic checks are not arbitrary external-writer or
  directory-replacement CAS, nor a power-loss durability guarantee. Cloud JSON remains v1.
  Conflicts conservatively keep close blocked until safe persistence; explicit recovery/export
  and durable accepted-backend intent/receipts are separately tracked and not complete.
  Other stores still use their legacy persistence. Cloud effects/flush/task ownership and
  the remaining Phase 3-5/final workspace/system gates also remain unfinished.

- Cloud diagnostic UTF-8 safety is fixed separately before configuration-effect migration.
  The actual red case panicked when byte 20 fell inside an emoji after a date-shaped prefix.
  Timestamp removal now requires the complete ASCII timestamp shape at a character boundary;
  malformed prefixes and non-ASCII diagnostics stay intact. One new case/all 22 selected
  cloud cases, fmt, strict app all-target Clippy, build and whitespace pass
  (`cloud-diagnostics-gate`; red `cloud-diagnostics-red`). No backend/credentials/mount/
  native-window action. Evidence: `refactor-cloud-tasks/diagnostics-verification.json`.
  Cloud metadata recovery/receipts, effect/worker/flush ownership and the remaining
  Phase 3-5/final workspace/system gates are still unfinished.

- Cloud configuration reply validation is complete before accepted-effect migration.
  The existing continuation loop was isolated without changing it; its injected production
  seam reproduced missing-output false success (`cloud-protocol-red`).
  Typed object-only responses now require explicit terminal state or a valid question;
  malformed/missing/duplicate fields, array-shaped objects, contradictory terminal questions
  and required unanswered prompts fail explicitly without another command. Existing default/
  first-example and refresh-token policy remain. Twelve continuations can finish at their
  terminal reply; a thirteenth question cannot issue another mutation.
  Four new protocol cases plus the separated existing question case/all **27 selected cloud
  cases** pass (`cloud-protocol-gate`). Import placement triggered a test-module Clippy finding,
  corrected before final fmt/strict app all-target Clippy/build/whitespace passed
  (`cloud-protocol-final`); it is not behavioral-red evidence.
  Upstream wire semantics were checked at rclone `3e3c647` in `cmd/config/config.go`,
  `fs/backend_config.go` and `fs/registry.go`. Injected replies only; no real backend,
  credentials, sign-in or mount action/native UI. Evidence:
  `refactor-cloud-tasks/protocol-verification.json`.
  This validates protocol completion, not durable backend saving: accepted mutation capture,
  preflight/readback, known/unconfirmed receipts, metadata recovery and remaining cloud/
  Phase 3-5/final workspace/system gates are still unfinished.

- Protected pending-configuration export is complete as a recovery prerequisite, not full
  conflict reconciliation. A bounded versioned `<name>.recovery.json` retains the typed
  pending document, lossless original path and loaded content signature. Shared creator-bound
  staging/flush/no-replace publication preserves the primary and any different existing
  recovery file. Readback is required; retry acknowledges identical bytes without replacing
  their actual file object. Invalid/unreadable/future recovery blocks ordinary primary saves.
  Export does not clear the primary dirty revision or unblock live normal close: accepted
  cloud backend work/unknown effects are not yet fully owned/reconciled, so allowing that
  would bypass an existing safety boundary. This was corrected during review before commit.
  Cloud exposes explicit Preserve snapshot/Show recovery folder actions and a persistent
  paused state. Startup/action admission rejects recovery even for an automount-marked row.
  Valid pending rows remain visible; corrupt primary input still produces its retained-input
  load error rather than adopting defaults. Public-field validation rejects secret/unsupported
  metadata keys without echoing their values; UI-written v0/v1 connections stay compatible.
  Seven new cases/all **65 selected app cases** pass, with fmt, strict app all-target Clippy,
  build and whitespace (`cloud-recovery-export-final`). Cases cover both actual conflicting
  byte versions, existing-copy collisions, readback failure/identity-preserving retry, changed
  edits, native UTF-16/source paths/display aliases, restart admission and secret rejection.
  Final isolated recovery startup and actual Show recovery folder replays explicitly exit
  zero; both metadata hashes and fixture digests survive, no backend config is created, and
  persisted active-tab identity proves navigation to the owned configuration folder.
  Images are visually verified (`cloud-recovery-export-verified-native`); no pixel-equivalence
  claim. Native backends are deliberately disabled; startup rejection is covered headlessly.
  The Preserve button/save-error/quit routes are headless coverage, not native click claims.
  Evidence: `refactor-cloud-tasks/recovery-export-verification.json`.
  Recovery writes remain cooperative/optimistic, not arbitrary namespace CAS or power-loss
  guarantees. A different existing snapshot requires explicit resolution and is never replaced.
  Full reconciliation, durable accepted/known/unconfirmed backend receipts, accepted command/
  task/mount/flush ownership, other-store migration and the remaining Phase 3-5/final gates
  are still unfinished.

- Accepted cloud encryption/create/update/continuation commands now use contained mutation
  capture rather than destructive read-only time/output limits. Retained output is bounded
  while excess is drained through actual contained Windows-process exit; truncation, nonzero
  partial effects and missing acknowledgment fail explicitly without promising an unchanged
  configuration. A start failure describes only that command, not prior configuration steps.
  Existing read-only deadline/cancellation/output behavior is extracted unchanged.
  Three added behavior cases plus their owned-child entrypoint/all **34 selected cloud cases**
  pass, with fmt, strict app all-target Clippy/build/whitespace (`cloud-config-mutation-gate`).
  Owned child completion bytes prove excess output does not kill accepted work; exit seven,
  retained diagnostics and successful exit are checked. No actual rclone/credential/account/
  installer/mount/WSL/native app window was used. Evidence:
  `refactor-cloud-tasks/config-mutation-verification.json`.
  This is the encryption/create/update slice of mutation adoption. Legacy explicit/rollback
  deletion, task/close ownership and durable preflight/readback/receipts are still unfinished;
  deletion must not be changed into another discarded mutating result. No protocol/native-exit
  result alone is claimed to prove durable configuration. Other Phase 3-5/final gates remain.

- Accepted cloud configuration now records versioned nonsecret intent before effects and
  retains monotonic Saved/Deleted/Unchanged/Unconfirmed receipts, including restart,
  publication failures and recovery export. Old strict readers reject version 2 instead
  of ignoring intent and reconnecting obsolete metadata. The last settled receipt remains.
  One named feature-owned task retains immutable save/delete intent, bounded FIFO progress/
  receipt events, domain and late errors through actual exit. Normal close waits, blocks
  new requests and does not cancel started writes; explicit cancellation affects remaining
  reads. Metadata-only Retry never replays backend commands.
  Fresh strict `config dump`/provider preflight rejects collisions and changed backend
  settings/types. Provider-declared passwords are pre-obscured explicitly; API secrets are
  not double-obscured. Fresh independent readback must confirm requested settings and
  preserve other remotes/untouched fields. Deletion requires confirmed absence. Saved
  configuration survives failed connection checks; automatic rollback deletion is removed.
  Exit-zero diagnostics, continuation warnings and invalid directory-listing responses
  remain explicit. Command-local rclone overrides cannot mask config-file readback.
  Mount preparation and configuration use the same cooperating writer lease. Configuration
  pause permanently retires old preparation tokens, checks actual retained mounts after
  acquiring the lease, and does not stop connected drives automatically. A mount remains
  owned until its original process exits; failed exit checks retain it and block edits.
  This is not completion of raw mount-worker/process-tree ownership or upload flushing.
  Directly dependent file/history/queue, Properties, save, storage/network, plugin, archive
  Open and component-install admission now serialize with accepted configuration work.
  Twenty-three added cases since `0958bc9` are included in **57 passing cloud cases**;
  **215 combined cloud/dependent cases** pass. Final fmt, strict app all-target Clippy,
  build and whitespace pass (`cloud-owned-config-final`). Initial lint findings were fixed;
  no original-source behavioral-red claim is made for this checkpoint.
  Two isolated final native replays explicitly exit zero, retain malformed input or pending
  intent/known receipt and both fixture hashes, create no backend configuration and visibly
  show persistent blocked/paused state (`cloud-owned-config-native`). Backends are disabled;
  accepted effects/quit races are injected headless coverage, not native account/quit claims.
  Evidence: `refactor-cloud-tasks/owned-configuration-verification.json`.
  No actual credentials/account/mount/installation/UAC/disk/Bin mutation was selected;
  passive native startup can request read-only WSL listing. Cooperating readback is not
  arbitrary external-writer CAS or power-loss durability. Explicit pending/conflicting
  snapshot reconciliation, complete cloud workers/processes/flush/shared installers, other
  stores and the remaining Phase 3-5/final workspace/system gates are still unfinished.

- Known cloud receipts now have explicit Recheck/Apply offline actions and one owned,
  bounded read-only verification task. Fresh public settings/type or remote absence must
  agree with a known Saved/Deleted receipt; public matches never upgrade an unknown
  password/account outcome. Applying an acknowledged Unchanged request needs no backend
  initialization. All automatic connections are disabled on offline resolution, and no
  backend write is replayed. The UI explicitly distinguishes public checks from credentials.
  Read-only key lookup cannot create files/keys, encrypt, generate randomness or replace
  credentials. The existing key parser is shared without changing initialization policy.
  Actual exit gates projection, late/domain errors survive, and close cancels pure reads
  while retaining accepted offline application. Pure-read failure does not unnecessarily
  block safe close; unsaved metadata still does. Failed offline saves retain their state
  and Retry does not rerun verification.
  Seven added cases/all **80 selected cloud/job cases** pass, with fmt, strict app all-target
  Clippy, build and whitespace (`cloud-known-reconciliation-verified`). Owned fixtures cover
  key lookup, public-only inspection, actual exit/close, unknown/mismatched receipts, partial
  persistence/retry and confirmed deletion without removing other shortcuts.
  Both final isolated native replays explicitly exit zero and preserve intent/receipt and
  fixture hashes, with no backend config. Controls and the actual Recheck missing-tool
  error are visually verified. An earlier click used physical instead of logical coordinates
  and collapsed Locations; it was rejected as action coverage, then corrected.
  No raw-pixel equivalence or native successful-account/quit claim is made.
  Evidence: `refactor-cloud-tasks/known-reconciliation-verification.json`.
  No actual credentials/account/mount/installation/UAC/disk/Bin mutation was selected;
  passive native startup can list WSL. Pending conflicting recovery snapshots and unconfirmed
  account/secret outcomes still need explicit retention/unlink recovery. Complete those
  before claiming full cloud metadata/conflict recovery; cloud workers/flush/shared installers,
  other stores and the remaining Phase 3-5/final workspace/system gates also remain.

- Protected snapshot reconciliation is complete for the shared JSON store and cloud caller.
  Frozen native source objects and live revisions guard review; exact primary/recovery inputs
  and typed current accepted state are preserved under unique archive names. Create-only
  publication never replaces a foreign collision, and the canonical recovery inhibitor remains
  until the primary is confirmed and the marker archived. Failures require fresh explicit review,
  not optimistic restoration over newer files or ordinary save acknowledgment.
  Valid recovery can be shown beside a corrupt primary; malformed/future recovery stays
  explicit and can be archived without being adopted. Both-invalid/unreadable/oversized inputs
  remain fail-closed and need repair/restore, never silent defaults.
  Version 3 adds nonsecret request identities and explicit shortcut-unlink resolution; old
  versions remain readable. Different requests with identical public settings cannot erase
  each other. Unlink removes affected managed shortcuts, keeps backend data/unknown receipts
  untouched, archives all original intents and disables other automatic connections.
  Review and publication have feature-owned named tasks. Actual exit/UI revision gate
  projection; read-only close cancellation cannot reopen a modal, accepted publication survives
  normal close, and original unsaved UI metadata survives panic/missing output. Confirmed
  results survive late failures; failed/uncertain transactions retain fresh-review close guards.
  All **107 selected cloud/store/job cases pass**, including eighteen new focused cases, with
  formatting, strict app all-target Clippy, build and whitespace (`cloud-snapshot-resolution-final-gate`).
  Four final isolated native applications and actual archive-folder navigation explicitly
  exit zero. Exact original archive hashes, selected metadata, unknown receipt/unrelated
  offline shortcut, live archives and both fixture hashes are asserted; no backend config is
  created. Choosers and final status are visually verified, without a pixel-equivalence claim.
  Initial unstable-sidebar clicks and a capture that preceded click release are rejected as
  action coverage; settled input and step-count-based delay verify the actual actions.
  Full archive paths now stay in a current-session navigation button/tooltip, not an overflowing
  single-line success notice. Evidence: `refactor-cloud-tasks/snapshot-resolution-verification.json`.
  No actual credentials/account/mount/installation/UAC/disk/Bin mutation; passive startup can
  list WSL. Native/cooperating guards do not promise arbitrary namespace CAS or power-loss
  durability. Other stores, remaining cloud workers/processes/flush/shared installers and
  Phase 3-5/final full workspace/system gates are still unfinished.

- Cloud prerequisite installation now uses the shared accepted component owner. A fresh
  missing-only batch validates every requested presence before starting, skips installed
  tools without upgrading them and retains confirmed component prefixes through failures.
  The duplicate cloud installer/thread/result mutexes are removed. Cloud shows shared
  progress and persistent outcomes; Connect/save cannot overlap installation. Cloud-tool
  installation pauses old startup/preparation and rejects active drives rather than
  stopping them; completion refreshes discovery and conditionally resumes admission.
  Five new cases and all **125 selected cloud/component/job tests pass**, with formatting,
  strict app all-target Clippy, build and whitespace (`cloud-shared-installer-final-gate`).
  Four initially nested test functions were corrected before this gate; the earlier 121
  did not run them. One existing unstarted-cloud-intent test initially failed its final
  persistence assertion without an error message. The assertion now includes the retained
  error; the focused diagnostic, complete gate and eight additional focused runs pass.
  Its initial cause is not established, so final regression must retain this diagnostic.
  The isolated native Add dialog exits zero (PID 16060), matches all 2,052,000 pixels at
  zero tolerances/no masks and preserves metadata, both fixture hashes and absent backend
  configuration. Install was not clicked: installer effects/partial receipts/close ownership
  are injected, not a host installation or native pending-installer quit claim.
  Evidence: session `refactor-cloud-tasks/shared-installer-verification.json`.
  No host installer/update/registry write/UAC/account/mount mutation; ordinary startup can
  request read-only WSL discovery. Remaining cloud workers/processes/VFS flush, other stores
  and Phase 3-5/final full workspace/system gates are still unfinished.

- Cloud prerequisite discovery/startup now own one latest-only named read and one pending
  replacement. Old results cannot replace current facts or reconnect cancelled startup
  requests. Confirmed facts survive late failures, but failed-exit discovery cannot start
  automatic mounts. Persistent sidebar/dialog errors and explicit Recheck replace otherwise
  lost task failures. Normal close cancels/waits through actual read exit; Keep running
  resumes detection without reviving old automatic connections.
  Five added cases/all **130 selected cloud/component/job tests pass**, with fmt, strict
  app all-target Clippy, build and whitespace (`cloud-discovery-verified-gate`).
  The first held-wake fixture used the wrong thread-name filter and timed out; correcting it
  to the existing `lucis-<name>-<generation>` convention is not original-source red evidence.
  Native Add dialog explicitly exits zero (PID 13420), matches all 2,052,000 pixels at zero
  tolerances/no masks and preserves metadata, fixture hashes and absent backend config
  (`refactor-cloud-tasks/discovery-verification.json`). No Install click/host installation/
  registry write/UAC/account/mount mutation or native pending-discovery quit claim.
  Read cancellation is cooperative around native discovery. Ordinary startup may list WSL.
  Remaining connect/mount/log/watch work still uses the legacy service and is not claimed
  migrated. Contained-process adoption, authenticated upload-safe disconnect, other stores
  and the remaining Phase 3-5/final workspace/system gates are still unfinished.

- Cloud mount worker/process ownership is complete. Named per-drive tasks and the platform
  running-process owner replace detached preparation/log/watch threads and raw child/job
  handles. Per-request bounded updates, coalesced stop controls and retained admission/letter
  permits survive cancellation, close/Keep running and terminal output until actual thread
  exit. Queued Connected updates cannot overwrite an accepted Disconnecting state. Stop/
  monitoring failures retain ownership and explicit retry; known results survive late wake
  failure. Configuration cannot proceed while either preparation or a process is retained.
  Normal close waits for other accepted mutations and their persistence before requesting
  idempotent mount shutdown, then waits for actual exit. Mounted drives do not block file
  transfers. The quit dialog explicitly distinguishes process exit from upload completion.
  Ten added/all **140 selected cloud/component/job tests pass**, plus **21 platform process
  tests**, fmt, strict app/platform all-target Clippy, build and whitespace. Final app gate:
  `cloud-mount-verified-gate`. Initial parsing/module-placement issues and in-progress close/
  queue integration mistakes were corrected before this gate, not claimed as original-source
  behavioral reds. Injected drivers cover failed stop, monitoring/readiness failure and timeout;
  held/panicking wakes cover actual-exit admission and retained known completion.
  Final native Add dialog exits zero (PID 9844), matches all 2,052,000 pixels at zero tolerances/
  no masks and preserves metadata, fixture hashes and absent backend config. Binary SHA-256:
  `BCA59077A4486CC1E42E4F1A8BDCB203679A5EDC0BDDF8205633C0470B4A53D0`.
  Evidence: session `refactor-cloud-tasks/mount-runtime-verification.json`.
  No installer/UAC/credentials/account/mount mutation or native pending-mount quit UI was
  exercised; process tests use exclusive owned children and driver effects are injected.
  Passive startup can list WSL. **Ordinary disconnect still uses process termination, not a
  proven VFS flush.** Cache is retained and upload success is never inferred. Authenticated
  upload-safe disconnect is the next separate item; native cloud paths, other workers/stores
  and remaining Phase 3-5/final full workspace/system regression are still unfinished.

- Private loopback-control identity is complete as the upload-safety prerequisite. The
  platform verifies the **server end of an already-connected socket**, including both
  address/port tuples and the expected retained process ID, before credentials can be sent.
  A bounded native table decoder rejects incomplete data; an expired startup log can use
  only one unambiguous owned loopback listener. A listening-port snapshot alone is not
  accepted as peer identity. The caller must keep the original process handle throughout
  the request. Three owned-socket/table cases, fmt, strict platform/app all-target Clippy
  and whitespace pass (`cloud-control-peer-verified-gate`). New Windows binding features
  only, no versions/lockfile changes. The first Clippy pass required the current typed
  `as_chunks` API, not a behavior fix. No production client has adopted this API yet.
  No account/mount/credential/installer/UAC/WSL/disk action, external network request or
  native app replay; the tests open only their own ephemeral loopback sockets.
  **Upload-safety decision:** the user declined an unsafe Force disconnect option.
  Retain the writable process/cache and pause ordinary close whenever safe completion
  cannot be established. Pinned rclone `7b2cb79d863b90b08da9dcf318e2cad4f1152959`
  exposes upload counters but not an open-writer barrier; its VFS options are copied,
  Shutdown cancels the cache, and core/quit does not establish a writer drain.
  WinFsp `ada6de157df4fa99f5a866b6ac7af66918d6d838` does not implement
  FSCTL_LOCK_VOLUME; its NPCancelConnection does not use fForce to check open files.
  Do not invent those guarantees or silently force termination. Authenticated bounded
  control, read-only graceful completion and explicit writable uncertainty are next;
  the old termination policy still exists until that separate integration is committed.

- Conservative cloud disconnect is complete under the explicit no-Force policy.
  Each mount gets cryptographic private credentials, a random IPv4 loopback port and a
  bounded authenticated JSON client. Credentials stay out of argv/metadata and are sent
  only after verifying the connected server tuple against the retained original process.
  Authenticated PID and exact VFS selection precede required typed cache/read-only facts.
  Partial log lines, missing/negative/duplicate safety fields, redirects, duplicate or
  conflicting HTTP headers, invalid status/length/encoding and oversized/incomplete replies
  cannot become successful acknowledgments. Read/write operations share a request deadline.
  Requested and actual read-only mode must both be true. Pending uploads remain visible
  as queued/active counts; cache errors/out-of-space retain ownership. Clean read-only state
  requests graceful quit once, including uncertain acknowledgment handling, and waits for
  actual contained-process/thread exit. A delayed exit reports uncertainty without killing.
  **Writable zero counters still do not prove a writer drain:** the original process/cache
  remain running and ordinary close pauses. There is no Force action or automatic termination.
  Emergency process Drop/forced app teardown remains different from ordinary disconnect and
  does not promise upload safety. This is not universal writable graceful-disconnect support.
  Ten added cases/all **150 selected app cases and 24 platform process/TCP cases pass**,
  with formatting, strict app/platform all-target Clippy, build and whitespace
  (`cloud-safe-disconnect-final-verified`). Development helper placement was corrected before
  compilation; a socket fixture explicitly restores blocking mode on accepted Windows sockets
  after its WouldBlock failure. Neither is claimed as an original-source behavioral red.
  Base64 was already resolved; the lockfile adds only the app dependency edge, no new versions.
  Final native Add dialog exits zero (PID 8104), matches all **2,052,000 pixels** at zero
  tolerances/no masks and preserves metadata, both fixture hashes and absent backend config.
  Binary SHA-256: `8F5247B7A3CBAEAA0E8E5E7126D3B336BBFF73D1FE71067A811EA22E9B4A52E5`.
  Evidence: session `refactor-cloud-tasks/graceful-control-verification.json`.
  Tests use injected drivers and owned ephemeral sockets/children; no actual credentials,
  account, mount, installer/UAC or native pending-mount/quit/flush action was exercised.
  Passive native startup can list WSL. Pinned rclone VFS selection canonicalizes the requested
  filesystem and rejects absent/ambiguous instances; its lack of a writer barrier remains.
  Native cloud paths, update/terminal, App/persistence/platform/provider/docs and the final
  full workspace/system/regression gates remain incomplete.

- App update ownership is complete. One named actual-exit task and a bounded feature-local
  FIFO replace detached cleanup/check threads and shared UI-state mutexes. Startup cleanup
  precedes its captured optional check; closing drops only an unstarted automatic follow-up.
  Checks, downloads, installation and version switching cannot overlap within the owner.
  Confirmed available/ready/version snapshots survive late failure; accepted work survives
  normal close/Keep running until actual exit. Spawn/domain/late failures are persistent,
  including formerly hidden background errors, and never trigger automatic replay.
  Version switching restarts only after successful actual exit. Settings reads owned state
  and cached installed versions, not a worker lock or per-frame version-directory enumeration.
  Existing signature/root-certification/rotation and launcher rollback protocols are unchanged;
  inspection exposed separate legacy trust/version-store and update-file publication work.
  Cleanup/notification errors are now explicit. Individual locked-version prune skips retain
  their previous policy, and cross-process publication/foreign-file ownership is not claimed.
  Six added cases/all **29 selected update/jobs/Settings app cases pass**, including the
  three existing signature/source cases; fmt, strict app/launcher all-target Clippy, app build
  and whitespace pass (`update-owner-verified-gate`). The initial incorrect task-closure
  arity was corrected before compilation, not claimed as a behavioral red.
  Native Updates presentation exits zero (PID 17816) and visibly shows the version, portable
  policy, custom source and manual checks. No update button was clicked. Native Add cloud
  regression exits zero (PID 17096), matches all 2,052,000 pixels at zero tolerances/no masks,
  and preserves metadata/fixture hashes/no backend config. Both use binary SHA-256
  `0E4470F019AE9A9D502375F53E5C149EFE58A89C71F74C3B82D14FA0F19484C3`.
  Evidence: session `refactor-update-tasks/ownership-verification.json`.
  Tests inject installation/switch/cleanup outcomes or read an owned manifest folder; no host
  installation, network update request, UAC/registry/disk/account/mount action or native
  pending-update quit interaction was exercised. Passive startup can list/query WSL.
  A remaining raw confirmed-program-close worker was found in jobs/view.rs and explicitly
  tracked; it must not be forgotten when closing the task family.
  Terminal/program-close, App composition/dispatch, protected stores/update publication,
  remaining platform/providers/docs and full workspace/system regression are unfinished.

- Original terminal-process identity is complete as a shared platform prerequisite.
  The existing OwnedProcess now duplicates a still-retained original handle, verifies its
  expected PID and polls the actual signalled object before reading its exit code.
  Explicit termination requests do not masquerade as actual exit. Three new owned cases
  cover exit 259, a mismatched PID preserving the original live process, and confirmed
  termination; all **24 platform process cases**, fmt, strict platform/app all-target
  Clippy and whitespace pass (`terminal-original-handle-final-gate`).
  Inspection of resolved portable-pty 0.9.0 verified its Windows poll suppresses query
  errors/treats 259 as live; clone-killer result handling is inverted and Child.kill hides it.
  These are source-verified dependency limitations, not a claimed native ConPTY red probe.
  New methods have not yet been adopted by the terminal. Tests run only their owned bounded
  CMD processes, with no UAC/real terminal/user profile/account/installation/native app replay.
  Evidence: session `refactor-terminal-tasks/process-handle-verification.json`.
  No version/dependency changes. Terminal startup/reader/writer/close ownership is next,
  retaining native call limitations rather than claiming arbitrary descendant containment;
  program-close and other Phase 3-5/full workspace/system work remains unfinished.

- Embedded-terminal ownership is complete. A headless session owns named startup/read/write/
  resize/close work, native console resources and the retained original process. Close/Restart
  cannot replace an unfinished session; normal close blocks input, confirms shell interruption
  and waits for actual process/task exit. Keep running retains shutdown already started.
  EOF is not process exit; domain/late failures remain visible. Reader output continues draining
  after parser/wake failure, avoiding an abandoned reader during blocking native console close.
  Console calls have a separate mutex and stay off the UI thread; hidden-view polling continues.
  Input/cursor replies have separate bounded queues, ordinary input cannot starve indefinitely,
  and oversized paste is rejected without partial enqueue. Titles/diagnostics are bounded.
  Existing VT rendering/scrollback/color behavior remains; typed overlay ownership now prevents
  modal/palette input reaching the shell. Follow retains native namespaces and literal quotes,
  rejecting NUL/newlines/unrepresentable UTF-16 instead of selecting display aliases.
  Invalid real CWD is an explicit worker startup error, not a silent home fallback.
  An additional injected case verifies Close during startup never creates a shell or reports
  intentional cancellation as a failure. Ten new runnable cases include bounded owned System32
  CMD execution, retained original exit 259 and actual console/worker completion.
  Final gate: **41 passed / one supervised child entrypoint ignored**, formatting, strict
  platform/app all-target Clippy, app build and whitespace pass
  (`terminal-owner-cancellation-final-gate`). The guarded child is run by its passing bounded
  parent; it is not an untested native-path claim. Final isolated app replay explicitly exits
  zero (PID 8048), matches the accepted cloud dialog over 2,052,000 pixels at zero tolerances/
  no masks and preserves metadata, fixture hashes and absence of backend config.
  Binary SHA: `3F40559944A6FD75773656B628F32860AB0CD76560A3940C790043CB491DA59C`.
  Evidence: `refactor-terminal-tasks/ownership-verification.json`.
  No default PowerShell/user-profile or native terminal/pending-quit UI replay is claimed.
  Native calls remain boundary-cancellable; portable-pty provides no creation-time private-job/
  arbitrary descendant/service/Linux guarantee. Emergency Drop retains original resources in
  named cleanup; emergency task-spawn failure explicitly logs and retains them until process
  exit rather than blocking the dying UI or claiming normal shutdown. Broader shell/provider/
  path compatibility remains Phase 4 work. Confirmed program-close, remaining Phase 3-5 seams
  and final full workspace/system/regression gates are still incomplete.

- Program-close identity protection is complete as its worker prerequisite. The safe platform
  adapter retains the original file and verified PID/creation-time process objects. Fresh file/
  holder checks reject replacements and new programs; shutdown registers only reviewed immutable
  process identities, not a path whose holders can change during Restart Manager's own refresh.
  Actual original-process signals and partial native errors are preserved. Read/registration/
  cleanup failures are explicit; list growth/retries are bounded. Graceful/force flags remain
  0/1, with no automatic restart. Microsoft documents `RmShutdownOnlyRegistered` as requiring
  restart registration, **not** restricting shutdown to our resource list; it is not used.
  Explorer, critical Windows processes and this app remain protected. Windows services are now
  explicitly excluded because a process identity cannot safely target one service in a shared
  host; use Services instead. Literal/device/unrepresentable names are unsupported by this
  adapter rather than inspected through aliases. Five new cases verify actual owned CMD
  creation-time matching, preserved originals after mismatch, file replacement/new-holder guards,
  NUL/literal rejection and real private RM lookup of our exclusively held file.
  **31 distinct selected cases pass**: original 30-case gate, final four RM cases and the
  fully qualified owned CMD case; fmt, strict platform/app all-target Clippy and whitespace
  pass (`program-close-identity-gate`, `program-close-identity-final-gate`,
  `program-close-native-read-gate`). No RM shutdown/user-program termination was executed.
  Private RM session registration uses OS session metadata, not system/long-path setting edits.
  Evidence: `refactor-program-close-tasks/identity-verification.json`.
  Production callers still use their old adapter/worker at this checkpoint. Typed diagnostic
  adoption and named accepted-work/close retention are next; remaining phases/final gates remain.

- Typed lock-holder diagnostics are complete. Operation adapters now return native lookup
  errors instead of silently claiming an empty program list. Original operation errors,
  confirmed partial recycle receipts and confirmed Restore cleanup warnings retain their
  accounting/history. Properties keeps readable metadata/counts with a bounded lookup diagnostic;
  failed lookup says Unavailable rather than No other program. Totals do not erase the warning
  or falsely count the otherwise readable file as unreadable.
  Three new cases and **53 selected cases pass** (45 app, three Ops, five platform), formatting,
  strict selected-package all-target Clippy, app build and whitespace
  (`lock-holder-diagnostics-gate`). The additional real private RM test refutes the suspected
  self-lock from a retained metadata reference; no such bug was reproduced.
  Native ordinary Properties explicitly exits zero (PID 5348), preserves right.rs/132 B,
  the actual file identity, Windows Properties option and both fixture hashes. Strict
  comparison with the manifest's `edits.png` has **582 changed pixels**: 576 in the live
  Accessed date/time (2026-12-08 10:24 versus 2026-12-09 09:40), six native file-icon pixels.
  Inclusive bbox `[426,365,872,650]`, max RGB delta 195; alpha and all other pixels match.
  No masks/recapture/raw-zero claim. The initial guessed `final.png` did not exist; its failed
  comparison was rejected and the manifest baseline was used with the same captured image.
  SHA: `6BEB5D31905F954B8F91811BF6DDF1963959AF6F34426FCFAB1964967E90A880`.
  Evidence: `refactor-program-close-tasks/diagnostics-verification.json`.
  No RM shutdown/user-program/Bin/disk/UAC action was exercised; passive startup can list WSL.
  The named confirmed-program-close owner and reviewed confirmation UI are next. Its legacy
  shutdown worker is still present, and the remaining Phase 3-5/final gates remain incomplete.

- Managed self-capture shutdown is complete as a regression-harness prerequisite. The image
  callback signals one completion instead of issuing a direct viewport Close. App consumes it
  once through the existing accepted-work coordinator; unsaved comparisons still require review,
  and failed operations still pause closing rather than being silently acknowledged.
  One focused callback/real-BMP regression, formatting, strict app all-target Clippy, build and
  whitespace checks pass (`snapshot-managed-close-final-gate`).
  Native owned locked-file replay explicitly exits zero (PID 17028), retains the original
  46-byte file/hash, performs no rename and leaves the owned locker running until its natural
  zero exit. After capture/managed cancellation, the replay explicitly clicks the measured
  title-bar Close to acknowledge the retained operation failure. Earlier timed-out attempts are
  rejected as normal-exit evidence. A temporary follow-up capture identifies the intentional
  "Closing paused because a file operation failed" state; the diagnostic instrumentation was
  removed before the final build. No destructor deadlock is claimed.
  SHA: `4CBD7FBD645582FC48DC89FFEC358ECC9268BF2330371C5210898AF8CD9D5F00`.
  Evidence: `refactor-program-close-tasks/managed-snapshot-verification.json` and
  `error-managed-final-verification.json`. No RM shutdown, unrelated-process termination,
  real Bin/disk/UAC/account action; passive startup can list WSL.
  Program-close ownership and the remaining Phase 3-5/full workspace/system gates follow.

- Confirmed program-close ownership is complete. Separate named review and accepted-close
  tasks retain the immutable original question, actual reviewed file/program identities and
  bounded labels/status. Review cancellation is typed; accepted closures survive dialog close,
  normal app shutdown and Keep running through actual worker exit. Partial counts and domain/
  late errors remain visible; missing acknowledgments are uncertain and never replayed.
  Success retries only the exact original live job/question/path, outside shutdown. Changed,
  cancelled, missing or disconnected questions cannot receive a stale retry.
  Shared mutation/quit admission and global polling replace the detached shutdown worker.
  Generic graceful **and force** requests reject retained primary cloud backend PIDs; unknown
  startup ownership conservatively blocks nonempty requests, preserving the no-Force cloud
  decision. This does not claim arbitrary broker/service/descendant identity protection.
  Nine added cases and **57 selected cases pass / one supervised terminal child entrypoint
  ignored** (51 app, six platform), formatting, strict app/platform all-target Clippy, build
  and whitespace (`program-close-owner-verified-gate`). The existing native termination test
  remains ignored and was not run.
  Native review explicitly exits zero (PID 17228), preserves the owned 46-byte source/hash,
  performs no rename/closure and retains its locker until natural zero exit. The real UI
  correctly rejects this app's reported self-holder and disables closing; no native successful
  close action is claimed. The origin of that self-holder is still unverified and tracked
  separately; the earlier simple metadata-reference case does not establish this case's cause.
  Final cloud Add regression exits zero (PID 8912), preserves metadata/fixture hashes and
  creates no backend config. Strict comparison with `prerequisites-terminal-verified.png`
  has **two changed pixels**, at `[427,366]` and `[427,420]`, each green +1 in native file
  icons. Alpha/every other pixel match; no masks, recapture or raw-zero claim.
  SHA: `4CBD7FBD645582FC48DC89FFEC358ECC9268BF2330371C5210898AF8CD9D5F00`.
  Evidence: `refactor-program-close-tasks/owned-program-close-verification.json`.
  No RM shutdown/user-program/Bin/disk/UAC/account action; passive startup can list WSL.
  Snapshot prerequisite is committed as `d1d581e`. Windows Search/Everything still have
  separately tracked production raw workers, so R3 task-family completion and all remaining
  Phase 3-5/full workspace/system/regression gates are not complete.

- Windows Search scope ownership is complete. A persistent headless owner retains one native
  task and one bounded queued request; advanced search waits at most three seconds, then walks
  the original folder with an explicit note. Timeout/cancellation do not free the native slot
  before actual exit, and late failures remain visible even if the original caller has left.
  Hidden search continues polling the owner. Service/COM/read/cleanup failures differ from
  genuine Stopped/NotIndexed outcomes; the shared apartment guard balances initialization.
  Seven added lifecycle/fallback/model cases and **29 selected cases pass / one opt-in live
  Windows Search index case ignored** (`winsearch-owned-scope-final-gate`). The test-only
  initializer lint was corrected; the strengthened model case, formatting, strict app
  all-target Clippy, build and whitespace pass (`winsearch-owned-scope-verified-gate`).
  Native disabled/enabled-source replays explicitly exit zero (PIDs 13900/5500), preserving
  both owned fixture hashes and the two expected results. Disabled-source `scopes.png` matches
  accepted `after.png` with **zero changed RGBA pixels over 2,052,000 pixels**, no tolerances
  or masks. A separate enabled-source information hover exits zero (PID 15676) and visibly
  confirms "Windows Search service isn't running; searched the folder directly."
  No indexed query is claimed from these captures. The ignored live-index test now requires
  an explicit owned indexed root rather than defaulting to user data or silently passing.
  SHA: `184845D3BC0A820D2CCAB1426770080B15273592E75C284AC1E1AE99C517401B`.
  Evidence: `refactor-advanced-search-tasks/scopes-verification.json`.
  No registry/service/index configuration, real Bin/disk/account/UAC operation was performed;
  passive startup can list WSL. Cancellation does not interrupt a blocking SDK call, nor does
  app exit prove an external COM server stopped. Native query/root identity remains R4 work.
  Program-close checkpoint is `17dece2`. Everything's detached status refresh is next; R3
  task-family completion and remaining App/store/platform/provider/docs/final gates are open.

- Everything status ownership is complete. The existing component service owns one latest-only
  native read; Settings emits demand and consumes cached state rather than spawning or doing IPC
  while rendering. Hidden/disabled/closing reads cancel without releasing their actual-live slot;
  normal close and accepted component installation wait for exit. Keep running retains the owner.
  Genuine missing-server/loading outcomes differ from failed IPC. Last accepted status survives
  refresh/domain/late failures; persistent errors, three-second backoff and duplicate-notice
  suppression replace the global mutex/cache. Native cancellation checks surround bounded IPC,
  without claiming interruption of a message already executing.
  Eight added protocol/service/component/render cases and **45 selected cases pass / one live
  Everything-index test ignored**, formatting, strict app all-target Clippy, build and whitespace
  (`everything-status-owned-verified-gate`). The initial misplaced test module was corrected
  before the successful gate; that compile error is not behavioral-red evidence.
  Native before/after explicitly exit zero (PIDs 10780/18216), preserve both fixture hashes and
  match with **zero changed RGBA pixels over 2,052,000 pixels**, no tolerances or masks. The
  enabled toggle accurately shows that Everything is not running; no Install/update action was
  clicked. Pending-status native quit UI is not claimed; its ownership is covered headlessly.
  SHA: `A075F1515C05971566F457B603F24268B03240EB3A37907657789F223B265F50`.
  Evidence: `refactor-everything-status/verification.json`.
  The production raw-thread audit leaves only the named, joined application index rebuild,
  specialized Core task/cleanup constructors and scoped index readers; fixture threads and tar
  builders are classified separately. No global worker-pool or external native-worker lifetime
  guarantee is inferred. Legacy optional Everything reads in content-search backends remain a
  separately tracked integrity item, not part of this status-only migration.
  No live index query/host installation/registry write/UAC/account/Bin/disk action was performed;
  passive startup/component detection can list/query WSL. Windows Search checkpoint: `dbcf0a5`.
  Known R3 worker-family migration is complete. App composition/shared admission, remaining
  store/copy/link/read-integrity work and Phase 4-5/full workspace/system gates remain open.

- Application-wide close coordination now lives in `app/shutdown`, not the jobs feature.
  One typed owner registry supplies accepted-work, reader and persistence policy to both the
  coordinator and global quit view. The original Request/Finish cancellation distinction,
  persistence-before-cancellation, Keep running order, modal priority and all 77 view literals
  are preserved. Mount state is read again after stopping; read state is recaptured after index
  shutdown. Snapshot getters use cached state/nonblocking terminal locking, not new native I/O.
  Three new policy cases and **644 runnable app cases pass / seven ignored**, with formatting,
  strict app all-target Clippy, app build and whitespace (`shutdown-registry-app-gate-fixed`).
  Initial private test-field/unused-import compilation issues were corrected, not behavioral reds.
  Owned locked-file quit captures (PIDs 804/16436) show the same modal and shadow with **zero
  changed pixels in `[576,456,1232,687]`**. Full images have 20,696 raw changed pixels: 20,044
  sidebar-scroll/tooltip backdrop and 652 elapsed-listing text; every other pixel matches.
  No masks/tolerances or whole-image equality claim. These are layout-only captures: only the
  owned app is stopped after capture, the owned locker exits naturally zero, source bytes stay
  unchanged/no rename, and exact fixture paths are cleaned. No RM shutdown was requested.
  A separate normal Settings integration exits **zero (PID 15520)** and matches the accepted
  Everything scene with **zero changed RGBA pixels over 2,052,000 pixels**, preserving both
  fixture hashes, without an Install/update click. SHA:
  `86759ACFFED987FD2995572D78E09E7641F691902A6EAF4C7A8359698F821C1D`.
  Evidence: `refactor-shutdown-registry/verification.json`; parent checkpoint: `1a35fb1`.
  No real Bin/unrelated-process/account/installer/registry/UAC/disk mutation; passive startup
  can list WSL. This centralizes shutdown status, not all cross-feature mutation admission.
  App composition, stores/copy/links/read integrity and Phase 4-5/final workspace/system
  regression remain unfinished.

- Navigation now has a cohesive `app/state/navigation` owner: fourteen formerly flat App
  fields, pane/tab state, layout, history and drag state stay together. Tab close/move and
  compatible session initialization are headless; App retains accessor/controller forwarders.
  Tab private visibility still covers the app boundary. Accepted services/features stay
  long-lived; no JSON format or navigation policy change is intended.
  Three added headless transitions/restoration cases and **647 runnable app cases pass /
  seven ignored** (`app-composition-navigation-gate`); import-only cleanup is followed by
  formatting, strict app all-target Clippy, app build and whitespace
  (`app-composition-navigation-strict-gate`). All 41 non-composition caller files match
  exactly the scoped field transformation plus Rustfmt. Initial token-only comparisons
  were rejected because the formatter adds named-call commas and expression blocks.
  Four native before/after pairs explicitly exit zero and assert persisted dual-pane,
  Close/Reopen, tab cycling and the actual owned Go-to-folder target, preserving both
  fixture hashes. Dual-pane/Close-Reopen/cycling are **raw-zero over 2,052,000 RGBA pixels**.
  Go to folder has exactly 70 elapsed-digit pixels, 1 versus 2 ms, bbox
  `[1733,1111,1742,1123]`; alpha/every other pixel match. No masks/tolerances or Go-to raw-zero
  claim. Before PIDs: 9332/2360/7708/11796; after: 2104/10324/13300/17208.
  SHA: `13A4EBB4E4190A7E443E2A851F42A701478982FDAC9992C0B68AFF5326A8615E`.
  Evidence: `refactor-app-composition/navigation-verification.json`; parent: `0aaa47b`.
  Native desktop drag is not claimed; tab movement is exercised headlessly. No real Bin/
  unrelated-process/account/installer/registry/UAC/disk mutation; passive startup can list WSL.
  Service/feature/preferences grouping, narrow environments/shared admission, remaining
  stores/copy/links/read integrity and Phase 4-5/final workspace/system gates remain unfinished.

- App now composes persistent Services, Features, Preferences, Presentation and Persistence
  alongside Navigation: **nine root fields instead of 73**. Feature and service owners keep
  their window lifetime; hiding a view does not dispose of accepted work. Existing App
  accessors/controllers and app-boundary private visibility remain.
  All 73 initializer values and 69 grouped field types are preserved. Seventeen explicit
  prebindings retain constructor/effect/clock order; relative declarations within groups
  are preserved, with accepted feature owners preceding shared services in grouped teardown.
  Normal close already waits for actual work exit; this is not a universal emergency/native
  lifetime guarantee. All 62 non-composition caller/registry files exactly match the scoped
  field transformation plus Rustfmt.
  **647 runnable app cases pass / seven ignored**, with formatting, strict app all-target
  Clippy, app build and whitespace (`app-resource-composition-gate`).
  Five native processes explicitly exit zero (navigation PIDs 10680/17480/15136/16416;
  Settings PID 10928), preserve both fixture hashes and assert actual persisted dual-pane,
  Close/Reopen, cycling and owned Go-to-folder actions. The first three navigation scenes
  and Everything Settings are **raw-zero over 2,052,000 RGBA pixels each**. Go to folder
  changes only 72 elapsed-digit pixels, 2 versus 3 ms, bbox `[1733,1111,1742,1123]`;
  alpha/every other pixel match, with no masks/tolerances or Go-to raw-zero claim.
  SHA: `F0A0B67EAD604A5D6CC359318D1C5EB28D19164D3919616D6296F5875E841377`.
  Evidence: `refactor-app-composition/resource-verification.json`; parent: `1f11f1b`.
  No real Bin/unrelated-process/account/installer/registry/UAC/disk mutation or Install/update
  click; passive startup can list WSL. Resource grouping is complete, not all App decomposition:
  narrow feature environments/shared mutation admission, remaining R3 store/copy/link/read
  work, Phase 4-5 and final workspace/system regression remain unfinished.

- Shared cached owner status now lives in `app/work`; `app/admission` centralizes typed
  cross-feature mutation policies and original rejection priority/messages. File work,
  history, comparison saves, Properties, storage/network/plugin/component/cloud requests,
  program closing and archive handoffs consume it. Owner-local overlap/closing/lifetime
  guards remain; storage reads and changes stay distinct, as do per-drive queue concurrency
  and existing action-specific policies. This extraction does not make every action exclusive.
  Four added policy cases and **651 runnable app cases pass / seven ignored**, formatting,
  strict app all-target Clippy/build/whitespace (`shared-admission-app-gate`). All 28 observed
  original admission/retry literals remain unchanged.
  Three native processes explicitly exit zero (11748/14144/10580) and assert actual owned
  empty-folder creation, Undo removal and Redo recreation after restart, with guarded
  persisted history. Exact empty fixture paths are cleaned nonrecursively. Separate Settings
  exits zero (13976), preserves both hashes and is **raw-zero over 2,052,000 RGBA pixels**,
  without masks/tolerances or Install/update clicks.
  SHA: `5C8C51AD2B40ED22F712C762315AAD964A440C774B47FAB1FEA90820792EC376`.
  Evidence: `refactor-app-composition/admission-verification.json`; parent: `1987f57`.
  No real Bin/unrelated-process/account/installer/registry/UAC/disk mutation; passive startup
  can list WSL. Narrow feature environments and the remaining R3/Phase 4-5/final full
  workspace/system regression are still unfinished.

- Eight utility renderers now accept only their feature state/context and return typed
  actions/outcomes: checksum, duplicate, disk-use, archive, Properties, health, pack and
  rename. They have no App identifier. Feature-local controllers retain selection,
  preferences, shared admission and cross-feature effects through existing App forwarders;
  accepted work keeps its original owner/lifetime. Twenty-seven renderer/helper bodies and
  ten moved App entry/action bodies are unchanged after Rustfmt, including their strings.
  All **59 selected cases**, fmt, strict app all-target Clippy/build/whitespace pass
  (`feature-environments-utility-final-gate`).
  Sixteen before/after native processes explicitly exit zero, preserve fixture hashes and
  directory topology, and visibly open all eight intended scenes. Checksum, treemap,
  colored sunburst, rename and archive are **raw-zero over 2,052,000 RGBA pixels each**.
  Duplicates changes only 594 elapsed-label pixels; pack only 83 elapsed-digit pixels;
  Properties only 191 live Accessed-minute pixels. Alpha/all other pixels match, no masks/
  tolerances. No native Health/SMART/admin read or accepted pack/rename submission is claimed.
  The first ambiguous pack query selected ZIP; its exact owned output was hash/contents-
  verified and cleaned, and that baseline was rejected. The unique query's `verified-before`
  captures are the accepted reference; no original behavioral regression is claimed.
  SHA: `BF2E08BB7B919A87F1672D35C2B1AC086E5553EEF067F3DECD9C623D560E6F2E`.
  Evidence: `refactor-feature-environments/utilities-verification.json`; parent: `4ed37ef`.
  No real Bin/unrelated-process/association/account/installer/registry/UAC/permission/mount/
  disk mutation; passive startup can list WSL. Other feature boundaries and remaining
  R3/Phase 4-5/final full workspace/system regression remain unfinished.

- Comparison/bar, file-difference, Quick Look, Settings and plugin-confirmation rendering
  now receive bounded feature state/context and return typed outcomes to App controllers.
  Settings receives explicit read-only plugin/component/Everything/update/content state;
  its rebuild request is routed before the original ordered plugin/update/component effects.
  Hidden polling, compare reopen/close/sync ordering, save/quit guards, shortcut-capture
  baseline timing, default-view propagation and close-wins plugin confirmation are preserved.
  The views have no App identifier. All 33 retained helper bodies, twelve moved App entry
  bodies and six adapted render/action bodies are source-verified, including their strings.
  An initially misindented proof wrapper was corrected; no product failure is claimed.
  All **58 selected cases**, fmt, strict app all-target Clippy/build/whitespace pass
  (`feature-environments-window-final-gate`).
  Fourteen native before/after apps exit zero with preserved fixture hashes/topology.
  File difference, Quick Look and component/shortcut/plugin Settings are **raw-zero over
  2,052,000 RGBA pixels each**. Updates differs in 17,722 workspace-switcher hover/tooltip
  pixels and 85 elapsed-digit pixels (0 versus 1 ms); alpha/all other pixels match, without
  masks/tolerances. The first folder-comparison before image did not show its modal and is
  rejected as rendering coverage; its after image visibly shows the intended modal, but no
  pixel-equivalence claim is made. A zero-exit palette probe verifies the exact command.
  Native UI binary SHA: `9094526721496FF6922B908710EB1FB3F8294CD5D8AF3D45886209F5A0BBA421`;
  final import-only grouping build: `2B9C4F2A06A6DF18EE1D7DF3B5E70098C698E1480772FD883310D37DA3758504`.
  Evidence: `refactor-feature-environments/windows-verification.json`; parent: `372be17`.
  No comparison sync/edit/save, plugin script/confirmation submission, Install/update,
  association/Bin/unrelated-process/account/registry/UAC/permission/mount/disk mutation;
  passive startup can list WSL. Pending-work quit UI is not native coverage. Organizer,
  system and transfer boundaries, other R3/Phase 4-5 and final workspace/system regression
  remain unfinished. Missing-action/readiness assertions are explicitly retained for R4 CI.

- Bookmarks, tags, saved-search folders, workspaces and basket rendering now receive
  bounded feature state/context and return typed outcomes to App integration controllers.
  Original save/remove validation, cancel/save priority, workspace layout effects and
  basket drop geometry publication are preserved. No renderer imports App.
  Eight retained helper bodies, 24 moved App entry bodies, ten adapted rendering bodies
  and four validation/effect routes are source-verified, including their strings.
  All **17 selected organizer/navigation cases**, fmt, strict app all-target Clippy,
  app build and whitespace pass (`feature-environments-organizer-build`).
  Twelve native processes explicitly exit zero with unchanged owned fixture hashes/topology.
  Bookmark, saved-search and workspace dialog/menu are raw-zero over 2,052,000 RGBA
  pixels each. The basket sidebar and persisted left.rs are verified. Initial after
  differs in 77,178 selection-only pixels: 911 toolbar, 75,590 row and 677 status pixels;
  alpha/every other pixel match. An unchanged-binary/input replay is raw-zero, without
  masks/tolerances. Both images are retained; no product cause/fix is claimed for that
  transient selection difference. The first unscrolled before basket scene is rejected
  as rendering coverage; its explicit-scroll replacement is `verified-before-basket.png`.
  SHA: `F49F73269C9FD5B132D993622C475435AD3E67F7606AACE4F2E4DF5AADBFF6B9`.
  Evidence: `refactor-feature-environments/organizers-verification.json`; parent `1588f99`.
  No tag submission, workspace/search save, basket transfer/drop, association/Bin/
  unrelated-process/account/installer/registry/UAC/permission/mount/disk mutation;
  passive startup can list WSL. Native tag-dialog and pending-work quit UI are not
  claimed. System/transfer boundaries, other R3/Phase 4-5 and final full workspace/
  system/regression gates remain unfinished.

- Advanced search, cloud (including recovery), network, Storage and disk-management
  rendering now receive bounded feature state/context and return typed outcomes.
  Their App controllers retain task ownership, discovery timing, validation, admission,
  cancellation/install/close/submit priority and mount/dialog sequencing.
  All 34 retained helpers, 30 moved App entry bodies and 17 adapted renderers are
  source-verified. Proof-tail indentation was normalized; no product failure is inferred
  from that tooling mismatch. All **61 selected cases**, fmt, strict app all-target
  Clippy/build/whitespace pass (`feature-environments-system-final-gate`).
  Ten native apps explicitly exit zero with unchanged owned fixture hashes/topology.
  Search, cloud prerequisites and Map network drive are raw-zero over 2,052,000 RGBA
  pixels each, without masks/tolerances. Storage differs in 79 live C: free-space-digit
  pixels (172 versus 171 GB), bounds `[1095,847,1104,860)`; alpha/all other pixels match.
  Add network location shows the intended dialog in both images, but before contains
  an unexpected comma in Address/derived Name while after is empty. Its 6,455 changes
  are confined to those fields, Save enabled state and elapsed text. Both are retained;
  unmatched input is rejected as pixel-equivalence coverage, not attributed to a product
  fix. R4 CI retains exclusive/asserted replay input as well as action readiness.
  SHA: `1B32230D8A61AB5BDA1D3EAD9FAE6FA7D159C386463D931D9D078FBCDE88F635`.
  Evidence: `refactor-feature-environments/systems-verification.json`; parent `c9c863b`.
  No search submission, network discovery/server query/connection/credential/disconnect,
  backend/installer/recovery submission, SMART/UAC/mount/eject/disk/permission/Bin/
  unrelated-process mutation or pending-work quit UI was exercised. Passive startup can
  list WSL. Transfer boundaries, other R3/Phase 4-5 and final full workspace/system/
  regression gates remain unfinished.

- Operations/transfer rendering now receives bounded feature state and returns typed
  outcomes to `features/jobs/controller/presentation.rs`. Saved-transfer actions,
  request reopening and Hold are applied before their original next render stage;
  queue counts, feature-local pause timing, dialog priority, reply/cancel ordering,
  fresh cloud guards and toast expiry/Undo priority are preserved.
  Four retained helpers, the exact dialog-priority body, ten adapted renderers and
  the complete ordered controller are source-verified against `b13fab6`.
  All **23 selected operation/program-owner cases**, fmt, strict app all-target Clippy,
  build and whitespace pass (`feature-environments-transfer-final-gate`).
  Six native apps explicitly exit zero with unchanged owned source/collision bytes
  and exact unstarted/interrupted queue assertions. Delete confirmation, collision
  review and saved-transfer panels visibly render without submitting their actions.
  Strict comparison finds 6,195 / 6,195 / 6,224 changed pixels respectively, confined
  to the sidebar artifact-directory tree `[15,183,312,1042)`; the entire content/
  modal/panel area and alpha match. No masks/tolerances/full-image equality claim.
  SHA: `00B9EB2014914EEA7E7A9ABF00963E3F7372547EA2C8E71F00A910CA9D526855`.
  Evidence: `refactor-feature-environments/transfers-verification.json`.
  All 25 feature view files are audited App-free; App integration controllers and the
  global shutdown view intentionally remain orchestration boundaries. Nine composed
  App roots and bounded feature views complete this decomposition item, not all phases.
  No delete/copy/Resume submission, running-job controls, live error/conflict reply or
  program termination/pending-job quit UI is claimed. No real Bin/association/account/
  installer/registry/UAC/permission/mount/disk effect; passive startup can list WSL.
  Command dispatch, protected stores/recovery, remaining native integrity/platform/
  provider work, documentation and final full workspace/system regression remain.

- Command metadata and dispatch now share one typed registration macro: it generates
  all 87 variants and their same-order labels/default shortcuts, handler bindings and
  contextual availability. App captures the original active side before invoking one
  of 84 preserved handlers; grouped Copy path/name and native-menu commands retain
  their original command identity. Debug names used in shortcut settings are unchanged.
  Keyboard typing rules and the seven existing toolbar directory/selection predicates
  are shared; palette/menu entries deliberately retain handler-local prerequisite
  feedback rather than introducing a new global disable/visibility policy.
  Mutation authorization remains in the unchanged feature/controllers, not UI predicates.
  All 87 ordered metadata entries, 84 handler bodies and four retained helpers are
  source-verified against `b4ab9b9`. Two new source-policy regressions and **653 runnable
  app cases / seven ignored**, fmt, strict app all-target Clippy/build/whitespace pass
  (`command-dispatch-app-gate`). Ten native apps explicitly exit zero with both fixture
  hashes intact and identical saved F6, Close/Reopen, cycling and Go-to-folder results.
  Dual panes/two tab scenes/palette are raw-zero over 2,052,000 RGBA pixels each; Go to
  folder differs only in 70 elapsed-digit pixels `[1733,1111,1742,1123)`. No masks/
  tolerances/full-image Go-to equality claim. Palette filtering is visually verified.
  SHA: `2309E2109F1B6182C4CEED86327B9909A3098EF687012BF8D6576B62B1364CDF`.
  Evidence: `refactor-command-dispatch/verification.json`; transfer checkpoint `b4ab9b9`.
  No destructive/native shell/clipboard/installer/account/UAC/mount effect was selected;
  passive startup can list WSL. Protected stores/recovery, remaining native integrity/
  platform/provider work, documentation and final workspace/system regression remain.

### Native configuration locations and encoding failures (complete)
- Session tabs/favorites/recent/visits/folder views/basket, bookmarks, tags, workspace
  tabs and saved-search roots now use the existing lossless Core path encoding.
  Ordinary paths retain their existing JSON strings/tuple-array shape; native UTF-16
  names no longer disappear or become failed/empty serialized configuration.
  Independent active-tab clamping is preserved.
- Tag keys preserve invalid encoded chunks without colliding with U+FFFD display aliases
  or one another. Existing ordinary key spelling and prefix-based move propagation remain.
  Five periodic configuration writers now reject encoding failures before publication
  or saved-baseline advancement; initial encoding failures are reported explicitly.
- Four new focused cases and all **31 selected store/persistence/workspace/search-folder
  cases pass**, with formatting, strict Core/app all-target Clippy, app build and whitespace
  checks (`native-config-path-gate`, `native-config-path-final-gate`).
  Owned actual files distinguish two unpaired UTF-16 names and their shared display alias;
  disk round trips, native tag exact/subtree propagation, unchanged file bytes, compatible
  ordinary JSON and invalid-NUL rejection are asserted. No original-source red run is claimed.
- Two final isolated native apps explicitly exit zero (PIDs 5948/6896), retain fixture
  hashes and assert persisted dual-pane/F6 and Go-to-folder results. Go to folder is raw-zero
  over 2,052,000 RGBA pixels; dual pane has 591 elapsed-label pixels only, bounding box
  `[924,1110,1032,1123)`. Alpha/all other pixels match, no masks/tolerances/recapture.
  SHA: `61E8651C8F18DCE83C862CE61BE20B1387037227ED2B07C482BC1A4E0981CDB0`.
  Evidence: `refactor-native-config-paths/verification.json`; parent `b9d5674`.
  No live user configuration/Bin/unrelated-process/association/account/installer/registry/
  UAC/permission/mount/disk effect was selected; passive startup can list WSL.
  Silent read/default behavior, protected-store adoption/recovery, remaining R3/Phase 4-5
  and the final full workspace/system/regression gates remain unfinished.

### Protected ordinary configuration owners (complete)
- Session, Settings, Bookmarks, Tags and Workspaces now use the shared typed revisioned
  store. Existing JSON shapes, migration/sanitization, navigation projection and native
  paths remain compatible. Newer versions, corrupt/unreadable inputs, unavailable roots
  and existing recovery markers are explicit blocked states, never silent default writes.
- One named actual-exit owner per configuration retains publication/review/resolve work,
  queued newer values and confirmed results through late task failures. Ordinary saves
  run off the UI thread, share ordered window scheduling and serialize only changed
  snapshots. Cooperating store writes wait at most two seconds for their shared lock.
  This does not claim arbitrary-writer namespace CAS or power-loss durability.
- Persistent modeless Configuration recovery supports metadata-only Retry, bound review,
  explicit preserve-current publication, archived paths and folder navigation. Recovery
  preserves exact primary/recovery objects and the live snapshot before create-only
  publication. Changed live values or replaced reviewed entries require a new review.
  No operation/account/mount action is replayed. Normal close/restart tracks pending
  configuration and actual task exit; failures retain the window and its state.
- Nine added regressions replace the obsolete string-baseline helper case. All **42
  selected cases**, then **665 runnable app cases / seven ignored**, formatting, strict
  app all-target Clippy, build and whitespace pass (`configuration-owner-app-final-gate`).
  Cases cover corrupt/future input, recovery inhibitors, held actual exit/new edits,
  publication/encoding failures, changed external data, late failure acknowledgment,
  guarded review and cooperating lock wait. The initial outdated corrupt-bookmark test
  expectation and later generic-error type clarification were development issues, not
  original-source behavioral-red evidence.
- Five intermediate native navigation apps exit zero and assert unchanged persisted
  actions/hashes. Tab reopen/cycle/palette are raw-zero; dual/goto differ only in 680/70
  elapsed-label pixels. Final native apps 18384/3212 exit zero, assert F6/Go-to state and
  are raw-zero over 2,052,000 RGBA pixels each, no masks/tolerances.
  Final native recovery 16416 exits zero after actual Review/Preserve clicks, with exact
  original corrupt-byte hash, three retained snapshots and selected version-1 state.
  Layout/review-only apps 16844/11620 prove blocked managed close and retained corrupt
  bytes, then are intentionally stopped by their owned PID; they are not zero-exit
  teardown evidence. The first fixture failed before launch on an absent optional field.
  Final SHA: `DFCC3BD20314A1629E9F9E82B837AAC977671A667764DC8B904EC5C4FCF59CA5`.
  Evidence: `refactor-configuration-owners/{final-pixels,recovery-resolved-final}.json`;
  earlier images/reports are retained. Native-path checkpoint is `2bfb91a`.
  Only owned configuration/files/processes were changed; no real user configuration,
  Bin, unrelated program, account, installer, registry, UAC, permission, mount or disk
  mutation was selected. Passive startup can list WSL.
  Saved searches, queue/history, Linux records and update/launcher protected metadata
  still need adoption. Remaining R3/Phase 4-5 and full workspace/system regression
  are unfinished; this is not the final phase boundary.

### Protected saved search configurations (complete)
- Both `search-folders.json` and the advanced drawer's `saved-searches.json` now use
  the shared configuration owner and recovery/close registry. Removed silent folder
  loads, suppressed read failures and legacy synchronous/fixed-temp saves.
  Submission/removal captures the new lists immediately; publication/review/recovery
  retains actual-exit ownership and live changes.
- Existing top-level arrays, flattened advanced filters, search naming/relabeling,
  restore lookup and native folder serialization remain. No version envelope was
  introduced into these legacy array formats; unsupported envelopes fail explicitly.
  Advanced-search editable root-string identity remains separate R4 work.
- Two focused native-array/filter/publication/conflict cases and all **41 selected
  cases**, formatting, strict app all-target Clippy, build and whitespace pass
  (`saved-search-stores-gate`). No original-source behavioral-red run is claimed.
  The previous full app gate remains 665 runnable/seven ignored.
- Four final native applications exit zero: 3784 submits a named virtual search and
  verifies its exact list entry/session query; 14052 submits an advanced saved search
  and verifies the exact flattened form/root/query; 11644/17988 perform actual explicit
  Review/Preserve for each corrupt format. Both recoveries preserve the exact corrupt
  input hash and all three snapshots before publishing the chosen empty array.
  All fixture hashes/topology remain unchanged. No pixel-equivalence claim is made for
  these action/recovery scenes.
  SHA: `C8A6C7466B886235E7E8D84217AA78704F8FE2145A161D8B6E0599B3C6F7A1C7`.
  Evidence: `refactor-saved-search-stores/{folders,advanced}-final.{json,png}` and
  `refactor-configuration-owners/recovery-resolved-{sf,as}.{json,png}`.
  Parent configuration checkpoint is `d25856c`. Only owned fixtures/configurations
  are changed; no user settings/Bin/unrelated program/account/install/registry/UAC/
  Linux permission/mount/disk action is selected; passive startup can list WSL.
  Journal/queue, Linux records, update/launcher metadata, the other tracked R3/Phase 4-5
  seams and full workspace/system regression remain unfinished.

### Protected operation history and transfer queues (complete)
- `journal.json` and `queue.json` now use typed revisions, bounded protected reads,
  explicit retained-input recovery and the shared normal-close registry. Unsupported
  Journal/Entry/transfer fields and invalid, duplicate or already exhausted saved
  history identifiers block loading instead of silently replacing the input.
  Existing object/array formats, optional partial-history fields and native paths remain.
- Headless Ops accepts typed write callbacks instead of serializing or discovering
  directories. Ordinary configuration stays asynchronously scheduled; operation
  checkpoints intentionally confirm synchronously so write-before-cancellation and
  accepted-receipt ordering cannot change. Shared cooperating lock waits remain bounded.
  A queued transfer confirms its interrupted intent before its mutating worker starts;
  failed confirmation restores Queued without starting/cancelling work.
  Frozen close snapshots survive retries, recovery and Keep running.
- Five focused cases cover scheduling/explicit acknowledgment, retained publication
  errors and unchanged file identity, queue-start acknowledgment/frozen state, actual
  corrupt-input recovery and saved identifier validation. All **51 selected cases**
  (42 app/nine Ops), formatting, strict app/Ops all-target Clippy, app build and
  whitespace pass (`operation-stores-final-gate`). The initial 41/42 app result was
  a double-serialized existing test fixture after its writer became typed; that
  adaptation was corrected, not claimed as original-source behavioral-red evidence.
  All **108 Ops regressions** also pass against the stricter persisted model
  (`operation-stores-ops-regression`), 150 distinct app/Ops cases across these gates.
  The previous full app gate remains 665 runnable/seven ignored.
- Five final native applications explicitly exit zero. Owned creation/restart-Undo/
  restart-Redo (13912/5344/16936) assert actual directory states and persisted guarded
  history; the exact empty fixture/output are removed nonrecursively. Actual
  Review/Preserve for corrupt Journal/queue (14012/14204) asserts exact corrupt-byte
  archives, all three preserved snapshots and the chosen empty object/array.
  Persistent fixture hashes remain unchanged; no pixel-equivalence claim is made.
  SHA: `7C56FC5537FAC093022C078ABF6BB26FCB4D0F0AB16920FE9B14350D36DF27BA`.
  Evidence: `refactor-app-composition/operation-stores-history-verification.json` and
  `refactor-configuration-owners/recovery-resolved-{journal,queue}.{json,png}`.
  Parent saved-search checkpoint is `491114b`. Only owned fixtures/configurations
  are changed; no user settings/Bin/unrelated program/account/install/registry/UAC/
  Linux permission/mount/disk action is selected; passive startup can list WSL.
  Arbitrary namespace CAS and power-loss durability are not claimed. Legacy path-only
  history, Linux records, update/launcher metadata, the other tracked R3/Phase 4-5
  seams and full workspace/system regression remain unfinished.

### Protected Linux mount-state persistence (complete)
- `linux-mounts.json` now uses the typed protected configuration owner and explicit
  acknowledged checkpoints. Corrupt, unreadable, unsupported or competing inputs
  remain untouched until explicit Review/Preserve; recovery and normal-close waiting
  are shared with the other stores. Save-only Retry never replays a storage action.
- Storage consumes typed records/callbacks rather than JSON or directory discovery.
  Every restored record remains uncertain, including a legacy record without that
  flag. Serial-less uncertain records survive; the existing confirmed-record filter
  remains. Failed persistence blocks new storage mutations but keeps read-only
  Check mount available. Accepted effects/live rows survive conflicts and recovery,
  and diagnostics remain until publication is acknowledged.
- Removed the last silent `Session`/`AppDirs` JSON readers and deterministic-temp
  writers, including their absent-folder false-success path. The two native config-
  parent regressions now exercise the protected owner; directory-discovery policy
  and ordinary JSON arrays remain unchanged.
- Two focused actual-store cases cover corrupt/future input, retained exact bytes,
  read-only admission, accepted injected receipts, external conflicts, recovery and
  restart uncertainty. All **63 selected cases**, formatting, strict app all-target
  Clippy, build and whitespace pass (`linux-mount-store-gate`). No original-source
  behavioral-red run is claimed; the previous full app gate remains 665/seven ignored.
- Final native 11116 exits zero after actual Review/Preserve of corrupt mount state,
  preserving exact original bytes/all three snapshots and choosing the empty array.
  Native 18204 exits zero with a deliberately nonexistent disk/distribution fixture:
  normal close retains every identity/mode field and persists `uncertain: true`.
  No mount action is requested. Both persistent fixture hashes survive; no pixel-
  equivalence claim. SHA:
  `3C69949CB304BF495DD5A753BCA3DCC0FF5EF952D23559B6105E8874B3CDDF37`.
  Evidence: `refactor-configuration-owners/{recovery-resolved-mounts,mount-record-final}.{json,png}`.
  Parent operation-store checkpoint is `d1a3a59`. Only owned fixtures/configurations
  are changed; no user settings/Bin/unrelated program/account/install/registry/UAC/
  Linux permission/mount/disk action is selected; passive startup can list WSL.
  This does not establish delayed physical-device identity, arbitrary-writer CAS or
  power-loss durability. Update/launcher metadata, legacy history, the other tracked
  R3/Phase 4-5 seams and full workspace/system regression remain unfinished.

### Shared protected persistence service (complete)
- The existing generic JSON store and archive-first recovery now live in the
  headless `lucis-rover-services::persistence` library. The app keeps its existing
  internal forwarding path; store formats, errors, revisions, locking, publication
  and recovery ordering are unchanged. This provides one implementation for the
  following launcher/update metadata migration, not a second store.
- The new crate forbids unsafe code and has no egui dependency. Normal dependencies
  are Core/platform, serde/JSON and the existing BLAKE3; Ops/Windows are test-only.
  Windows-specific protected persistence is explicitly target-gated. The shared
  bounded-reader primitive moves to platform; Ops retains its public forwarding API.
  The lockfile adds only this local package/dependency edge; no versions change.
- All five moved files exactly match the declared visibility/import/forwarding
  transformation plus Rustfmt, including both unchanged regression files
  (`shared-persistence-source-proof`). All **108 selected cases** pass (89 app,
  four Ops and all fifteen moved store cases), with fmt, strict four-package
  all-target Clippy, app build and whitespace (`shared-persistence-gate`).
- Final native 16596 explicitly exits zero, preserves the fake mount record's
  identity/mode/restart uncertainty and both fixture hashes, and matches the prior
  scene with zero raw changes over 2,052,000 RGBA pixels, no masks/tolerances.
  The initial optional NumPy probe could not import that package; the existing
  Pillow-based method verifies alpha and raw bytes without adding dependencies.
  SHA: `3F0CAF3F9BE8E77424EB5EFF278379978E81D86A68AEEBFBE54E9FFBE506DF8B`.
  Evidence: `refactor-configuration-owners/{mount-record-shared-store,shared-store-pixels}.json`.
  Parent mount checkpoint is `8e06822`. No user/Bin/unrelated program/account/
  installation/registry/UAC/permission/mount/disk effect; passive startup can list WSL.
  The launcher does not consume the new store yet. Trust/versions corruption and
  publication adoption, broader optional service extraction, the remaining tracked
  R3/Phase 4-5 seams and full workspace/system regression remain unfinished.

### Protected update-key retirement (complete)
- `trust.json` now uses the shared bounded revisioned store. Existing malformed,
  incomplete, unsupported or pending-recovery input blocks update requests instead
  of resetting retired keys to zero. A genuinely missing file keeps the previous
  fresh-install zero-floor policy; direct root signatures remain valid above a
  release-key retirement floor. Signature/certification policy itself is unchanged.
- The shared service now exposes its thread-affine directory-write guard. Cooperating
  updaters acquire it before reading trust and retain it across verification,
  retirement acknowledgment and installation. Retirement can only raise the floor;
  failed writes stop installation, and an unconfirmed write is never called success.
  The existing snapshot checks still reject noncooperating changed inputs on write.
  This is not arbitrary namespace CAS or protection against external deletion/tampering.
- Three owned filesystem regressions cover strict preserved input, denied publication/
  retained pending floor/save-only retry and serialized competing retirements. All
  **57 selected cases** pass (42 app/fifteen shared-store), with fmt, strict app/
  services/launcher all-target Clippy, app build and whitespace
  (`update-trust-store-gate`). No original-source behavioral-red run is claimed.
- Native owned installed-layout replay 5028 explicitly exits zero. It reads a local
  manifest and visibly refuses unsupported trust without advertising/installing it.
  Exact trust/version/manifest/fixture hashes survive; no package is present and
  no downloads, staging or new version is created. No pixel-equivalence claim.
  SHA: `85F769FFCE57693E184903F77A86A976FC59856D67C7E2EB855AE7C9827103E8`.
  Evidence: `refactor-update-tasks/blocked-trust.{json,png}`.
  Parent shared-store checkpoint is `e95250b`. Only owned fixtures/injected effects;
  no host installation/update/registry/UAC/account/permission/Bin/disk/mount mutation;
  passive startup can list WSL. Launcher metadata, installer/backup/publication
  ownership, legacy history and all other tracked R3/Phase 4-5/final gates remain.

### Protected launcher version metadata (complete)
- The launcher and every app runtime consumer now retain a typed protected
  `versions.json` snapshot through selection and acknowledged publication. Silent
  default loads and fixed `versions.json.tmp` writes are removed. A missing file
  still initializes normally; malformed/incomplete/future/recovery data is kept
  with an explicit error. Valid JSON keeps the existing current/bad shape.
- Saved/requested names use the updater's existing single-component version
  validator before joining paths. Native-aware installed-version enumeration
  propagates read errors instead of claiming an empty installation. Failed startup
  is persisted before automatic fallback; an unacknowledged write stops and reports
  the failure instead of silently launching with unsaved rollback state.
- App housekeeping loads metadata before destructive legacy cleanup; install and
  switching retain their original loaded baseline instead of reopening it before
  save. Read/write conflicts keep the newer primary. The launcher library now
  forbids unsafe code; its existing native message box remains separate platform
  extraction work. Dependencies add only the two local platform/services edges.
- Three new owned store cases cover strict/recovery preservation, initialized/stale
  writers/legacy temporary input, and honest inventory/invalid selection failures.
  Two actual-launcher integration cases use only supervised fixture executables:
  failed-first-start fallback survives restart, corrupt metadata starts nothing,
  and denied rollback publication stops before launching the fallback.
  The child entrypoint is ignored except when explicitly supervised by those cases.
  All **64 selected cases pass / one supervised child entrypoint ignored**
  (42 app/fifteen shared-store/seven launcher), with fmt, strict three-package
  all-target Clippy, app/launcher builds and whitespace (`launcher-metadata-gate`).
  No original-source behavioral-red run or new full-workspace gate is claimed.
- Final native installed-layout apps 6272/11808 explicitly exit zero with visible
  versions/trust diagnostics. Exact metadata/manifest/fixture hashes survive; the
  versions failure also preserves both seeded downloads/partial-directory probes,
  proving invalid metadata stops before that legacy cleanup. No package is present,
  no new version/download output is created, and no pixel-equivalence is claimed.
  App SHA: `DC7F2D1D5FDD070A85210A96D183566A9A80E97BC37745B732538B5936D96A0C`;
  launcher: `2C8DA26DE47A767DE1438FB49F95B247B43A077448EE11197322BBB2586EB142`.
  Evidence: `refactor-update-tasks/blocked-{versions,trust}-launcher-store.{json,png}`.
  Parent trust checkpoint is `3c9af75`. Only owned processes/fixtures or injected
  effects; no host installation/update/registry/UAC/account/permission/Bin/disk/
  mount mutation; passive startup can list WSL.
  Installer JSON matches the retained schema, but its direct state writer,
  backup/restore and installer-file publication ownership remain R4 work.
  No arbitrary-writer CAS/power-loss guarantee; other tracked R3/Phase 4-5 and full
  workspace/system/regression gates remain unfinished.

### Document decoding integrity (complete)
- Corrupt ZIP members, malformed/unfinished document XML and PDF parse failures now
  return explicit errors rather than successful empty/partial extraction. Selected
  Office XML is limited to 1,024 parts and 64 MiB total decompressed bytes, with both
  advertised-size and actual bounded-read checks. Existing input/text-prefix limits
  remain; extraction is not full-document validation beyond the retained text prefix.
- PDF panic containment no longer replaces the process-global panic hook, avoiding
  cross-thread hook interference. Panic diagnostics reuse Core's safe payload formatter;
  this adds only one local dependency edge, with no package-version changes.
- Two new regressions first reproduced corrupt DOCX empty success and partial text
  from oversized XML (`document-decode-red`). The fixed tests also cover unfinished/
  mismatched XML, invalid PDF and aggregate oversized multi-part XML. The aggregate
  extension was added after the fix, not separately reproduced against old code.
  All **41 selected cases** pass (12 content/29 app), with formatting, strict
  content/app all-target Clippy, app build and whitespace (`document-decode-gate`).
- Native isolated indexed-search app 4136 explicitly exits zero, displays selected
  right.rs/132 B and the matching greeting snippet, writes both isolated index caches
  and preserves both exact fixture hashes. No pixel-equivalence or native corrupt-
  document diagnostic claim. SHA:
  `FD2A4C5D8D29B5985D1E060C2C243B5AD3EFBBD97E59A0AA7A5C7D3A2110F37F`.
  Evidence: `refactor-content-workers/document-decode{.png,-verification.json}`.
  Parent launcher checkpoint: `757f9ec`. Only owned fixtures/injected effects;
  no account/credential/Bin/unrelated program/install/registry/UAC/permission/
  mount/disk mutation; passive startup can list WSL.
  Shared native bounded source reads, failed-extraction index stamps/completeness,
  optional backend diagnostics, other tracked R3/Phase 4-5 and full workspace/
  system/regression gates remain unfinished.

### Shared document source integrity (complete)
- `services/documents` now owns native-aware snapshot opening, regular-file checks,
  metadata from that same opened file, bounded reads and cancellation checkpoints.
  Snippets, indexed-result enrichment, direct matching and content maintenance reuse
  it. The legacy silent/unbounded helper is removed. Source errors remain errors;
  genuine binary and oversized inputs have distinct typed outcomes.
- Existing policies remain: advanced matching keeps complete plain text within 8 MiB;
  known indexed/snippet formats keep their 2,000,000-byte text prefix/format bounds;
  unknown-extension snippets keep the bounded full-text fallback. A focused owned-file
  case verifies matches beyond the indexed prefix remain available to full-text reads.
  The original reader API still forwards with its existing Option contract.
- Toolbar content walks retain readable results while reporting bounded traversal/
  metadata/extraction errors through their existing terminal task result. Indexed
  enrichment records read failures in SearchReport. Index reads now use opened-file
  metadata and reject failed extraction before storing an empty successful stamp.
  Index failure currently stops explicitly; readable-prefix continuation/retry and
  honest coverage remain the next separate index-integrity item.
- Two actual reds reproduce a missed literal trailing-dot/space file match and a
  corrupt DOCX silently accepted as a completed toolbar search
  (`document-source-errors-red`). The native-folder case already passed before this
  change: it is a guard, not a bug-fix claim. Five new app cases/one library case
  verify these paths, policy preservation, byte-limit probing and error/binary/
  cancellation distinctions. All **47 selected cases** pass (34 app/13 content),
  with fmt, strict two-package all-target Clippy, app build/whitespace
  (`document-source-gate`). No dependency changes or new full-workspace claim.
- Native isolated app 5020 explicitly exits zero, preserves exact fixture hashes/
  both caches and displays indexed selected right.rs/132 B/matching greeting.
  Exactly 68 RGB pixels differ from the decoder capture, only the elapsed digit
  (7 versus 5 ms), inclusive bbox `[1607,1096,1614,1107]`; alpha/all other pixels
  match. No masks/tolerances/raw-zero claim or native error/quit interaction claim.
  SHA: `56E6BA92D35AA8CBC93ACACDEC19A515765389989CD79D58E1611A3E7274469E`.
  Evidence: `refactor-content-workers/document-source{.png,-verification.json}`.
  Decoder checkpoint: `1120ed6`. Only owned fixtures/injected effects; no user/
  account/credential/Bin/unrelated program/install/registry/UAC/permission/mount/
  disk mutation; passive startup can list WSL. Index stamps/completeness, optional
  backend diagnostics, other tracked R3/Phase 4-5 and full workspace/system/
  regression gates remain unfinished.

### Content-cache preservation (complete)
- Opening a failed, unsupported or foreign cache no longer recursively deletes it
  and retries as an empty success. Version/schema/state errors retain their input.
  Explicit Rebuild respects the live writer lock and can replace malformed state;
  unsupported versions/schemas still fail without deleting their files.
- State reads/encoding are bounded to 512 MiB, with bounded native-path keys,
  allocation checks and explicit count/length/UTF-8/NUL/duplicate/trailing-data
  validation. Unique atomic metadata publication preserves unrelated `state.tmp`
  collisions. This is not a transaction spanning Tantivy and the state file.
- Revised extraction starts in `content-v2`, derived from the shared cache version,
  rather than trusting earlier empty/partial extraction stamps. The legacy `content`
  directory is retained; no automatic old-cache cleanup/eviction is added.
  Only a local platform dependency edge changes; no package versions change.
- Three actual owned red cases reproduced destructive unsupported-version reset,
  malformed-state empty success and overwritten legacy staging collisions
  (`content-cache-safety-red`). Five added cases also verify malformed lengths/
  keys and writer-locked rebuild. Initial app failures needed failure-injection
  adaptation to the new publication boundary; the later misplaced test fixture
  was corrected before the final gate, not claimed as product red evidence.
  All **52 selected cases** (18 content/34 app), fmt, strict two-package all-target
  Clippy, app build and whitespace pass (`content-cache-safety-final-fixed-gate`).
- Final isolated native app 17872 explicitly exits zero, preserves exact fixture
  hashes/the seeded legacy cache probe, writes the new version-2 cache and displays
  indexed selected right.rs/132 B/matching greeting. Exactly 60 RGB pixels differ
  from the source checkpoint, only the elapsed digit (5 versus 3 ms), inclusive
  bbox `[1607,1096,1614,1107]`, max delta 138; alpha/all other pixels match.
  No masks/tolerances/raw-zero or native Rebuild/error interaction claim. SHA:
  `A92BCAA7D258BDB3C913E012D6594CD18AEC73646EBEFB9A0F35E268787AD1E3`.
  Evidence: `refactor-content-workers/cache-integrity-final{.png,-verification.json}`;
  parent source checkpoint: `4e33a55`. Owned/injected effects only; no user/
  account/credential/Bin/unrelated program/install/registry/UAC/permission/mount/
  disk mutation; passive startup can list WSL. Per-file index diagnostics/retry/
  completeness, optional backends, stamp freshness and all other tracked R3/
  Phase 4-5/full workspace/system/regression gates remain unfinished.

### Stored content-result integrity (complete)
- Matching-document collection now propagates stored-document read failures and
  missing/invalid paths through segment harvest/merge. It cannot silently return
  the readable subset as a successful complete query. Merged retained results
  stay bounded by the requested limit, without discarding other segment errors.
- The actual owned Tantivy red case returns only `owned.txt` despite another
  matching document without its stored path (`content-stored-path-red`).
  The fixed regression also covers empty/NUL paths; all **19 content cases**,
  formatting, strict content all-target Clippy and whitespace pass
  (`content-stored-path-gate`). Public search types/callers remain unchanged;
  no new app/full-workspace/native UI gate is claimed for this private collector
  fix. Parent cache checkpoint: `f558f61`.
  Per-file maintenance/retry/completeness, optional backend fallback, precise
  freshness and all other tracked R3/Phase 4-5/final gates remain incomplete.

### Content-pass supervision (complete)
- Per-file read/extraction/time failures now retain readable siblings, invalidate an
  obsolete cached body and publish bounded `Partial` diagnostics instead of losing
  the pass or recording an empty successful stamp. Only failed/changed/unknown-
  metadata sources are retried; partial passes retry at the existing ten-second
  maintenance interval. Store/commit failures still stop explicitly.
- Readiness retains the consumed name-index revision, including through commit,
  and rejects changed/loading/failed/diagnostic-bearing source snapshots. Name
  revisions publish under the data write lock. Incomplete source snapshots cannot
  prune cached paths as confirmed deletions. Content commits no longer schedule
  redundant diffs against themselves.
- Four actual owned reds reproduce discarded readable results, permanently stale
  unknown metadata, a changed source answered as complete and a pre-1970 timestamp
  silently stamped as complete (`content-pass-integrity-red`). Real repaired DOCX
  bytes recover on timed retry without rereading the successful sibling. The commit
  case also verifies a source changed during a pass cannot be acknowledged by its
  later finish. That extra assertion needed its test reader initialized like the
  production worker; its initial failure is not another product red.
- All **45 selected app cases**, fmt, strict app all-target Clippy/build/whitespace
  pass (`content-pass-integrity-gate`); the strengthened projection case and strict
  gate pass `content-pass-projection-fixed-gate`. No new full-workspace claim.
  Final native app 15836 exits zero with exact fixture hashes/legacy probe/caches
  and selected right.rs/132 B/greeting retained. Exactly 78 RGB elapsed-digit
  pixels differ (3 versus 4 ms), inclusive bbox `[1606,1096,1615,1107]`, max delta
  139; alpha/all other pixels match, no masks/tolerances/raw-zero claim.
  SHA: `E59F58D991ABA582F3B6810E75B16953071849B18C2552614DEA55087C8D08F7`.
  Evidence: `refactor-content-workers/pass-integrity{.png,-verification.json}`;
  parent collector checkpoint: `252361d`. Partial/error/quit UI is not native
  coverage. Owned/injected effects only; passive startup can list WSL.
  Restart consistency between Tantivy and metadata publication, query-scope/
  optional-backend completeness, precise stamps and all other tracked R3/
  Phase 4-5/full workspace/system/regression gates remain unfinished.

### Content commit/state restart identity (complete)
- Each Tantivy commit now carries the BLAKE3 digest of its exact bounded state
  bytes. Opening verifies that pair instead of treating valid-but-obsolete stamps
  as complete. Missing acknowledgment also fails for a committed empty index;
  genuinely new empty caches still initialize normally. Explicit Rebuild remains
  the recovery path, preserving input on ordinary open failure.
- The actual owned native sharing-denial red reproduces a durable clear followed
  by failed metadata publication, then accepted one-file stamps/zero documents
  (`content-commit-state-red`). The fixed case also covers a durable addition,
  exact old-byte preservation, explicit rebuild/reopen and missing metadata.
  Existing repeated-commit/merge/close/reopen cases pass with the digest.
- Cache generation is now `content-v3`; legacy `content`/`content-v2` stay intact.
  One existing workspace BLAKE3 dependency edge is added, without package-version
  changes. This detects a mismatched commit/state pair; it is not authentication,
  arbitrary namespace CAS, a whole-index transaction or a power-loss guarantee.
- All **65 selected cases** (20 content/45 app), fmt, strict two-package all-target
  Clippy, app build/whitespace pass (`content-commit-state-gate`).
  Native 9188 exits zero, preserves exact fixture hashes/both old-cache probes,
  publishes the version-3 state/digest and retains indexed right.rs/132 B/greeting.
  All **2,052,000 RGBA pixels match** the pass checkpoint, with zero tolerances/
  masks. No native failure/Rebuild/quit interaction claim. SHA:
  `47965C7BD96CE034A4B884433ECCCBB8E3AD7F4E82BAA782ABCC574FF7B818A4`.
  Evidence: `refactor-content-workers/commit-state{.png,-verification.json}`;
  parent pass checkpoint: `1695e14`. Owned/injected effects only; passive
  startup can list WSL. Query-scope/backend completeness, precise invalidation
  and all other tracked R3/Phase 4-5/full workspace/system gates remain open.

### Literal content coverage and optional-source diagnostics (complete)
- Token/prefix caches and optional native sources now supply bounded candidates,
  not proof of complete literal matches. Advanced search always applies its actual
  substring/phrase/regex/case/word and opened-file filters while walking the scope;
  hints prioritize folders within bounded path/count budgets. Toolbar candidates
  are freshly verified, shown only as partial, then replaced by the direct scan.
  Stale cached rows cannot survive a union into final results.
- Shared candidate orchestration distinguishes missing/loading/failed/cancelled
  Everything status/query outcomes. Source and candidate errors remain bounded,
  visible warnings alongside the direct fallback; actual document errors retain
  readable results without claiming successful completion. No live Everything
  index is needed by these regressions.
- Eight actual behavioral reds reproduce advanced unknown-extension, excluded-
  descendant, text-tail and mid-token misses plus a false phrase match, and toolbar
  failed-index abort/stale-hit/stale-union failures (`content-query-coverage-red`,
  `content-toolbar-coverage-red-fixed-fixture`). Added actual-source cases cover
  1,001 matches beyond a full hint batch, selection retention through held-worker
  refresh, candidate scope/junction guards and backend outcome/cancellation/budgets.
  Index-version churn coalesces behind an active read; explicit query/visibility
  changes remain replaceable.
- All **103 selected cases** (20 content/83 app) passed
  `content-query-coverage-gate`; its strict gate initially found two test-only/
  unused-helper lint issues. Both are fixed; the final affected **26 cases**, fmt,
  strict two-package all-target Clippy, app build and whitespace pass
  `content-query-coverage-final-gate`. Earlier fixture privacy/module placement and
  fallback-note wording mistakes were corrected, not extra product-red evidence.
- Native 10860 explicitly exits zero, preserves exact fixture hashes/both old-cache
  probes and the 157-byte committed state/acknowledgment, and retains selected
  right.rs/132 B/greeting. Exactly **1,640 RGB pixels** differ from `commit-state.png`,
  solely in the intentionally corrected source/elapsed footer, now "by scanning":
  bbox `[1539,1095,1753,1112)`, max delta 142. Alpha/every other pixel match; no
  masks/tolerances/raw-zero/error-or-quit-interaction claim. SHA:
  `1042AF5C86D7C6678639DE91D7133B3464B403F78F5125BD9249F9BB5C87635B`.
  Evidence: `refactor-content-workers/query-coverage-final.png` and
  `query-coverage-verification.json`; parent: `6cf74f3`.
- Correct literal recall can require a full scoped scan, intentionally trading
  indexed-only completion speed for accuracy. Toolbar previews stay accelerated;
  advanced hints only reorder traversal. Native path aliases are not a proven
  cross-source identity, so a full hint batch never authorizes early final results.
  Precise/scoped stamp invalidation and nested/unrelated live-refresh scoping are
  tracked separately; native protocol/row/resource auditing remains R4. Remaining
  R3/Phase 4-5/full workspace/system/regression gates are not complete. Owned/injected
  effects only; no user/admin/disk changes, while passive startup can list WSL.

### Scoped content stamp invalidation (complete)
- Two actual owned reds prove both same-size/same-second edits and exact-
  timestamp-preserving edits remained stale after the real watch-event/rescan
  adapter acknowledged a new revision (`content-watched-stamp-red`).
  Observed changed paths now override coarse stamp equality. Unrelated bodies
  are not reread; the regressions retain an exclusive unrelated-file lease.
- Name data, revision counters and bounded path history publish together under
  the data write lock. History retains at most 64 batches/10,000 paths/8 MiB
  encoded path bytes, with a similarly bounded pending-path payload. Replaced
  snapshots, missed history and overflow explicitly require full revalidation.
  New consumers retain relevant pre-rebuild events. Read/access-time events do
  not feed content-read loops; write-close and rescan signals remain meaningful.
- Same-stamp invalidations commit before body reads. A held commit-wake/Stop case
  verifies actual disk reopen with the unread stamp absent, then a fresh name/
  content owner recovers the current body. Poisoned history/pending locks are
  explicit errors. Cache v3/record layout/dependencies are unchanged; this is
  event-driven invalidation, not a claim of nanosecond stamps, offline metadata-
  preserving edit detection, immutable snapshots or filesystem transactions.
- All **66 distinct selected cases** pass: 33 service/name cases, 32 dependent
  search/snippet cases and the explicit owned 100k case. Formatting, strict
  index/content/app all-target Clippy, app build and whitespace pass
  (`content-watched-stamp-second-gate`, `content-watched-stamp-verified-gate`).
  The first gate's misplaced struct was an authored placement error, not another
  product red. The added large-corpus case is opt-in; unsafe/live ignored cases
  were not run.
- Actual retained 100,000-empty-file corpus: build 200 ms, cumulative cache
  priming through 3,112 ms, parent metadata rescan 398 ms, one watched-event
  refresh 12,250 ms including the maintenance wait, **one body read**, not
  100,000. Source files are read-only and retained for final regression. This is
  one local debug observation, not an end-to-end/CI latency threshold or a claim
  that the parent metadata rescan is constant-time.
- Native 15668 explicitly exits zero, preserves exact fixture hashes/legacy
  probes, and retains selected right.rs/132 B/greeting. Exactly **858 RGB pixels**
  change only in elapsed footer text, 7 versus 10 ms, bbox
  `[1550,1095,1729,1108)`, max delta 140. Alpha/every other pixel match; no
  masks/tolerances/raw-zero/error-or-quit-interaction claim. Decoded cache stamps
  are identical; independent HashMap encoding order changes raw state bytes and
  their correctly paired acknowledgment. SHA:
  `423CBE092D8882B4F13D018C9ADDC484D85D8A26A359FC9174E1EEA38103F293`.
  Evidence: `refactor-content-workers/watched-stamps-final.png` and
  `watched-stamps-verification.json`; parent: `2c3e9c6`.
- Scoped toolbar live refresh is next: use these paths for nested/excluded-folder
  changes without unrelated global full scans, including name-owner replacement.
  Other tracked R3/Phase 4-5/full workspace/system/regression gates remain open.
  Owned/injected effects only; no user/admin/disk changes, while passive startup
  can list WSL.

### Scoped live content-query refresh (complete)
- Two actual source/watch reds reproduce stale completed results after a nested
  excluded-folder edit and reused revisions from different recreated name owners
  (`content-query-scopes-red`). Shared bounded path history now covers name changes
  and durable content commits; checked process-global epochs cannot silently reuse
  a different snapshot's identity. History gaps/overflow/rebuilds remain conservative.
- Related nested edits refresh actual direct results, including content-excluded
  folders. Unrelated name/content changes do not restart whole-folder scans.
  Relevant version churn coalesces behind actual-live reads, preserving selection;
  pending refreshes do not repeatedly clone history. Nonblocking history reads
  retry busy locks; tracking errors are explicit and retain a conservative retry.
  Switching to tag searches clears obsolete content terms.
- Opened-file native link counts preserve global fallback for hard links and
  uncertain metadata. An actual red against the intermediate scoped implementation
  proved external hard-link edits could otherwise be missed with the cache disabled
  (`content-query-scopes-alias-red`). Final scans retain alias/incomplete-read facts;
  busy requests cannot prematurely acknowledge unrelated versions. Unknown/reparse
  roots and unmapped/relative/reparse event-parent scopes also require full refresh.
  The event-parent guard is conservative coverage, not another original-source red.
- All **127 distinct selected cases** pass: 95 app, 31 platform filesystem and the
  explicit owned 100k case. The final event-parent guard passes all **56 affected
  app cases / one opt-in ignored**, fmt, strict app all-target Clippy/build/whitespace
  (`content-query-scopes-final-gate`); earlier expanded platform/content/app strict
  gates pass. No new full-app/full-workspace result is claimed.
  Retained 100k observation: build 187 ms, cumulative prime 3,046 ms, parent metadata
  rescan 395 ms, refresh 11,926 ms including maintenance wait, **one body read**.
  This local debug sample predates only the final event-parent guard, not a latency
  threshold or constant-time metadata-rescan claim; the source corpus is retained.
- Final native 17384/2904 explicitly exit zero and remain responsive at five seconds.
  Independent captures show zero matches initially, then body.txt/target/45 B after
  a five-second edit, without F5/repeated query and with zero content-cache segments.
  Headless actual-source cases isolate policy; native capture is integration, not
  instrumented exact query-completion timing. Exact temporary sources are cleaned
  nonrecursively. Ordinary native 8680 exits zero, preserves fixtures/legacy probes/
  current cache and selected right.rs/132 B/greeting. Exactly **849 RGB pixels**
  change only in elapsed footer text, 10 versus 6 ms, bbox
  `[1550,1095,1729,1108)`, max delta 140; alpha/every other pixel match, no masks/
  tolerances/raw-zero claim. All three final screenshots are visually verified.
  SHA: `7B949EABAB8024BA9830A728CB9D1EE16BE2CD8789F1FF8E8141FD0BD6CF1074`.
  Evidence: `refactor-content-workers/query-scopes-verification.json`; parent
  `5ff7b96`. No dependency/cache-format changes. Path payload bounds are not hard
  RSS bounds; arbitrary physical/provider alias identity, offline edit detection
  and immutable snapshots remain unclaimed. Unix code was not executed here.
- This completes the tracked content-read integrity family. Symbolic-link/legacy
  history, update publication/store bypasses, remaining platform/provider work,
  Phase 5 and full workspace/system/regression gates remain unfinished. Only
  owned/injected effects; no user/admin/disk changes, while startup can list WSL.

### Everything query framing and reply ownership (complete)
- Three actual protocol reds reproduce a native UTF-16 name becoming its different
  display alias, acceptance of a missing terminator, and loss of valid pre-epoch
  FILETIMEs (`everything-protocol-red`). Native names/dates now survive; malformed
  headers/counts/fields/table offsets/strings/nulls/relative or escaping paths fail
  explicitly before result allocation. The official SDK layout/terminators and
  potentially different returned sort are verified, not guessed.
- Incoming copies are capped at 64 MiB, results at 1,000 and native query/path
  lengths at 32,767 UTF-16 units. Copy allocation failures/panics are explicit.
  Checked nonreused per-query IDs, receiver correlation and a first-frame policy
  reject stale/duplicate replies. This is correlation, not sender authentication.
  Owned reply windows/slots survive completion/cancellation/unwind, cleanup errors
  are retained, and the bounded message pump checks cancellation without draining
  unrelated windows. The shared class intentionally lasts for the process.
- Six new/all **19 selected cases pass / one live-index case ignored**, with fmt,
  strict app all-target Clippy/build/whitespace (`everything-protocol-checked-gate`).
  Owned real windows exercise actual synchronous WM_COPYDATA delivery and successful
  creation/destruction. Oversize-pointer rejection and copy panic use bounded direct
  callback/injected cases, not a live server or original-source abort/OOM experiment.
  The first implementation's class-inspection module mismatch and the new native
  test's optional-argument compilation issue were corrected, not extra product reds.
- No live Everything database/user index is queried; its ignored test now requires
  an explicitly supplied owned indexed root before native dispatch. No UI-equivalence/
  full-app/workspace claim or host/account/admin/disk changes. Payload bounds are not
  hard RSS or instant interruption guarantees. SDK SHA:
  `F5716D9513CCE6B462B5170A0A2E7E081E191D9BCAC6774F5DECC061497DF443`.
  Evidence: `refactor-native-search/everything-verification.json`; parent `e034c48`.
  Windows Search row/path/metadata/resource handling and native extraction are next;
  other remaining Phase 3-5/full workspace/system/regression gates remain unfinished.

### Windows Search typed rows and resource ownership (complete)
- Five actual red cases reproduce received UTF-16 becoming a different display
  alias, relative-path acceptance, failed attributes becoming ordinary visible
  files, missing GetData diagnostics and omitted accessor release after a fetch
  failure (`winsearch-rows-red`). The parsing seam retains the original behavior
  before those tests; these are not compilation-only or inferred failures.
- Fixed, consumer-owned WSTR/UI4/UI8 bindings replace provider-allocated VARIANT
  payloads. Checked byte lengths, statuses, terminators, embedded NUL, absolute
  paths and parent components preserve received native units or reject the row
  explicitly; null sizes remain legitimate unknown metadata. Partially failed
  native GetData calls cannot leave BSTR/VARIANT allocations for the consumer.
- Owned data-source, accessor and row-batch guards attempt explicit cleanup on
  early returns and unwind. Normal cleanup failures retain readable results and
  bounded diagnostics; failed setup combines its original and cleanup errors.
  Returned counts/pointers are checked before slicing, and foreign row pointers
  are never dereferenced or guessed freeable. A broken provider's unconfirmed
  cleanup is explicit, not a claim that arbitrary native failures can be repaired.
- Fetch/data warnings, missing EOF, late failures and metadata errors are not
  silent completion. Cancellation is checked between rows and retained at EOF;
  actual fetched handles are released even when the remaining batch is skipped.
  At most 2,000 native rows are consumed, 1,000 matches/12 diagnostics retained,
  and each path buffer has 32,768 UTF-16 slots including its terminator. SQL TOP
  and the row budget share one cap; reaching it stays truncated even with EOF.
  Native SQL rejects NUL and more than 65,536 UTF-16 units before source creation.
  These are transport/work bounds, not hard RSS or instant COM cancellation.
- Thirteen new cases include actual owned COM interface calls and a fixture
  provider that writes through the supplied binding offsets, not a replacement
  application decoder. Readable siblings survive failed rows; malformed binding/
  count/pointer and release cases, endless discarded rows, EOF/cancellation and
  initialization cleanup are covered. Date filters read actual owned trailing-
  dot/space files rather than their ordinary aliases, report a missing file,
  preserve both byte streams and assert exact nonrecursive fixture cleanup.
- All **53 selected cases pass / two live-index cases ignored**
  (`winsearch-rows-verified-gate`). Its one test-only slice-size lint was corrected;
  final **15 Windows Search cases pass / one live-index case ignored**, formatting,
  strict app all-target Clippy, app build and whitespace pass
  (`winsearch-rows-final-gate`). No dependencies, formats or package versions change.
  Evidence: `refactor-native-search/winsearch-verification.json`; parent `84c01ef`.
- No live SystemIndex/Everything query, user data/admin/disk action or new UI/
  full-app/workspace equivalence is claimed. Native provider integration remains
  opt-in with an explicitly owned indexed root. Query-root/provider identity,
  native extraction, other tracked Phase 3-5 and full workspace/system/regression
  gates remain unfinished.

### Native search platform boundary (complete)
- The verified Everything IPC transport and Windows Search COM/SCM adapters now
  live in `lucis-rover-platform::search`. Their app facades forbid unsafe code.
  Everything scope construction and Windows Search SQL, scope, filtering, result
  projection and retained-diagnostic limits remain application policy.
- A synchronous native row sink preserves encounter ordering across transport
  and application metadata diagnostics, without buffering a second result set.
  Consumers can stop at the existing match limit; all fetched rows/accessors
  still release, and cleanup diagnostics remain observable after stopping.
  The native work cap is shared with application SQL TOP. Owned COM fixtures
  move with the adapter; literal-file date filtering stays with app policy.
- Six source comparisons against `7005e2b` verify unchanged Everything transport
  after declared visibility/scope/live-test/comment relocation, its scope and
  opt-in live test, Windows SQL/scope helpers, native resource guards and result
  policy after explicit sink-control-flow/report-borrow adaptation.
  SQL/scope strings are now computed before native apartment setup; these pure
  computations do not add filesystem/service calls.
- Three added cases cover stop/cleanup, application filtering/native flags and
  the 1,000-match limit. Strengthened owned-file coverage verifies metadata/native
  diagnostic encounter order and the shared twelve-message cap. No live index
  is needed. All **57 selected cases pass / two live-index cases ignored**:
  23 isolated platform and 34 dependent app cases. Formatting, isolated strict
  platform all-target Clippy, strict app all-target Clippy, app build and
  whitespace checks pass (`search-extraction-final-gate`).
- Only Windows binding features and a direct test dependency on the already
  resolved `windows-core 0.101.0` are added; no package version changes. The first
  lint pass identified one moved test's misplaced safety comment, now corrected.
  The first source-proof script omitted the declared report-borrow adaptation;
  its corrected six comparisons pass (`search-extraction-source-proof-final`).
  Neither is an original-source behavioral-red claim.
- Evidence: `refactor-native-search/extraction-verification.json`; parent
  `7005e2b`. No live index, user data/admin/disk action or new UI/full-app/
  workspace equivalence claim. Remaining platform extraction, provider/native
  root identity, other Phase 3-5 and full workspace/system/regression gates
  remain unfinished.

### Windows environment platform boundary (complete)
- The existing drive/WSL discovery, extension registration, environment dialogs
  and shell/terminal launch wrappers now live in platform's `desktop` adapter.
  The app facade forbids unsafe code and retains app-specific update-aware
  executable selection and its original error before elevated dispatch.
- Every moved function body matches `371cb1a` after the declared import/signature/
  launch-target split, safety comments and Rustfmt (`desktop-extraction-source-proof`).
  Existing discovery, fallback, argument and COM policies deliberately remain;
  this move is not a fix for their separately tracked diagnostics, native-path
  or asynchronous-shell compatibility gaps.
- All **25 selected app cases pass**: nineteen Places/storage and six actual
  external-launch owner cases. Formatting, isolated strict platform all-target
  Clippy, strict app all-target Clippy, app build and whitespace pass
  (`desktop-extraction-gate`, `desktop-extraction-launch-gate`).
  Only the existing Windows Diagnostics/Debug binding feature is declared in
  platform; package versions and lockfile are unchanged.
- Evidence: `refactor-platform/desktop-verification.json`; parent `371cb1a`.
  Tests use injected accepted effects; no actual shell association/terminal/UAC,
  discovery/registry mutation or new native UI/full-app/workspace claim.
  Symbolic-link producer compatibility remains open: the documented handle-based
  reparse operation requires privilege, whereas CreateSymbolicLinkW also supports
  Developer Mode but returns no producer handle. Do not silently drop that
  existing support or adopt an object merely by reopening its pathname.
  Remaining platform/provider/identity, Phase 3-5 and final gates are unfinished.

### WSL location captions (complete)
- An actual regression against the existing This PC caption implementation returned
  an empty string for `\\wsl.localhost\Ubuntu-24.04`: a UNC share root has no
  `file_name`. The shared presentation helper now uses the existing WSL display
  parser; This PC and the sidebar show the distribution name consistently.
  Navigation still retains the original native `PathBuf`, not the display text.
- The regression covers localhost/legacy/extended UNC roots and a trailing
  separator. All **eleven selected cases pass** (four app/seven Core path),
  with formatting, strict app all-target Clippy, app build and whitespace
  (`wsl-places-caption-red`, `wsl-places-caption-gate`).
- Parent: `e210981`. No live WSL invocation, native UI/pixel-equivalence or full
  workspace claim. Native discovery diagnostics remain the separate open Places
  adapter work; other pending Phase 3-5/final gates are not declared complete.

### Native Places discovery diagnostics (complete)
- Drive and WSL reads now return typed partial discovery reports instead of
  discarding native failures. Readable facts/siblings remain available; Places
  retains bounded diagnostics in its existing persistent sidebar/This PC Retry
  presentation. Existing coalescing, actual-exit and prior-snapshot-on-task-failure
  behavior is unchanged.
- Missing optional WSL registry/provider roots differ from access/enumeration
  failures. Registry value, iteration and close failures survive; a failed value
  does not hide readable later registrations. Empty optical/removable media
  remains normal, while unexpected volume/free-space failures are explicit.
- Native WSL names survive registry/UNC union, sorting and ASCII-insensitive
  deduplication without reconstructing paths from lossy display strings.
  Invalid/escaping/NUL share names are rejected explicitly. Reads are bounded
  to 4,096 entries per source, 64 KiB per registry value, 8 MiB of retained
  name bytes and twelve diagnostics plus an omission notice per report.
  Cancellation checkpoints surround native calls; executing calls are not
  claimed forcibly interruptible.
- Thirteen new platform cases and one app partial-result/Retry case pass.
  All **35 distinct selected cases pass** (thirteen isolated platform, five
  app Places/caption, seventeen dependent storage), with formatting, isolated
  strict platform/app all-target Clippy, app build and whitespace
  (`places-discovery-targeted-gate`, `places-discovery-strict-gate`,
  `places-discovery-final-gate`). The initial byte-array Clippy correction
  is not behavioral-red evidence. No dependency/version changes.
- Evidence: `refactor-platform/places-verification.json`; parent `4b3e7a0`.
  Tests inject registry/drive/UNC sources: no live discovery, registry mutation,
  WSL invocation, mount/disk change or new native UI/full-app/workspace claim.
  Blank captions were fixed separately in `4b3e7a0`. Other remaining
  platform/provider/identity, Phase 3-5 and final regression gates are unfinished.

### Native appearance platform boundary (complete)
- Read-only Windows accent/app-mode discovery and native DWM backdrop/frame
  decoration now live in platform's renderer-independent `appearance` adapter.
  The accent and chrome UI modules forbid unsafe code; they retain RGB-to-egui
  conversion and exhaustive Settings-to-native backdrop projection.
- All four native bodies, the unchanged chrome painter/input prefix and both
  presentation projections match `21e8f14` after the declared imports/types/
  safety comments/RGB adaptation. Existing optional-accent, app-mode and
  older-Windows best-effort DWM fallbacks are deliberately unchanged.
  Seven source checks pass (`appearance-extraction-source-proof`).
- All **seven selected theme/Settings cases pass**, with formatting, isolated
  strict platform/app all-target Clippy, app build and whitespace
  (`appearance-extraction-gate`). Platform declares the already-used DWM/
  Controls binding features; no package versions or lockfile change.
- Evidence: `refactor-platform/appearance-verification.json`; parent `21e8f14`.
  No new host registry write, native window/material activation, pixel-equivalence
  or full-app/workspace claim. Remaining platform extraction, provider/identity,
  Phase 3-5 and full workspace/system/regression gates remain unfinished.

### Native drag platform boundary (complete)
- OLE drag transport/PIDL ownership and native pointer/window sampling now live
  in platform. The drag view forbids unsafe code and retains egui coordinates/
  modifiers, scripted-input policy, transfer/refusal behavior and painting.
- Six source comparisons against `ed027b6` preserve transport/cleanup, native
  sampling conditions, modifier projection and the view/controller/painter
  bodies (`dragdrop-extraction-source-proof`). The existing Explorer-style
  drop-policy regression passes, with formatting, isolated strict platform/app
  all-target Clippy, app build and whitespace (`dragdrop-extraction-gate`).
  Existing OLE/input/Shell Common binding features only; no versions/lockfile change.
- Evidence: `refactor-platform/dragdrop-verification.json`. No actual native
  drag/drop, clipboard, association, pointer injection or UI-equivalence claim.
  Existing shell path preparation is deliberately unchanged by this move;
  checked NUL/literal-name targets are the next separately tracked fix.
  Other native lifetime/identity, Phase 3-5 and full workspace/system gates remain.

### Outgoing shell drag path protection (complete)
- Two actual owned shell-item preparation regressions resolved a NUL-suffixed
  input to its truncated alias and a literal trailing-dot/space parent to the
  different trimmed parent's path (`dragdrop-shell-paths-red`). Neither probe
  starts an OLE drag or changes the clipboard.
- Drag preparation and shell images now share checked native shell-path
  preparation. Embedded NUL is rejected; known literal device/dot/space names
  fail explicitly instead of delegating the alias. Built-in operations remain
  available for these names. Existing image fallback wording is preserved.
  Original PIDLs and their array remain owned through dispatch, including
  partial-parse cleanup.
- A positive native case verifies ordinary/explicitly extended/unpaired-UTF-16
  names and a distinct U+FFFD display alias against actual file identities.
  Three added cases/all **fourteen selected cases pass** (six isolated platform,
  seven Core path, one app drop policy), with formatting, isolated strict
  platform/app all-target Clippy, app build and whitespace
  (`dragdrop-shell-paths-final-gate`). Shared owned fixtures fail on unsuccessful
  normal cleanup; the final six native cases/Clippy pass and no fixture roots
  remain (`dragdrop-shell-paths-cleanup-gate`).
- Evidence: `refactor-platform/dragdrop-paths-verification.json`; parent `df3261d`.
  No actual native drag/drop, clipboard, association, external application,
  user data or new UI/full-app/workspace claim. These checks are not a physical
  identity guarantee across delayed external effects. Other launch/menu paths,
  native lifetime/identity, Phase 3-5 and full workspace/system gates remain.

### Native elevated launch arguments (complete)
- Three actual parameter-preparation reds reproduced `C:\` becoming `C:`,
  unpaired UTF-16 becoming a display alias, and accepted embedded NUL
  (`native-elevation-paths-red-compiled`). No administrator process was started.
- Shared checked Windows argument encoding now retains roots, trailing slashes,
  empty arguments and native units, escaping only argument delimiters. Native
  `CommandLineToArgvW` verifies the result. NUL and over-limit parameter lines
  fail explicitly; the final Windows process limit also includes its executable.
  Elevated executable names use the existing checked shell-path guard.
- The receiving app now keeps native OS arguments even while checking its
  diagnostic flag; the preceding UTF-8 argument lookup could panic before the
  existing native-path branch. Diagnostic output also uses native path preparation.
  Existing root/quoted-input compatibility and dispatch policy remain.
- Five new cases/all **nineteen selected cases pass** (thirteen platform/six
  app launch-owner), formatting, isolated strict platform/app all-target Clippy,
  app build and whitespace (`native-elevation-paths-gate`,
  `native-elevation-startup-gate`, `native-elevation-launch-owner-gate`).
  An initial misplaced test utility was corrected before the compiled reds;
  that compile failure is not behavioral evidence.
- Native app 16920 exits zero, displays `native-only.txt`/21 B rather than the
  different display alias, and persists the exact native UTF-16 folder.
  Both owned files retain their bytes and exact nonrecursive cleanup passes.
  Evidence: `refactor-platform/elevation-paths-verification.json` and
  `elevation-startup.png`; parent `19b1806`. Binary SHA:
  `FBACC31D98EC12BE903706D6F4B1495F491BF1C68A1295BBFD6C5F8F4C8E718E`.
  No UAC/elevation, association, terminal, Explorer reveal, diagnostic dump or
  full-workspace claim. Passive startup can list WSL; its native error 64 is
  explicitly visible. Shell COM/lifetime, remaining native paths/identity and
  Phase 3-5/full workspace/system/regression gates remain unfinished.

### External terminal path preparation (complete)
- Three actual reds reproduced stripped extended namespaces, accepted native
  paths that Windows Terminal's UTF-8 CLI cannot represent, and curly-quote
  folder names breaking PowerShell source (`native-terminal-paths-red`).
  The PowerShell probe runs the actual no-profile interpreter in a bounded
  private job, with a stub `Set-Location`; it never navigates the filesystem.
- Side-effect-free builders preserve native namespace prefixes and existing
  WSL distribution/folder/semicolon behavior. NUL and unrepresentable UTF-16
  stop explicitly before dispatch. Ordinary root arguments no longer need
  the old slash/dot workaround; standard process quoting handles them.
  Windows Terminal's upstream UTF-8 conversion and delimiter handling are
  verified at `44c28f8a0315dbb53ebd0ff4358ba1f59ab1b11f`.
- PowerShell receives its literal folder through a command-local environment
  value, not generated source. Actual argument receipts preserve ASCII/
  typographic quotes, spaces and metacharacters. Host environment and existing
  interactive profile policy are unchanged. If both launchers fail, both
  errors survive; normal Windows Terminal-to-PowerShell/WSL fallback remains.
- Four new cases/all **23 selected cases pass** (seventeen platform/six app
  launch-owner), formatting, isolated strict platform/app all-target Clippy,
  app build and whitespace (`native-terminal-paths-gate`).
  Evidence: `refactor-platform/terminal-paths-verification.json`;
  parent `56f5107`. No interactive terminal/profile, actual WSL, association,
  UAC, user files, new native UI or full-workspace test was invoked.
  This does not prove external programs honor every namespace or retain a
  delayed object identity. Explorer/menu paths, shell lifetime and remaining
  Phase 3-5/full workspace/system/regression gates remain unfinished.

### Native Explorer selection (complete)
- Explorer reveal now uses checked owned native item identifiers instead of lossy
  `/select` command text. Shared PIDL ownership covers partial native failures and
  outgoing drag; the potentially blocking selection runs through accepted launch
  ownership rather than the UI thread.
- Two new native cases resolve actual owned file identities for ordinary, comma,
  extended and unpaired-UTF-16 names, distinguish the display alias, and reject
  NUL/literal-parent aliases before selection. All **23 selected cases** pass
  (seventeen platform/six launch-owner), with formatting, isolated strict
  platform/app all-target Clippy, app build and whitespace checks
  (`native-explorer-selection-final-gate`).
- Initial test-helper placement was a compile issue, not behavioral-red evidence.
  Selection is injected: no actual Explorer window/verb/association/clipboard/drag/
  UAC, delayed physical-object lease, native UI or full-workspace claim.
  Evidence: `refactor-platform/explorer-selection-verification.json`; parent
  `bd536ad`. Menu paths/targets, shell lifetime and remaining Phase 3-5/final
  workspace/system/regression gates remain unfinished.

### Original intercepted menu targets (complete)
- The seven generic intercepted shell commands now retain native target paths and
  their original navigation folder. App dispatch checks both before using existing
  commands/admission/Undo; a changed folder/selection is explicitly rejected instead
  of acting on unrelated data. Card targets not represented by the active file-list
  selection direct the user to reopen the menu in that list. Explicit folder Open
  already carries its own path.
- Three added cases and **fourteen selected cases pass / one real-clipboard case
  ignored**, with formatting, strict app all-target Clippy, build and whitespace
  (`shell-original-target-gate`). Immutable replies, destination/selection changes
  and distinct native/display aliases are covered. No original-source behavioral-red,
  actual menu/clipboard/mutation/association/Properties/UAC, physical-object lease,
  native UI or full-workspace claim.
  Evidence: `refactor-platform/shell-original-target-verification.json`; parent
  `4e5d1e5`. Native menu input/resources, COM/dialog lifetime and other Phase 3-5/
  final workspace/system/regression gates remain unfinished.

### Balanced native file dispatch (complete)
- Default-file verbs and administrator relaunch now share checked ShellExecuteExW
  preparation, balanced STA ownership and `SEE_MASK_NOASYNC` file-dispatch completion.
  NUL/literal-parent aliases fail before dispatch. Only native `ERROR_CANCELLED`
  means declined elevation; access denied is an explicit error, not cancellation.
- Three added cases/all **24 selected cases** pass (eighteen platform/six accepted
  launches), with formatting, isolated strict platform/app all-target Clippy,
  app build and whitespace (`desktop-dispatch-lifetime-final-gate`). Injected
  native calls verify exact UTF-16 inputs/flags and success/error/cancel COM balance;
  incompatible MTA initialization cannot be ignored. The initial outdated HRESULT
  constructor was a corrected binding compile issue, not behavioral-red evidence.
- No real association/verb/UAC/Properties/Explorer/terminal dispatch or native UI/
  full-workspace claim. File-dispatch completion is not launched-app, URI/namespace
  or arbitrary-extension completion. Evidence:
  `refactor-platform/desktop-dispatch-verification.json`; parent `10622b3`.
  Menu native input/resources/thread lifetime, bookmark activation and remaining
  Phase 3-5/full workspace/system/regression gates stay unfinished.

### Owned native window input (complete)
- The native subclass now lives in platform behind a non-Send window-lifetime
  registration. Invalid/wrong-thread/duplicate installation fails explicitly;
  actual callback failures cannot unwind through Windows. Exact callback-data
  ownership survives reentrancy, window destruction and explicit removal.
  Failed removal retains data with a diagnostic rather than risking a stale pointer.
  App retains the guard, reports failures and keeps its unsafe-free egui adapter.
- Two new platform cases and **ten selected cases pass / one real-clipboard case
  ignored**, with formatting, isolated strict platform/app all-target Clippy,
  build and whitespace (`window-input-boundary-gate`). A bounded owned child uses
  real private windows/synthetic notices and asserts exact reference release;
  original key/modifier policy is covered without global input/clipboard changes.
- Four native apps (13264/4004/5364/4792) exit zero, preserve fixture hashes and
  assert persisted F6/Close-Reopen/cycle/Go-to actions. Both tab scenes are raw-zero
  over 2,052,000 RGBA pixels. Dual-pane has 13,727 sidebar-content differences;
  Go-to has 14,814 sidebar pixels plus 83 elapsed-digit pixels (3 versus 0 ms).
  Alpha/every other pixel matches the older resources reference, with no masks/
  tolerances/recaptures or full-image equality claim for those two scenes.
  SHA: `2B52F3E3174EADBE7F63A2A784ACE070C00729E4223FBC0193DBDC5B70CE5751`.
  Evidence: `refactor-platform/window-input-verification.json`; parent `67df2da`.
  No physical keyboard/clipboard/drag/association/admin/device mutation or full
  workspace claim; passive startup can list WSL. Menu input/resources/thread
  lifetime, other Phase 3-5/final workspace/system gates remain unfinished.

### Checked native menu inputs and resources (complete)
- The native factory now shares checked, owned PIDLs with drag/Explorer adapters.
  Menu/folder/item interfaces, identifiers and balanced thread COM initialization
  have one ordered owner. Selected/background paths and invocation directories
  retain native UTF-16; empty selections, NUL and normalization-sensitive literal
  names fail explicitly instead of dispatching against an alias.
- Generic interception still retains original targets. Folder-Open inspection
  now uses native-aware metadata and reports inspection failures, rather than
  silently falling through to an unrelated shell action. Explicit verb strings
  must be nonempty ASCII without NUL.
- Three added cases/all **31 selected cases pass / one real-clipboard case
  ignored**, with formatting, isolated strict platform/app all-target Clippy,
  app build and whitespace (`native-menu-input-gate`). Actual owned PIDLs resolve
  to the original native/extended-file identities, distinct from display aliases;
  literal-parent and NUL requests fail without touching either file.
  Evidence: `refactor-platform/menu-input-verification.json`; parent `9037681`.
  No actual menu/verb/clipboard/association/Properties/UI/full-workspace claim.
  Native thread-reference/dialog lifetime, bookmark activation and remaining
  Phase 3-5/full workspace/system/regression gates remain unfinished.

### Native shell reference and window lifetime (complete)
- The owned STA now publishes a checked shell thread reference before native requests.
  Normal stop, cancellation, dispatch/callback failure and lost notifications stop new
  dispatch without abandoning creating-thread windows or cooperating native references.
  Bounded message batches keep those windows responsive until actual release; normal
  close then clears the thread slot and balances COM. Keep running retains the old host.
- Platform owns stable native counter storage and refuses an existing/replaced slot.
  Exceptional teardown retains unconfirmed native storage with an explicit diagnostic.
  Only the exact host and the OS-reported per-thread IME window are excluded from
  nonchild-window retention; no class-name/visibility guesses or foreign-thread closes.
  The first private probe exposed IME infrastructure in enumeration, not a product red.
- Returned dispatch remains visibly busy while native lifetime is retained. The quit
  dialog reports retained reference/window counts or the persistent compatibility error.
  Native wait failures retain pumping instead of tearing down an active apartment.
- Five new cases/all **40 selected cases pass / one real-clipboard case ignored**,
  formatting, isolated strict platform/app all-target Clippy, build and whitespace pass
  (`native-shell-lifetime-final-gate`). Actual native publication/fetch/release counters
  are 1/2/0. Six bounded child scenarios independently retain references/windows across
  Stop, cancellation and injected dispatch panic, then assert actual thread completion.
  A separate bounded child creates/queries/releases real selected/background menus
  without showing/invoking them, retaining exact owned file bytes.
- Microsoft shell-reference/EnumThreadWindows/IME contracts and exact evidence:
  `refactor-platform/shell-lifetime-verification.json`; parent `d27c4a2`.
  This supports cooperating references and creating-thread windows, not arbitrary
  noncooperating extensions, external dialogs/processes/services or cloud upload flushing.
  No actual menu/Properties/association/clipboard/UAC invocation or full-workspace/native
  UI claim. Remaining platform extraction, bookmark activation and other Phase 3-5/
  final workspace/system/regression gates are unfinished.

### Native shell host platform extraction (complete)
- The native STA host, menus, verbs, input preparation and lifetime pumping now live
  in `lucis-rover-platform::shell_menu`. The app facade forbids unsafe code and maps
  the seven native actions exhaustively to the original commands; request ownership,
  reply ordering, original targets and shutdown waiting remain feature-owned.
- Source comparisons against `d6478d8` preserve native host/menu/invocation bodies,
  all four moved native regressions/helpers and request labels after the declared
  cross-crate adaptations and Rustfmt. An explicit development-only `test-support`
  feature preserves real private-host probes without a production callback API.
  The existing real-clipboard test stays ignored, with an exclusive fixture and
  balanced platform OLE helper. No package versions or lockfile changed.
- All **40 selected cases pass / one real-clipboard case ignored** (29 platform,
  eleven app), formatting, isolated strict default/all-feature platform and app
  all-target Clippy, app build and whitespace pass (`native-shell-extraction-gate`,
  `native-shell-extraction-final-gate`). A moved test's safety-comment placement
  was corrected before the final gate; this was not a behavioral regression.
- Four isolated native apps explicitly exit zero (5220/17232/18404/14928), preserve
  both fixture hashes and assert persisted F6/Close-Reopen/cycle/Go-to actions.
  Dual-pane and both tab scenes are raw-zero over 2,052,000 RGBA pixels each.
  Go to folder differs only in 85 elapsed-digit RGB pixels, end-exclusive bbox
  `[1733,1111,1742,1123)`, max delta 105; alpha/all other pixels match. No masks,
  tolerances, recaptures or full-image Go-to equality claim.
  App SHA: `AC695B336AE2B56BB07DBC8D2B5150DFF1DF272C57F680A995F5AE9EC9E2A8CE`.
  Evidence: `refactor-platform/shell-extraction-verification.json`; parent `d6478d8`.
  No actual menu/verb/clipboard/association/Properties/UAC/arbitrary-extension or
  full-workspace guarantee. Passive startup can list WSL. Bookmark activation,
  remaining native adapters and other Phase 3-5/final gates remain unfinished.

### Unicode path scheme classification (complete)
- An actual Core regression reproduced a panic for `C:\` followed by a folder
  emoji: the FTP detector sliced UTF-8 at byte six before proving an ASCII prefix.
  Prefix comparison now uses bytes while retaining the original case-insensitive
  scheme/nonempty-address policy. Native Unicode navigation input stays unchanged.
- The new regression covers short multibyte drive/UNC names, ordinary FTP Unicode
  suffixes and incomplete schemes. All **eight Core path cases** pass, formatting,
  strict Core all-target Clippy and whitespace pass (`native-path-ftp-red`,
  `native-path-ftp-gate`). No native UI/full-app/workspace claim.
  Parent shell extraction: `30b994f`. Bookmark metadata and the broader provider/
  native-identity, Phase 3-5/final gates remain incomplete.

### Native bookmark activation metadata (complete)
- Bookmark activation inspects the actual native path, not a trailing-dot/space
  alias. Missing/unreadable/NUL paths now produce a notification without launching
  or silently navigating. This PC, Network, server pages and FTP addresses retain
  their existing routing without filesystem inspection.
- Two actual owned regressions reproduce the previous literal-file misclassification
  and suppressed missing-target error. Three added cases cover original files versus
  different-kind display aliases, native UTF-16, directory aliases, inspection errors
  and virtual pages. All **17 selected app cases** pass, formatting, strict app
  all-target Clippy/build/whitespace pass (`native-bookmark-metadata-red`,
  `native-bookmark-metadata-final-gate`). An intermediate simultaneous test-directory
  name collision was corrected with a local atomic sequence, not a product fix.
  Core's eight path cases passed the immediately preceding classification gate.
- Native shell path/input work is complete within the checked adapter contracts;
  unsupported shell literal names fail explicitly rather than selecting aliases.
  No actual association/menu/FTP/network/clipboard/UAC/UI/full-workspace or delayed
  physical-object guarantee is claimed. Parent: `871a01d`. Remaining platform/
  provider/identity/store, Phase 5 and final system/regression gates remain open.

### Native media platform extraction (complete)
- PDF WinRT/Direct2D rendering and Windows property-store reads now live in
  `lucis-rover-platform::media`. The app facade forbids unsafe code and retains
  exact extension selection/thumbnail adaptation. Software WARP rendering,
  scoped MTA use, output types, labels and optional-handler behavior are unchanged.
- Source comparisons against `31a1b12` preserve all native media bodies after
  declared imports/public visibility/safety comments and Rustfmt; all three retained
  app policy/thumbnail functions are identical. Existing PDF/WAV tests moved with
  the implementation and now use exclusive asserted-cleanup platform fixtures.
  The existing workspace image dependency and Windows media binding features are
  declared by platform; no versions or resolved packages change.
- All **19 selected cases pass** (five platform/fourteen app), formatting, isolated
  strict platform/app all-target Clippy/build/whitespace pass
  (`native-media-extraction-gate`). Actual owned PDF rendering returns one
  400 x 600 opaque-white page; the owned WAV retains its one-second Duration.
  Evidence: `refactor-platform/media-extraction-verification.json`.
  No new native UI/pixel-comparison/full-workspace, handler-wide or arbitrary
  extension guarantee. Remaining native adapters, clipboard integrity, provider/
  object/store work, Phase 5 and final workspace/system/regression are unfinished.

### Native clipboard integrity and platform boundary (complete)
- Clipboard publication now requires the live non-NULL main window on its creating
  thread. Microsoft documents that the old NULL-owner/EmptyClipboard combination
  prevents SetClipboardData from succeeding. Both native allocations are prepared
  before clearing; each transfers ownership only after its own successful publication.
  Same-thread open/lock guards retain explicit close/unlock diagnostics through errors
  and unwinding. Native zero-success GlobalFree/GlobalUnlock contracts are preserved.
- An actual old-encoder regression accepted an embedded NUL that could encode another
  absolute filename. Checked CF_HDROP encoding now preserves native UTF-16/literal
  paths while rejecting NUL, relative names and resource-limit violations. Bounded
  Unicode/ANSI list, text and effect decoding reports malformed input explicitly,
  instead of scanning outside the allocation or silently returning an empty clipboard.
  Limits are 64 MiB per file format, 8 MiB text, 100,000 files and 32,767 path units.
- Accepted Cut jobs retain the clipboard sequence captured under the read lock.
  Only complete confirmed transfers can clear that same sequence under a new lock;
  skipped/cancelled/uncertain work and newer clipboard contents are retained.
  Restored queues have no stale clipboard token. Paste/link/terminal callers surface
  actual read failures; clear failures warn without discarding confirmed history.
- All **27 selected cases pass / two ignored** (ten platform/seventeen app),
  formatting, isolated strict default/all-feature platform and app all-target Clippy,
  app build and whitespace pass (`native-clipboard-integrity-gate`,
  `native-clipboard-default-feature-gate`). Ten native-format/ownership cases and
  the headless incomplete-transfer regression are new. The first platform lint
  failures were import/chunk-iterator development issues, not behavioral-red evidence.
  Evidence: `refactor-platform/clipboard-integrity-verification.json`; parent `a6331d0`.
  Existing Windows binding features only; no package/version/lockfile changes.
- Tests use private allocations, injected publication/clear callbacks and an invisible
  owned window; none opens, reads or mutates the shared real clipboard. Real Explorer
  clipboard/drag interoperability and native paste UI are not claimed. No new native
  screenshot/full-workspace/final-system gate. Remaining Properties/recycle/storage
  adapters, provider/object/store work, Phase 5 and final regression are unfinished.

### Native volume helper platform extraction (complete)
- Volume roots/IDs, available space, fixed-drive classification and long-name
  expansion now live in `platform::fs::volume`. App `winops` retains Ops/recycle
  composition and forwarding, and now forbids unsafe code.
- All six moved native/helper bodies match `553508e` after declared visibility/name,
  safety comments, blank-line normalization and Rustfmt. Existing optional failures,
  the legacy volume-ID fallback and name-expansion policies remain unchanged;
  this is not a new provider/native-identity or error-integrity guarantee.
- All **28 selected cases pass / three ignored**, formatting, isolated strict
  platform/app all-target Clippy/build/whitespace pass
  (`native-volume-extraction-gate`). Existing cases include actual owned same-volume
  IDs/native-name expansion, protected copy/move/history and Properties facts.
  The initial proof retained comment-removal blank lines; correcting that comparison
  yields all six matches, without changing production code.
  Evidence: `refactor-platform/volume-extraction-verification.json`.
  No dependency changes, new UI/full-workspace/system gate, real Bin operation or
  user-program termination. Remaining Properties/recycle/storage adapters and other
  tracked Phase 3-5/final workspace/system/regression work remain incomplete.

### Native Properties platform extraction (complete)
- Native file/allocation IDs, reparse tags, streams, owners, cluster/allocated-size
  queries and attribute/Unblock adapters now live in `platform::fs::properties`.
  The app facade forbids unsafe code; WSL/Ops composition, folder traversal,
  progress, target navigation and presentation remain app-owned.
- Eight native bodies/blocks, both declared app projections, six retained app
  collection/navigation/diagnostic bodies and all attribute constants match
  `cfed368` after imports/public visibility, existing osfs expansion, comments
  and Rustfmt. Optional native facts, estimation/fallback policy and strings
  are preserved. This extraction does not establish delayed edit-target guards
  or comprehensive optional-native-fact diagnostics.
- All **16 selected cases pass**, formatting, isolated strict platform/app
  all-target Clippy/build/whitespace pass (`native-properties-extraction-gate`).
  Existing actual owned-file cases retain hard-link/stream/size/owner facts,
  attribute/Unblock results, unchanged file bytes and read/edit lifecycles.
  Evidence: `refactor-platform/properties-extraction-verification.json`.
  No dependency changes, new UI/full-workspace/system gate, real WSL permission
  commands or live user-file changes. Recycle/storage extraction, object/provider/
  store work, Phase 5 and final workspace/system/regression remain unfinished.

### Shared native filesystem I/O (complete)
- The existing `osfs` wrappers now have one implementation in
  `platform::fs::osfs`, which forbids unsafe code. Ops keeps its compatible
  forwarding module and four original regressions; native Properties reuses
  the same wrappers. Native recycle extraction can now reuse this policy without
  importing Ops or duplicating path preparation.
- Production source is identical after its crate-relative import/unsafe prohibition,
  and all four retained test bodies match after an explicit PathBuf import.
  All **47 selected cases pass / three ignored** (four Ops/43 app), formatting,
  isolated strict platform and Ops/app all-target Clippy/build/whitespace pass
  (`native-filesystem-io-extraction-gate`). Actual owned native names, device/long
  paths, bounded reads, fake-Bin callbacks, protected operations and native facts
  retain their previous results. No dependency or persistence-format changes.
  Evidence: `refactor-platform/filesystem-io-extraction-verification.json`;
  parent `2bac4f3`.
  No real Bin/user-program/WSL permission mutation or new UI/full-workspace/final
  system claim. Recycle receipt/record/native-boundary extraction is next;
  other tracked Phase 3-5/final workspace/system/regression work remains unfinished.

### Shared recycle receipts and native record codec (complete)
- Portable Ticket/TrashReceipt/TrashError contracts now live in
  `platform::fs::recycle`; the original Ops paths remain compatible reexports.
  Windows `$I` encoding, bounded reading and parsing live in its `record` module,
  with app forwarding. Platform can now own native recycle transport without
  depending on Ops or changing operation/history JSON.
- Ticket and all receipt declarations/implementations, plus all three codec
  bodies, match `4de286b` after declared imports/visibility and Rustfmt.
  All **59 selected cases pass / three ignored** (50 app/nine Ops), including
  owned fake-Bin callbacks, native record round trips, operation/history and
  scan-accounting consumers. Formatting, isolated strict platform and Ops/app
  all-target Clippy, app build and whitespace pass
  (`native-recycle-contract-extraction-gate`, `native-recycle-contract-final-gate`).
  An unused test-only forwarding import was removed after the first strict gate;
  no behavioral correction or new regression case was required for this extraction.
  Evidence: `refactor-platform/recycle-contract-extraction-verification.json`.
  No dependency/format changes, real Bin operation, shared clipboard access,
  new UI/full-workspace/final-system claim. Native recycle/storage adapters
  and other tracked Phase 3-5/final workspace/system work remain unfinished.

### Native recycle callback platform boundary (complete)
- Correlated `IFileOperation` transport, callback state and receipt verification
  now live in `platform::fs::recycle::shell`. The unsafe-free app facade injects
  its existing direct-path adapter; platform has no Ops/app dependency.
  All native production source matches `9681a72` after the declared public
  signatures/direct callback, preserving flags, COM policy and partial/uncertain
  receipts. The existing windows-core dependency moves from test-only to normal
  Windows use for the production COM implementation macro; no versions change.
- All fifteen moved native regressions/helpers match after shared imports,
  exclusive platform fixtures and splitting the single app scan-accounting
  assertion into its existing headless uncertainty test. The native case still
  verifies both requested and expanded aliases for mutated/unmutated failures.
  No production test API or reverse app dependency was introduced.
- All **59 selected cases pass / three ignored** (fifteen platform/35 app/nine
  Ops), formatting, isolated strict platform and Ops/app all-target Clippy,
  app build and whitespace pass (`native-recycle-boundary-gate`).
  Evidence: `refactor-platform/recycle-boundary-verification.json`.
  Tests use our sink, real owned shell-item objects and fake-Bin files only;
  no real `PerformOperations`, shared clipboard, user-program termination,
  native UI/full-workspace/final-system claim. Storage and remaining native
  boundaries, other Phase 3-5 items and final regression remain incomplete.

### Native storage buffer integrity (complete)
- An actual supplied-buffer red reproduces checked-build overflow in the native
  record reader. Checked slice ranges now reject overflow/truncation before
  copying POD records. Both IOCTL response paths bound returned byte counts to
  their initialized allocations; property-query encoding initializes the entire
  native record, including padding, instead of exposing Rust struct padding.
- Three added cases/all **six selected cases pass**, formatting, strict app
  all-target Clippy/build/whitespace pass (`native-storage-range-red`,
  `native-storage-buffer-integrity-gate`). Existing health precedence and mount
  projection cases retain their behavior. Evidence:
  `refactor-platform/storage-buffer-integrity-verification.json`; parent `7fc23a0`.
  Tests use supplied bytes only; no hardware/SMART/eject/mount/admin query or
  native UI/full-workspace/system gate. Optional native diagnostics, delayed
  device identity and extraction remain separate unfinished work.

### Native storage extraction and app unsafe prohibition (complete)
- Inventory, WMI, device/volume/mapping, SMART and eject adapters now live in
  `platform::storage`, with an unsafe-free app facade. App-wide
  `#![forbid(unsafe_code)]` is enforced, including its tests. That gate exposed
  two remaining real native sites: storage drive-mask rendering and cloud's
  WinFsp registry lookup. Both are now platform-owned too, not dismissed as
  comment/string matches. The unused final app string facade is removed.
- One shared native drive-mask primitive retains all four consumers' existing
  zero/error/order policies. Whole storage production/all three test bodies,
  WinFsp lookup, storage letter projection and both other mask consumers match
  `551d638` after declared imports/forwarding/safety comments and Rustfmt.
  Existing optional/error/lossy-native-name policies and WMI lifetime limitations
  are intentionally unchanged; diagnostics/device-identity fixes remain open.
- All **35 selected cases pass** (eleven platform/24 app), formatting, isolated
  strict platform and app all-target Clippy/build/whitespace pass
  (`native-storage-extraction-verified-gate`,
  `native-storage-extraction-strict-gate`). The source-proof UTF-8 setting and one
  multiline safety-comment placement were corrected before the final gate.
  One acyclic platform-to-pure-storage dependency and three existing Windows
  binding features are added; Cargo.lock changes only that local dependency edge.
  Evidence: `refactor-platform/storage-extraction-verification.json`.
  No live device/WMI/SMART/eject/mount/registry query or new native UI/system gate
  was run by these cases. Helper/index/launcher still contain native unsafe sites;
  app prohibition is not a workspace-wide claim. Other Phase 3-5/final work remains.

### Native index transport platform boundary (complete)
- Raw NTFS batch transport, fixed-drive discovery and worker priority now live
  in platform. Index retains its record model, decoder, hierarchy and helper
  wire format; a synchronous batch callback returns its continuation cursor.
  Index/library tests enforce `#![forbid(unsafe_code)]` and the direct Windows
  dependency is replaced by the existing local platform crate.
- Native transport, discovery and priority bodies are source-verified against
  `1c6cb40` after declared consumer/import/shared-mask adaptations. Index record,
  decoder, wire and existing tests remain unchanged. The supervised child test
  reuses the already shared no-window constant.
- All **37 selected cases pass** (eighteen index/nine helper/ten app), formatting,
  isolated strict platform and selected index/helper/app all-target Clippy,
  app/helper builds and whitespace pass (`native-index-extraction-gate`).
  Cargo.lock changes only the index dependency edge; versions/formats are unchanged.
  Evidence: `refactor-platform/index-extraction-verification.json`.
  The existing index suite does execute read-only logical-drive discovery and
  lowers owned reader-thread priority. No administrator MFT enumeration, physical
  disk/SMART/eject/mount mutation, native UI or final workspace/system claim.
  Native response/record completeness and optional-discovery diagnostics remain
  separate integrity/provider work. Helper/launcher native boundaries and other
  remaining Phase 3-5/final gates are unfinished.

### Workspace native unsafe isolation (complete)
- Helper disk/volume validation and mount-point adapters now live in platform's
  `storage/admin`; the helper retains its protocol, PowerShell/WSL policy and
  dispatch. Existing storage handle/read/string primitives are reused, including
  the system-disk guard consumed by `diskadmin`. The mount-validator case moves
  unchanged. The production synchronous pipe client replaces the test-only client
  in the existing private-pipe cases; its checked input also rejects NUL aliases.
- Launcher warning presentation shares the existing platform message-box adapter,
  preserving title, warning flags, logging and quiet mode. No real message box is
  displayed. Twelve non-platform binary/library roots now forbid unsafe. The
  workspace denies unsafe for auxiliary targets too, with the one explicit
  Windows-platform exception; platform still denies undocumented unsafe blocks.
- Ten moved native/validation bodies and 21 retained helper bodies are source-
  verified against `26601fd`. Native pipe flags/handle/error behavior, launcher
  outside-message code and the shared message body match after declared seams.
  The existing SystemInformation feature moves to platform; Cargo.lock only drops
  the helper's direct Windows edge. No package versions or persistence formats change.
- Formatting, isolated strict platform and full all-target workspace Clippy, all
  **1,127 runnable workspace cases / nine ignored**, app/helper/launcher builds
  and whitespace pass (`workspace-native-isolation-gate`). This includes
  **692 app cases / eight ignored**, 177 platform cases and supervised actual
  launcher rollback/metadata cases; the targeted pipe/helper/launcher gate passes
  22 cases / one ignored. The initial generic-borrow lint and proof-script comment
  normalization are corrected, not original-product behavioral-red evidence.
  Evidence: `refactor-platform/{verify-helper-boundaries.py,native-isolation-workspace.log,workspace-isolation-verification.json}`.
- This completes R4's unsafe-boundary extraction, not storage/provider/target
  integrity or the final system gate. Owned native/process/filesystem fixtures
  and read-only logical-drive discovery execute; real Bin/shared clipboard,
  account/credential, installer/UAC, mount/eject/disk/registry mutations and new
  native UI are not exercised. Response integrity, other remaining Phase 3-5
  work and final full system/regression checks remain tracked separately.

### Protected installer version selection (complete)
- Inno Setup no longer overwrites `versions.json` or clears every failed version.
  Its post-install step calls the launcher's headless
  `--select-installed-version <version>` path and rejects startup/nonzero failures.
  Selection uses the existing typed/revisioned store and version validator,
  requires the app executable to exist and clears only that version's failure.
  Normal launcher argument forwarding/rollback remain unchanged.
- Corrupt/unsupported/recovery/locked inputs retain their bytes. Missing, extra,
  escaping and uninstalled arguments cannot save a choice or start an app.
  The headless path emits explicit stderr and does not create/truncate the
  ordinary launcher log. This protects metadata; it is not transactional rollback
  of the installer's preceding file-copy stage.
- Two new actual-launcher cases plus existing rollback/store cases and twelve
  updater regressions pass: **21 selected / one supervised entrypoint ignored**,
  formatting, strict launcher/app all-target Clippy, launcher build and whitespace.
  Gates: `installer-version-store-gate`, `installer-version-store-app-gate`.
  The existing per-user Inno Setup compiler successfully compiles the full script
  with two owned launcher stand-in payloads (`installer-version-store-script-gate`);
  the generated installer is **not executed**, and exact fixture files are cleaned.
  Evidence: `refactor-update-tasks/installer-version-store-verification.json`.
  No host installation, optional component, registry/UAC/account/mount/disk/Bin
  action is run. Native-isolation checkpoint is `d421211`; final workspace/system,
  backup/restore/publication ownership and other remaining Phase 3-5 work stay open.

### Exact-byte protected JSON resolution (complete)
- Shared recovery now accepts bounded, validated JSON bytes without reserialization.
  The existing archive/revision/object guards and typed-resolution behavior remain;
  formatting-sensitive source hashes survive configuration snapshot restoration.
- Two focused owned-file regressions cover exact original-object archival, native
  UTF-16 names/display-alias preservation, selected bytes, reopen/baseline compatibility
  and subsequent recovery hashes. Invalid/oversized selections leave reviewed inputs
  and the directory unchanged.
- All **26 selected cases pass / one supervised entrypoint ignored** (seventeen
  shared-store/nine launcher cases), formatting, strict services/launcher/app all-target
  Clippy and whitespace pass (`exact-json-resolution-gate`). The added reopen assertion
  also passes the focused services gate. No production restore caller adopts the API
  yet; this is the prerequisite for protected version configuration snapshots.
  Installer selection is committed as `6599355`. Backup/restore, update publication
  and the remaining Phase 3-5/final workspace/system gates stay open.

### Protected version configuration snapshots (complete)
- A reusable headless service now owns bounded exact-byte/native-name snapshots,
  archived replacement, cooperating configuration locks and durable restore requests.
  Legacy loose JSON backups/empty markers remain supported. Existing backups/current
  inputs are preserved; recovery archives are not recursively backed up, and pending
  recovery bytes retain their whitespace-sensitive source hashes.
- The selected snapshot lives in its request, independently of later backups. All
  selected JSON is checked before current configuration changes. Started state
  precedes effects; ordinary partial failures checkpoint confirmed counts, while
  unwinding/crashes retain a conservative started barrier. No automatic data replay.
  Counts checkpoint once per outcome instead of rewriting the full embedded payload
  after each restored file. Bounds/format/partial-effect limits are in `UPDATES.md`.
- Startup failures remain persistent in Updates, with accepted **Retry restore and
  restart** / **Keep current settings** choices. Cancellation archives exact requests,
  never reverses confirmed configuration data. Known choices survive later inventory/
  task errors, normal close waits for actual exit, and app update/startup housekeeping
  requests pause until resolution. Update Everything cannot bypass that pause.
- Nine new service/two owner cases cover exact native/recovery bytes/object archives,
  legacy inputs, changed-backup retry, invalid/oversized inputs, directory-lock waiting,
  partial errors/unwinding, cancellation and actual-exit/late-failure ownership.
  All **40 distinct selected cases pass** (26 services/14 app updater), formatting,
  strict services/launcher/app all-target Clippy, app/launcher builds and whitespace.
  Final affected 23-case gate: `configuration-snapshot-final-ui-gate`; full services:
  `configuration-snapshot-final-build-gate`. The initial visibility/import and archive-
  category test assertions were development corrections, not original-product red cases.
- Final native apps **10788/3228/17092 exit zero** and assert actual legacy startup
  restoration, restored Settings loading, exact old/current proof bytes, paused-request
  non-replay and actual **Keep current settings** cancellation with exact request archival.
  Protected trust/version/backup/two-file hashes survive. Controls are visually verified;
  no pixel-equivalence or native Retry/restart/pending-choice quit claim.
  SHA: `F8A1D6D42AFD3797AF6D69CE81A10E20C92A73C6B5C1288EEE71AA850846623E`.
  Evidence: `refactor-update-tasks/native-config-restore-{success-final,paused-filtered-final,cancel-final}.{json,png}`.
  All effects use owned files/injected outcomes; no real clipboard/Bin/account/credential/
  installer/UAC/registry/mount/disk mutation. Passive startup can request read-only WSL list.
  One existing base64 dependency edge, no version changes. Exact-byte prerequisite is
  `ce79e1f`; arbitrary namespace CAS/power-loss safety, update package publication/cleanup,
  other Phase 3-5 and full workspace/final system/regression gates remain unfinished.

### Creator-bound directory publication prerequisite (complete)
- The existing platform publication seam now accepts ordinary creator-owned directories
  only with no replacement. It renames the original creation handle, never a later occupant
  of the staging pathname. Regular-file publication/replacement and reparse rejection retain
  their existing policy; directory collisions and NUL destinations cannot overwrite inputs.
- Two actual owned regressions fail against the old file-only guard and pass with the
  change, asserting directory/child identities, bytes, native UTF-16 names/display aliases,
  staging replacement, post-publication child creation and empty-only cleanup.
  The first fixture compile attempt had a borrowed temporary; it is not behavioral evidence.
  All **68 selected cases pass** (nine platform/26 services/33 app archive+persistence), fmt,
  strict platform/services/launcher/app all-target Clippy and whitespace pass
  (`created-directory-publication-behavioral-red`, `created-directory-publication-gate`).
  No new native UI/full-workspace/final-system or arbitrary namespace/power-loss claim.
  Snapshot checkpoint: `3e4cc40`. Update package/publication/cleanup adoption and all other
  tracked Phase 3-5/final gates remain incomplete.

### Headless update artifact service prerequisite (complete; app adoption pending)
- Shared services now separate artifact metadata/guarded reads, package publication and
  receipt-based cleanup. Creator handles record actual native identities before writes;
  exact completed-body hashes and bounded revisioned receipts survive interruption.
  Child creator handles close before original-handle no-replace directory publication.
  Final producer/body/parent checks precede successful handoff. Late receipt failure keeps
  the published folder and explicit uncertainty instead of rolling back completed data.
- Existing version destinations, unknown download/partial names, native display aliases,
  replaced roots/children, changed bodies and foreign contents are preserved. Cleanup
  never recursively deletes a pathname. Lost post-publication acknowledgment cannot
  make a completed version look like disposable staging. Invalid metadata/ZIP names/
  CRC/expanded sizes fail explicitly, preserving existing inputs.
- Resource bounds: 512 MiB package, 2 GiB/file, 4 GiB expanded, 4,096 output entries,
  128 receipts/8,192 tracked entries and 4 MiB receipt JSON. The unchanged version-name
  validator is shared with the launcher on every target; native publication remains
  Windows-gated. Only the existing Zip dependency edge is added, without version changes.
- Eleven new actual owned cases and **60 selected cases pass / one child entrypoint ignored**
  (37 services/nine launcher/fourteen app updater), fmt, strict platform/services/launcher/
  app all-target Clippy and whitespace (`update-artifact-modular-service-gate`).
  Early read-only-parent/child-writer sharing mistakes were corrected. A development
  fixture panic aborted its own test process; both exact retained fixture roots were
  inspected and cleaned, and the fixture now joins owners before assertions and avoids
  double-panic cleanup. None is claimed as original-product behavioral-red evidence.
- This is a service prerequisite, not updater adoption or a new native UI/full-workspace/
  final-system claim. Installed-version cleanup requires caller-held lifecycle guards;
  live-version exclusion/retirement must be completed before production adoption.
  Legacy app download/extraction/pruning bypasses, remaining R3/Phase 4-5 and final
  workspace/system/regression gates are still unfinished.

### Live installed-version retirement protection (complete)
- The signed package's lifecycle document supplies a no-write shared runtime lease.
  App and helper retain the same installed-layout policy and process-lifetime guard,
  before configuration or pipe work. The launcher duplicates actual file/directory
  leases into its original suspended child before entry execution; launcher exit or
  an old healthy marker cannot release the child's protection early.
- Guarded pruning excludes running/selected versions and preserves legacy/unreceipted
  packages. Exclusive retirement verifies the original directory, lifecycle identity
  and original app body before touching helpers. Durable receipt intent precedes the
  retired marker; synced marker bytes precede payload cleanup. Late direct startup
  refuses retirement, and interrupted cleanup resumes even with no remaining EXE.
  Small retired marker directories, foreign downloads/partial folders and edited or
  untracked contents remain. Cleanup diagnostics reach the existing owned updater FIFO.
- Seven new runnable service cases, three launcher integration cases and one shared
  entrypoint case cover multiple readers, changed inputs, legacy packages, actual
  owned child exit/handoff, partial retirement and no-write startup. The strengthened
  pruning case holds a helper across EXE removal, then resumes independently of the
  installed-version enumeration/retention count.
  All **104 selected cases pass / two supervised entrypoints ignored** (44 services,
  thirteen launcher, fourteen app updater, 25 platform process, eight helper), formatting,
  strict five-package all-target Clippy, app/helper/launcher builds and whitespace
  (`update-retirement-entrypoints-verified-gate`).
- Initial nested test placement, intentional child-discard lint, read-only fixture
  teardown and ZIP-name ordering were corrected before the final gate. One earlier
  pruning fixture failed during receipt publication with Windows error 5; the isolated
  case and full final gate pass, but its original blocker is unestablished. A version-
  specific failure diagnostic is retained for final regression; no transient-access
  fix is claimed. Release staging's actual lifecycle expression and three-entry ZIP
  contract are checked without release signing, download or installer execution.
- Native installed app **3424 exits zero**, with actual exact-byte startup restoration,
  restored Settings loading and unchanged lifecycle/trust/version/backup/fixture hashes.
  The intended Updates presentation is visually verified, without pixel-equivalence,
  real helper/UAC or pending-retirement native UI claims. App SHA:
  `B233A3E0DB3D6C47EC75FE641B849764DFDDDC7D6157B646F49DCAC5206733B4`.
  Evidence: `refactor-update-tasks/retirement-entrypoints-final-gate.log` and
  `native-config-restore-success-retirement.{json,png}`. Only owned processes/files or
  injected effects; no shared clipboard/Bin/account/credential/installer/registry/
  mount/disk mutation. Passive startup can request read-only WSL list.
  Existing local launcher/Zip dependency edges only, unchanged versions.
  This is cooperating-client lifecycle safety, not arbitrary local tampering/namespace
  CAS, power-loss, legacy-cleaner or external-descendant guarantees. Artifact checkpoint:
  `dc3a990`. Production download/extraction adoption, other R3/Phase 4-5 and full
  workspace/final system/regression gates remain unfinished.

### Bounded producer-owned update delivery (complete)
- Production manifest/package reads now adopt native bounded snapshots and raw in-memory
  curl capture. Curl configuration, URL globbing, writable downloads and non-HTTP(S)
  redirects are disabled. Up to three fresh captures share the original deadline, avoiding
  partial-stdout concatenation; unconfirmed capture errors are not replayed. Limits are
  16 MiB per manifest/API response and 512 MiB per compressed package.
- Signature/key-retirement policy remains. Verified packages now use the shared creator-
  bound staged publication/receipt service, never deterministic extraction, recursive
  replacement or download deletion. Existing version entries are rejected before package
  reads. Backup/selection failures retain published bytes, report the actual stage and
  refresh installed rows; returned errors retain failed inventory diagnostics too.
  Cleanup notes remain visible in Updates after later checks instead of only a toast.
- Two actual owned behavioral reds reproduced old-code foreign-version replacement and
  download destruction. Five signed publication, three transport and two owner regressions
  cover competing destinations, backup/selection failure, native aliases, bounded input,
  binary retries and retained diagnostics. All **81 selected cases pass / two supervised
  entrypoints ignored** (24 app updater, 44 services, thirteen launcher). The final
  24 app cases, formatting, strict three-package all-target Clippy, app build and whitespace
  pass `update-publication-adoption-strict-gate`. The obsolete text-runner forwarding import
  is removed. An initial malformed test insertion is corrected, not behavioral-red evidence.
- Four actual installed-layout apps **17524/17328/8536/12760 exit zero**. Both baseline
  runs assert exact configuration restoration and restored Settings. Signed automatic
  publication selects 0.2.0, preserves all three exact payloads, acknowledges producer/
  lifecycle receipts and backs up configuration. The competing existing-version run
  preserves all foreign data and exact version selection, with a persistent visible error.
  Both retain seeded download/partial probes, trust/lifecycle/source/fixture hashes and
  create no backend configuration. Stand-in app/helper bytes are never executed and no
  Restart action is submitted. The intended Updates states are visually verified, without
  pixel-equivalence or native backup-failure/pending-quit claims. App SHA:
  `3AB313E4EDA609CF99EB64F62C9BD422397B0C802E2824CD2D79F558A2032CDE`.
- Evidence: `refactor-update-tasks/publication-adoption-{red,gate,strict-gate}.log`,
  `capture-publication.ps1` and `native-publication-{success,existing}.{json,png}`.
  Only owned files/processes, injected outcomes and an exclusive loopback curl source;
  no external download, user signing key, installer/UAC, credential/account, shared
  clipboard/Bin, registry/mount/disk mutation. Passive startup can list WSL.
  No new dependencies/versions or namespace-CAS/power-loss/tampering guarantee.
  Parent lifecycle checkpoint: `2b2334f`. Startup health-marker protection is next;
  other R3/Phase 4-5 and full workspace/final system/regression gates remain unfinished.

### Protected startup health acknowledgment (complete)
- The shared update service now owns `.started-ok` validation and no-replace creation.
  Safe platform child metadata/create APIs operate relative to actual retained ordinary
  directories, with checked single components and no reparse traversal. Empty legacy
  markers remain valid without a write; foreign/nonempty/hard-linked data stays untouched.
  Actual creator handles are never synthesized from a later pathname lookup.
- Launcher health reads are explicit Results. Invalid markers stop before dispatch,
  failure bookkeeping or fallback. Late inspection/original-process polling uncertainty
  retains the original app and does not mark its version failed. Confirmed early-exit
  rollback, healthy-marker handoff and the 45-second slow-start allowance remain.
  The app routes third-frame acknowledgment failure into persistent Updates state and
  its notice path; later check/Keep running cannot erase it.
- Two actual owned behavioral reds reproduced data truncation (ordinary and hard-linked
  targets) and acceptance/dispatch with a nonempty health file. The native-parent test
  already passed unchanged code and remains a guard, not a bug-fix claim.
  Eight added cases cover original-directory replacement, live creator metadata,
  native names, legacy read-only leases, reparse markers/version roots, concurrent
  windows, launcher refusal and retained diagnostics. All **154 selected cases pass /
  two supervised entrypoints ignored** (49 platform filesystem, 47 services, sixteen
  launcher, 42 app update/archive), formatting, strict four-package all-target Clippy,
  app/launcher builds and whitespace (`update-health-marker-gate`).
- Three actual installed apps **14644/18008/2800 exit zero**. Initial startup asserts
  exact configuration restoration and creates an empty acknowledgment. Foreign marker
  bytes remain exact with the persistent error visibly rendered. A legacy empty marker
  held deny-write/delete throughout the last app is accepted without errors or rewriting.
  Trust/version/lifecycle/proof/two-file hashes survive and no backend config is created.
  No pixel-equivalence, pending-quit, live UAC/helper/hardware or corruption-repair claim.
  App SHA: `2B9B178A43B9DC80187C44BA2FC56496C66E7432E8E2294353F54CC0660A226D`.
  Evidence: `refactor-update-tasks/health-marker-{red,gate}.log`,
  `capture-health-marker.ps1` and `native-health-marker-{foreign,legacy-empty}.{json,png}`.
- Only owned files/processes/junctions and injected outcomes; no user credential/account,
  external download, installer/UAC, shared clipboard/Bin, registry/mount/disk mutation.
  Passive startup can list WSL. No dependencies/versions changed. Empty historical
  markers are not authenticated per-launch tokens; arbitrary namespace CAS/power-loss
  guarantees are not added. Publication checkpoint: `9596913`. Protected-store closure,
  other R3/Phase 4-5 and full workspace/final system/regression gates remain unfinished.

### Typed runtime configuration adoption (complete)
- Audited the managed runtime JSON paths at `49d95ea`, including serializer imports,
  configuration filenames, explicit write entrypoints, launcher selection and the Inno
  installer. No remaining legacy `read_config`/`write_config`, defaulted `load()` or
  ignored `save()` callsite was found in the Rust workspace. Remaining JSON consumers
  are bounded protocols, test fixtures, cache internals or explicitly requested
  diagnostic/release outputs, not additional managed configuration owners.

| Runtime data | Owner and publication policy |
|---|---|
| Session, Settings, Bookmarks, Tags, Workspaces | `app/bootstrap.rs` loads typed `Configuration<T>` owners; scheduled named tasks use shared `JsonStore<T>` publication. |
| Saved search folders and advanced searches | The same owners preserve the existing array formats and exact native paths. |
| Journal, saved transfers and Linux mount records | The same stores use explicit acknowledged checkpoints; accepted effects are not replayed to retry persistence. |
| Cloud metadata and nonsecret intents/receipts | `services/cloud/metadata.rs` uses the shared revisioned store and feature-owned reconciliation. |
| Update trust and launcher versions | `services/update/trust.rs` and launcher `state.rs` use typed stores and checked cooperating transactions; Inno calls the headless launcher selector. |
| Update artifact receipts | Shared `updates/artifacts.rs` validates bounded producer identities, hashes and lifecycle state before publication. |
| Version configuration snapshots and restore requests | Shared `persistence/snapshots.rs` uses typed bounded documents, exact-byte resolution and acknowledged restore checkpoints. |

- All these owners share the headless services store: bounded native snapshot reads,
  checked encoding, revision-based dirty state, unique creator-bound staging,
  cooperating directory locks, changed-source checks and explicit readback acknowledgment.
  Ordinary unchanged models are not repeatedly serialized. Existing schema/version
  policies remain at their owners; plain-array files were not given a breaking envelope.
- This closes R3.6 adoption, not every remaining architecture item. Corruption/recovery
  closure is audited separately; legacy operation-history semantics and symbolic-link
  producer ownership remain open. Cache rebuild formats, encrypted backend config,
  explicit exports/release tooling and non-JSON lifecycle/health markers retain their
  separately documented policies. Arbitrary external namespace CAS and power-loss
  durability are not claimed. This is a source/coverage audit, with no product change
  or new full-workspace/native-system result; the preceding item gates remain the evidence.

### Retained-object publication retries (complete)
- The recovery closure gate reproduced the earlier native receipt-save error 5.
  Precise creation/write/publication diagnostics narrowed it to atomic rename; bounded
  repetition reproduced a second receipt-save failure and an actual version-directory
  publication failure. The actor causing the denial remains unidentified. No antivirus,
  permissions repair or serialization-bug explanation is claimed.
- One safe platform `CreatedEntry::publish_with_retry` now serves both typed metadata
  and update-directory publication. It retains the original creator and retries only
  native rename for access/sharing/lock denials, with four requested 10/20/40/80 ms
  backoffs and explicit first-denial diagnostics. It never re-encodes, re-extracts,
  re-creates outputs, repeats injected hooks or replays file/backend operations.
  Permanent/other failures remain explicit, with exact owned-only staging cleanup.
  Configuration retries freshly reject changed primary bytes or any newly appearing
  recovery entry. Directory/recovery publication remains atomic no-replace.
- Four new owned regressions exercise real native sharing denials, release of the
  blocker, unchanged staging identity, changed primary/recovery inputs, directory
  pathname replacement, a racing destination and explicit retry cancellation.
  The existing permanent-denial case retains its old bytes/dirty state and now checks
  actionable publication-path diagnostics. No new dependency/version/unsafe site.
- Final selected gate: **215 passed / two supervised entrypoints ignored**
  (51 platform filesystem, 49 services, sixteen launcher, 99 app persistence/recovery/
  shutdown/dependent cases), formatting, strict four-package all-target Clippy,
  app/launcher builds and whitespace (`retained-publication-final-gate`).
  All **twelve repeated 49-case shared-service rounds pass** after both publication
  callers adopt the retained-object boundary. Those are repeated invocations, not
  588 different regressions. Earlier failed probes remain recorded, not discarded.
  Evidence: `refactor-update-tasks/{persistence-closure-gate.log,
  persistence-publication-diagnosis.log,persistence-rename-repeated-gate.log,
  retained-publication-{repeated,final}-gate.log}`.
- Only owned fixtures/readers/processes were used; no shared clipboard/Bin, user data,
  installer/UAC, credential/account, registry/mount/disk mutation or new native app
  replay. This handles bounded publication interference, not all native I/O failures,
  hostile namespace changes, power loss or guaranteed external-process behavior.
  Overall Phase 3-5/final workspace/system regression remain incomplete.

### Configuration corruption/recovery closure (complete)
- Audited the production load, save, review, resolution and close paths after typed-store
  adoption (`4332931`) and retained-object publication protection (`05fe8e7`).
  Malformed/unreadable/oversized inputs and unsupported owner schema versions remain
  explicit errors. Ordinary App fallback models are in-memory only: blocked owners cannot
  publish defaults over the original file. Genuine absence retains compatible initial state.
- Ordinary configuration Review/Preserve requires a current live revision and retained
  primary/recovery objects. It archives exact original inputs and the chosen live state,
  then uses create-only publication. Changed reviews, competing destinations, encoding/
  readback failures and late task errors retain explicit failure/dirty state. Existing
  recovery data is not bypassed by unchanged models, Retry or metadata-rename backoff.
  Recovery is deliberate review, not the original plan's automatic rename-and-reset.
- Session/settings/organizer/search stores share asynchronous ordinary publication and
  persistent modeless recovery. Journal/queue/Linux records retain explicit acknowledged
  checkpoints; their save-only Retry never replays accepted effects. Normal-close/restart
  ownership preserves pending live changes, and Keep running does not abandon them.
  Cloud keeps its nonsecret intent/receipt reconciliation and known-versus-unconfirmed
  outcome rules; conflicting or recovered input cannot silently reconnect accounts.
- Trust, launcher selection and artifact metadata reject corrupt/recovery input without
  resetting retirement, choosing defaults or deleting unknown files. Trust requires
  repair from known trusted metadata rather than a dangerous default-reset action.
  Exact configuration restore embeds its selected snapshot; a started request never
  automatically replays after failure/restart. Explicit Retry/Cancel retain original
  inputs and acknowledged checkpoints. Non-JSON startup/lifecycle markers have their
  separately documented preservation policy.
- Current combined evidence is the **215-passing/two-ignored** retained-publication gate,
  including the 99-case app configuration/recovery/shutdown selection, plus all twelve
  49-case shared-service repeat rounds. Prior documented native Review/Preserve, Journal
  restart, Linux-record and version-restore replays remain the UI integration evidence;
  they were not repeated or misreported as a new pixel/full-system pass here.
  This closes the configuration corruption/recovery item, not legacy operation-history
  provenance, symbolic-link creation, providers/target integrity or the remaining
  Phase 3-5/full workspace/system/regression work. Arbitrary namespace CAS, power-loss
  transactions and unsupported native filesystem guarantees remain explicitly excluded.

### Same-volume move history ownership (complete)
- The legacy-history audit found that current same-volume moves still emitted path-only
  inverse moves. An owned native red case actually moved a foreign replacement during
  Undo; it did not demonstrate overwritten or deleted bytes.
- The move adapter now returns the actual moved object's identity, captured before and
  retained through identity-checked no-replace native rename. The executor always records
  `MoveOwned` for a successful rename, including ordinary fresh moves; it never adopts a
  destination occupant after publication. Existing cross-volume continuation, conflict,
  case-only rename and Keep Both policies remain.
- Two new native regressions cover file/directory replacement during Undo and Redo,
  JSON restart, preserved original/foreign bytes and successful retry after returning the
  original object. A producer-return seam replaces the destination before receipt delivery
  and proves history keeps the producer identity rather than a later pathname lookup.
  Existing operation/native cases retain collision, cancellation and cross-volume coverage.
- **147 selected cases pass / three ignored** (108 Ops and 39 app/native/jobs/shutdown),
  with formatting, strict Ops/app all-target Clippy, app build and whitespace checks.
  Evidence: session `refactor-move-history/same-volume-{red,gate,build}.log`.
  Tests use exclusively owned files and fake-Bin adapters; no real Bin/clipboard,
  unrelated process, device or native GUI replay is exercised.
  This fixes newly produced rename history, not safe replay of old path-only records,
  producer-owned symbolic creation, all directory-merge source guards or the remaining
  Phase 3-5/full workspace/system/regression work.

### Path-only history replay protection (complete)
- An actual old-format regression proved path-only history became an executable Undo
  request after restart. Journal preparation now checks the entire requested direction
  before returning work. Generic path-only move/copy/link/removal steps cannot acquire
  historical ownership by reopening current pathnames; owned steps, create-only intents
  and adapter-validated Bin tickets retain their existing handling.
- Original records stay readable and unchanged rather than being marked corrupt,
  silently migrated to current occupants, discarded or skipped to expose older work.
  Newer guarded work remains usable above a blocked entry, and an independent valid
  Redo is not disabled by an older blocked Undo. Existing history size/redo-chain
  retention policy is unchanged.
- The transfer panel retains a visible explanation without blocking unrelated file
  operations, persistence or normal close. Keyboard/toast requests report the same
  reason. This deliberate safety gate applies to any unverified inverse, including
  those from the separately tracked symbolic/partial directory-merge paths; it is not
  a claim those producers now have identities. Bin source/metadata validation remains
  adapter policy, not newly authenticated or upgraded object provenance.
- Two Core cases cover seven unsafe step kinds, mixed safe/unsafe requests, both
  directions, JSON restart and newer guarded history. One app case loads actual legacy
  bytes through the protected store, verifies visible refusal and confirms unchanged
  persistence/normal close. Final gate: **174 selected passing / three ignored**
  (110 Ops/64 app), formatting, strict Ops/app all-target Clippy, app build/whitespace.
- Final native apps **8704/17328 exit zero**, display the Ctrl+Z/Ctrl+Y refusal and
  persistent notice, preserve exact legacy JSON/current/original hashes and leave
  even the prefix creation unstarted. The initial overly long notification was
  shortened after actual clipping; initial captures are retained, not counted as
  the final presentation. No pixel-equivalence/full-system claim.
  SHA: `CB8BECDF75ECA84C50CDA693F6094877DE7CC94C0702BCE521559C0579E83A7A`.
  Evidence: session `refactor-move-history/{legacy-history-final-gate.log,
  native-legacy-final-verification.json,native-legacy-final-{undo,redo}.png}`.
  Owned temporary source files/empty roots are cleaned exactly; configuration/evidence
  stays for final regression. No real Bin/clipboard/account/installer/registry/UAC/
  mount/disk change; passive startup can list WSL. Directory merge/cleanup source guards,
  symbolic creation, provider/target integrity and the other Phase 3-5/final gates remain.

### Directory move source ownership (complete)
- Two owned native red regressions reproduced cleanup removing a replacement source
  folder and merge expansion moving its replacement child. Both planned merges and
  execution-time merges now retain the original source identities in `MoveOwned` and
  `RemoveDirOwnedIfEmpty`; current pathname occupants are never adopted as history.
- Shared move-source capture reads metadata from the actual reference. Enumeration
  pins the original ordinary directory name, opens children relative to that retained
  object and releases each child after projecting its guarded work. Live handles grow
  with traversal depth rather than the number of siblings. Copy planning retains its
  existing separate policy.
- Fresh directory attempts retain a guarded continuation before work begins. Retry
  cannot reopen a changed source as a new directory. Cross-volume fallback uses the
  already retained source, and unreadable/missing planning input produces an explicit
  error rather than an empty successful operation. Typed read errors retain native
  classification and the existing protected lock-holder diagnostics.
- The platform's shared relative-open boundary now also supports capturing a final
  reparse entry itself, without traversing it. Existing strict `open_child` callers
  still reject reparse children, preserving startup-health protection. The initial
  junction probe's error 4395 established this API prerequisite; it was not a wrong-file
  read. Existing same-volume junction handling already passed before this change and
  remains covered, not claimed as a newly fixed traversal bug.
- Five new Ops regressions cover source replacement, a delayed progress callback,
  missing/replaced fallback roots with Retry, guarded partial Undo/restart/Redo with
  native UTF-16/trailing-dot-space names, and unchanged junction-target bytes. One
  platform case checks actual junction versus target identity and strict-open refusal.
  The partial-history fixture initially retained a directory handle through its
  disappearance assertion; the fixture now retains only the ID. No production
  delete-pending bug is claimed.
- **241 selected cases pass / four ignored** (115 Ops, thirteen platform, 64 app and
  49 shared services), with formatting, strict four-package all-target Clippy,
  app build and whitespace checks. The simulated cross-volume adapter also handles
  guarded moves, so its native junction test still exercises copy/removal rather than
  accidentally succeeding through a same-drive rename.
  Evidence: session `refactor-directory-moves/{directory-merge-red,
  directory-ops-native-gate,directory-final-gate}.log`; the earlier source-red log
  includes a corrected test-helper type mismatch, not additional behavioral evidence.
  Only owned fixtures/fake-Bin adapters are used. No real Bin/clipboard, unrelated
  process, device/mount/registry/UAC action or new native GUI replay is exercised.
  Symbolic creation, provider/target integrity, broader services and the remaining
  Phase 3-5/full workspace/system/regression work remain unfinished. No Unix guarded
  mutation, arbitrary namespace CAS or atomic-filesystem snapshot guarantee is claimed.

### Native navigation-tree expansion keys (complete)
- Two state regressions reproduced different unpaired UTF-16 names and their U+FFFD
  display alias sharing expansion state, and verbatim local navigation failing to
  reveal its ordinary drive ancestors. Display text is no longer an identity key.
- Expansion uses a typed section/native-path value. Shared lossless drive/UNC prefix
  removal makes ordinary and extended spellings share expansion without folding
  filename case or resolving links. Sidebar actions carry that value end to end.
  Local reveal recognizes extended drive paths; network roots retain their existing
  non-auto-reveal policy. Row painting and child-task/cache ownership are unchanged.
- Both added regressions and all nine dependent tree-cache cases pass: **eleven
  selected cases**, formatting, strict app all-target Clippy, app build and whitespace.
  Evidence: session `refactor-native-location/tree-keys-{red,gate}.log`. The initial
  test-module placement error was corrected before the actual two-failure red run.
  These are headless state/owned-filesystem cases, not a new native GUI, pixel,
  full-workspace or resolved filesystem/case-policy guarantee.
- Current toolbar content-search warm/final deduplication already uses native
  `PathBuf` values; the older lossy-dedup observation is obsolete. Native recursive
  search roots, other location/provider consumers, symbolic ownership and remaining
  Phase 3-5/full workspace/system/regression work are still open.

### Native toolbar search-root verification (complete)
- Owned literal-root/deeper-folder fixtures distinguish trailing-dot-space folders
  from an existing trimmed sibling. Three different UTF-16 filenames have the same
  displayed name. Both recursive name search and authoritative content search
  already return all four exact selected paths, not the sibling's matching file.
- Both new cases pass against the unchanged production readers. This refutes the
  suspected root-alias failure for these fixtures; no speculative reader rewrite
  was made. Content-result deduplication already retains `PathBuf` identities.
  Exact fixture cleanup is asserted.
- All **21 toolbar-search state cases** pass, with formatting, strict app all-target
  Clippy and whitespace checks. Evidence: session `refactor-native-location/
  toolbar-native-{initial,gate}.log`. These are preservation regressions, not two
  reproduced/fixed bugs, native GUI coverage or universal provider equivalence.
  Advanced-search drafts, drag/drop metadata/volume policy, filesystem-aware case
  handling and the other remaining Phase 3-5/final gates still require work.

### Native advanced-search roots (complete)
- Restart recovery confirmed commits through `4c537d1`, all five interrupted edits,
  the SQL task prerequisites and the original backup at `0b446cd` were intact.
  The saved red regression proves a root ending in a space searched its trimmed
  sibling instead. The recovered changes were not treated as already verified.
- The drawer now carries native paths into Core's existing `PathDraft`. Selecting
  the current folder preserves its exact name; an explicit text edit retargets it.
  Options no longer trim a selected native root. Reset, active-request ownership,
  cancellation and existing rendering remain unchanged.
- Draft equality and persistence use the selected path. Shared lossless path serde
  keeps ordinary saved roots as strings and encodes native UTF-16 when necessary,
  without silently replacing invalid names with display text. Existing flattened
  saved forms remain readable; malformed/NUL roots retain protected-store refusal.
- Three added cases cover a literal root versus its trimmed sibling, selected native
  root/save/restart versus an explicit display-alias edit, and actual protected
  configuration publication/reload/refusal. Original/foreign file bytes stay intact.
  **43 selected cases pass** (two Core and 41 app search/diff/configuration/persistence),
  with formatting, strict Core/app all-target Clippy, app build and whitespace.
  Evidence: session `refactor-native-location/{search-root-red,
  search-root-recovery-gate,search-root-recovery-strict}.log`.
- No new native GUI replay, whole-workspace or full-system completion is claimed.
  Other native location/provider/case consumers, symbolic ownership, delayed target
  guards and remaining Phase 3-5/final system/regression work remain open.

### Native drag/drop roots and folder targets (complete)
- Three owned regressions reproduced default Copy for equivalent extended/plain
  roots, default Move for distinct native UNC shares with identical display text,
  and rejection of an actual literal folder whose trimmed sibling was a file.
- Advisory drive/share grouping now reuses the lossless lexical path helper and
  common extended-prefix normalization. Missing/relative roots default to Copy
  rather than equating two unknown volumes; Ctrl/Shift overrides remain intact.
  Drop-target metadata uses the existing native-aware filesystem boundary.
- **18 selected cases pass** (four drag/drop and fourteen job cases), with formatting,
  strict app all-target Clippy, app build and whitespace. Evidence: session
  `refactor-native-location/drag-native-{red,gate}.log`. Fixtures are exclusively
  owned and cleaned; no actual OLE drag, real clipboard or device action is used.
- This preserves the existing advisory same-drive/share policy, not resolved
  mounted-volume, filesystem-case or transfer-target ownership. Existing execution
  validation remains authoritative; provider/case seams and other Phase 3-5/final
  gates remain open.

### Restart recovery workspace regression (complete; not the final system gate)
- After native search-root and drag/drop commits `8e6ac09`/`03f4aff`, a fresh
  locked/offline workspace run passes **1,209 runnable tests / ten ignored**, including
  all 718 runnable app cases, 115 Ops, 183 platform and 49 shared-service cases.
  Evidence: session `refactor-native-location/restart-workspace-regression.log`.
  This verifies the recovered state, not completion of remaining implementation,
  ignored hardware/interactive cases or the final system/regression milestone.

### Native self-holder compatibility diagnosis (complete)
- **Superseded 2026-12-15:** the safety-handle explanation below accepted a defect. Review
  now releases its own handle during lookup and pins identity instead; see "Live integrations"
  near the top of this file.
- An exclusively owned external locker reproduces the previously unexplained native
  review failure. Without a local reference, Restart Manager lists only the locker;
  retaining our metadata identity reference adds this app; releasing it removes it.
  A zero-access retained handle also adds this app, so reducing rights is not a fix.
  The earlier standalone metadata test remains valid but did not cover this interaction.
- Retained identity and protected-self refusal are unchanged. Dropping the identity
  guard or filtering this app out would risk confusing a genuine local holder or a
  replacement file. The refusal now explicitly explains that Windows may report the
  safety handle even with no preview open, and directs users to close programs
  directly and retry. Automatic program-close remains unavailable in this condition;
  no successful closure or removed native limitation is claimed.
- A supervised child regression checks actual exclusive locking, failed guarded
  rename, holder lookup, guarded review and natural release/zero exit without
  dispatching any program-close request. The existing actual self-lock case also
  verifies the explanation. **28 selected cases pass** (eight platform/twenty app),
  with formatting, strict platform/app all-target Clippy, build and whitespace.
  Evidence: session `refactor-native-location/self-holder-{probe,stages,zero-access,
  final-gate}.log`; the initial no-self hypothesis failed and was rejected.
- Native review **PID 7528 exits zero**, visibly renders the complete explanation and
  disabled close actions, preserves the original 46-byte hash and never renames or
  closes the locker. Owned locker **PID 13364** remains alive after app exit and then
  exits naturally with zero. Evidence: session `refactor-program-close-tasks/
  review-final{.png,-verification.json}` and `refactor-native-location/
  self-holder-native.log`. No unrelated process, actual RM shutdown, real clipboard,
  account, Bin, device or admin operation was used. No pixel-equivalence claim.

### External cloud native paths (complete)
- The original three red cases reproduce stripped private-key whitespace, a cache
  argument lacking its required literal namespace, and missed mounted-drive
  classification when a later filename contains unpaired UTF-16.
- Configuration, executable and cache paths now share checked native preparation.
  Unsupported UTF-16, NUL and drive-relative paths fail before credential/backend
  preparation. Cache validation precedes opening the encrypted configuration.
  Native-aware discovery and bundled-tool paths no longer inspect a trimmed alias.
- Private-key fields keep their whitespace in both the form and backend arguments.
  Ordinary absolute and relative records retain compatible spelling; literal names
  use the required resolved namespace. Fallible pairs propagate through preflight,
  saves and reconciliation. An unsupported requested key records Unchanged before
  credential access. Existing ambiguous literal records are not silently migrated.
- Mount preparation now confirms the saved public fields against fresh backend
  readback before starting a mount. This distinguishes a newly acknowledged literal
  key path from an older unprefixed alias without guessing or rewriting configuration.
  Public-field agreement does not prove credentials/account or lease a filesystem object.
- Explicit compatibility limit: private-key tilde/dollar expressions, INI references
  and newlines are rejected rather than expanded into a different literal target.
  Use an explicit supported path; literal dollar/reference names are unsupported.
  Upstream source verified at rclone `d281d507e24271e62fead16024de25dff6bfc945`:
  `backend/sftp/sftp.go` expands KeyFile before reading it; `lib/env/env.go`
  applies home/environment expansion; `fs/config/configfile/configfile.go`
  checks interpolation references. No backend version or local dependency changed.
- Mounted-drive classification now reads the native drive prefix, including verbatim
  paths; a non-Unicode leaf cannot bypass it. UNC paths remain non-drive paths.
- Eight added regressions include actual owned literal/alias bytes, ordinary existing
  backend records, exact namespace acknowledgment, read-only mount preflight, rejected
  pre-effect requests and unstarted cache commands. **161 selected cases pass** across
  cloud, components, jobs and lock-holder owners; formatting, strict app all-target
  Clippy, app build and whitespace pass. Evidence: session `refactor-native-location/
  cloud-{paths-red,drive-red,paths-final-gate,paths-strict,paths-build}.log`.
  The first builder Result placement was a corrected compile issue, not behavioral red.
- No real rclone/account/credential/mount/installation/UAC/clipboard/Bin/device action
  or new GUI/full-workspace/final-system result is claimed. Native case/provider,
  symbolic producer ownership, delayed target guards, broader service/CI/docs and
  final system/regression work remain unfinished.

### Native Properties target guards (complete; Linux guards remain separate)
- Two actual owned regressions reproduce a stale dialog changing a replacement
  file's Read-only flag and an accepted delayed Unblock deleting a replacement's
  Zone stream. Both previously reported success.
- Native facts now retain the actual no-follow file object. Basic metadata, displayed
  file identity and allocation/link facts use that reference. A missing identity
  keeps readable metadata but explicitly disables native edits; it is not adopted
  later by reopening a pathname.
- Accepted requests retain the reviewed reference through close/reopen and actual
  task exit. Attribute changes open and verify the intended object, then use
  SetFileInformationByHandle rather than a checked-path-then-write sequence.
  Zone removal similarly retains/verifies the actual named-stream handle and
  deletes by that handle. Literal-path preparation occurs before adding the ADS
  suffix, preserving raw UTF-16 and trailing-dot/space names.
- Replacement errors remain visible, invalidate related caches and require explicit
  Properties refresh before retry. Normal attribute/Unblock success, late-error
  accounting, close protection and existing single-item editing remain.
  Immediate native adapter callers also use the verified handle boundary.
- Three added cases include both red application sequences and a real native
  between-open-and-write replacement using an unpaired UTF-16/dot/space filename.
  Actual original/replacement bytes, stream contents, attribute targets, unchanged
  attribute-only creation/modification times and exact cleanup are asserted.
  **19 selected cases pass** (eighteen app/one platform), with formatting, isolated
  strict platform and app all-target Clippy, app build and whitespace.
  Evidence: session `refactor-native-location/properties-target-{red,final-gate,
  strict,build}.log`. The initial time assertion included an intervening ADS mutation;
  its baseline was corrected to isolate attribute writes. That is a fixture issue,
  not another product bug; its exact owned leftover was inspected and removed.
- This protects native object identity, not an atomic snapshot of all auxiliary facts
  or a compare-and-swap against other attribute writers. No new GUI/full-workspace,
  external Windows Properties dialog, Linux permission or arbitrary remote-server
  guarantee is claimed. WSL permission/owner identity (including recursive/link
  behavior) remains `r4-properties-wsl-identity`; the aggregate Properties task stays
  open. Native case/providers, symbolic ownership, other target/service/CI/docs and
  final system/regression work remain unfinished.

### Reviewed network disconnect targets (complete within WNet limits)
- The old accepted request and Force confirmation retained only a letter; native
  cancellation did not query its current mapping. Both requests now retain the
  original native remote path. Force displays that original target and never
  recaptures a newer mapping from the inventory.
- Mapping targets now remain PathBuf values from native discovery through the
  storage snapshot, Open target and accepted network work. Native UNC/subst names
  retain unpaired UTF-16 and literal dot/space units. Shared path serialization
  preserves ordinary JSON strings and uses the existing native encoding only
  when needed. One local storage-to-Core dependency was added; versions did not change.
- A fresh checked WNetGetConnectionW read precedes cancellation. Changed/missing
  targets, read failures, malformed/oversized replies, NUL and non-UNC targets
  fail before cancellation. Reads retain native units, cap allocation at 32,768
  UTF-16 units and permit four size attempts; this does not bound a native call's
  execution time. Remembered-but-unavailable connections are not guessed or removed.
- Cancellation still names only the local device and retains CONNECT_UPDATE_PROFILE.
  Using the remote name instead would affect deviceless connections and would not
  forget a persistent drive. Successful cancellation requires a fresh absent-mapping
  readback; remapping or unreadable results remain explicit uncertainty, without
  automatic replay or escalation to Force. Map/disconnect outcomes refresh inventory
  through the existing owned reads, unless closing.
- Explicit backend limit: WNet offers no atomic compare-and-disconnect or mapping
  lease. An external remap between the fresh read and cancellation can still race;
  same-name reconnection/server/account changes are not proven by name equality.
  The dialogs warn against concurrent remapping. These are named-target checks,
  not physical-server/account authentication or an arbitrary namespace guarantee.
- Reviewed the borrowed credential-dialog parent contract against the existing
  accepted-work registry and close gate: normal quit/restart retains the main
  window until the synchronous connection task actually exits. Interactive flags
  and Windows-owned credential UI remain unchanged. No native-window lease,
  emergency-teardown or arbitrary provider/background-dialog guarantee is claimed.
  Authoritative API references:
  [GetConnection](https://learn.microsoft.com/en-us/windows/win32/api/winnetwk/nf-winnetwk-wnetgetconnectionw),
  [CancelConnection2](https://learn.microsoft.com/en-us/windows/win32/api/winnetwk/nf-winnetwk-wnetcancelconnection2w),
  [AddConnection3](https://learn.microsoft.com/en-us/windows/win32/api/winnetwk/nf-winnetwk-wnetaddconnection3w).
- Eight added cases and the strengthened immutable-intent case cover changed,
  missing, failed, malformed, native/display-alias and post-cancel states; native
  snapshot JSON compatibility and subst current-target decoding are also covered.
  **66 selected cases pass** (17 storage, fifteen platform, 34 app), along with
  formatting, isolated strict platform and full all-target workspace Clippy, app
  build and whitespace checks. Evidence: session `refactor-native-location/
  network-target-{final-gate,strict}.log`. The preliminary wrong binary-selector
  command was corrected; it is not behavioral-red evidence.
- Native effects are injected or supplied buffers only: no actual WNet discovery,
  credentials, mapping/disconnect, hardware, permission, Bin or clipboard action.
  No new native GUI, full-workspace test run or final system/regression result is
  claimed. Properties Linux guards, case/providers, symbolic compatibility, other
  target/service/diagnostic/CI/docs and final gates remain unfinished.

### Selected native Map Network Drive roots (complete)
- Confirmed another display-to-target conversion: share/computer menu actions
  supplied rendered strings to a String form and String accepted request. They
  now retain PathBuf selections, reuse Core PathDraft for the editable form and
  keep native paths through accepted work and checked WNet argument preparation.
  Labels alone render display text.
- Shared remote parsing preserves native UTF-16/literal dot-space names, recognizes
  ordinary/verbatim UNC and retains typed slash, quote and WebDAV behavior.
  The existing string parser forwards through this checked path parser. Selected
  values are not trimmed; an explicit text edit deliberately replaces the selection.
  NUL, incomplete host-only and non-network targets remain invalid.
- Three added cases and strengthened immutable Map intent cover native Windows
  argument units, selected literal spaces, explicit Unicode-alias retargeting,
  quoted typed paths, WebDAV and NUL refusal. **32 selected cases pass** (thirteen
  platform/nineteen app), with formatting, isolated strict platform/app all-target
  Clippy, app build and whitespace checks. A now-unused import was removed before
  the strict gate. Evidence: session `refactor-native-location/
  network-map-draft-{gate,strict}.log`.
- No actual WNet/mapping/credential/association/clipboard/device action or native
  GUI/full-workspace/final-system result is claimed. This does not lease a remote
  server/account or bypass a provider's own native-name limits. Selected saved
  network-location paths are separately tracked as `r4-network-place-paths`;
  broader case/provider/target/service/docs and final gates remain unfinished.

### Native saved network-location paths (complete)
- Save as network location now carries the selected PathBuf, not display text.
  Session records reuse the shared lossless path codec; ordinary UNC, WebDAV and
  FTP addresses keep their existing JSON string fields and Session version 1.
  New native records retain actual UTF-16. Existing Unicode/display-alias records
  remain their configured Unicode addresses; lost original units cannot be recovered
  or guessed.
- Edit dialogs reuse Core PathDraft. Changing only a friendly name keeps the native
  target; changing address text deliberately replaces it. Page/sidebar navigation
  use the stored native UNC path, while labels/tooltips alone render text. Selected
  literal dot/space names no longer pass through the typed-input whitespace parser.
  Existing typed URL/quote and ordinary input resolution remain compatible.
- Invalid selected addresses notify before insertion; NUL cannot be serialized
  into a session or silently accepted while decoding one. Existing protected
  configuration ownership, revision detection and corruption/recovery policy remain.
- Two new cases exercise native name-only editing versus intentional display-alias
  retargeting and ordinary JSON/URI compatibility. The existing actual owned-file
  store round trip now includes three distinct Unicode/native-alias shares plus a
  literal dot/space share; reopened navigation targets retain exact units. The NUL
  serialization regression also covers this field. No actual share is accessed.
- Full app regression: **731 passed / eight ignored**. Formatting, strict app
  all-target Clippy, app build and whitespace pass. Evidence: session
  `refactor-native-location/network-place-{app-regression,strict}.log`.
  This is a new full app result, not a new whole-workspace or native GUI/system run.
  No live credentials, network/mapping, shared clipboard/Bin, Linux permission or
  device mutation was used. Case/provider identity, Properties Linux guards,
  symbolic compatibility, other target/service/diagnostic/CI/docs and final
  workspace/system/regression work remain unfinished.

### Headless Git and shared refresh services (complete)
- Git parsing, native-aware ancestor discovery and actual-exit query ownership
  now live in `lucis-rover-services`, with the app's original service facade.
  Shared listing revisions and conservative operation refresh scopes move with
  them, retaining the existing app aliases. Refresh scopes remain invalidation
  hints, not filesystem identities or evidence of deletion.
- Git badge painting and theme colors now live in `ui/widgets`; all three file-list
  calls use that widget. Shared service code imports no renderer or App types.
  Existing two-live-request bounds, cancellation, backoff, executable retry,
  failure presentation, native process limits and refresh/selection policy remain.
- Services now normally depends on Ops for shared report/path refresh scope
  consumption; that local edge was previously test-only. No package versions or
  lockfile change. Its normal graph has no egui, eframe, epaint or winit dependency.
  The existing unsafe prohibition remains. The native Git adapter remains
  Windows-gated; this does not add a Unix process implementation.
- Fifteen exact source comparisons against `72eeef0` cover every moved body/test,
  required public visibility/imports, widget, module/facade and caller adaptation
  after Rustfmt. The nineteen Git/scope tests move unchanged; the Windows-specific
  native-name test gains its necessary platform guard. No bug fix is claimed.
- All **68 runnable shared-service cases / one ignored** and **17 selected app
  cache cases** pass (85 distinct runnable cases). Formatting, isolated strict
  services and strict app/launcher all-target Clippy, app/launcher builds,
  dependency-graph and whitespace checks pass.
- Native before/after apps 3876/9740 explicitly exit zero, show main/four changes,
  retain the exact intended tab and preserve all five owned file hashes. The
  exclusively created repository is cleaned exactly. Seven pixels differ by one
  green-channel unit only in the native blank-file icon fold, exclusive bbox
  `[422,415,430,423)`; alpha and all other pixels in the 2,052,000-pixel images
  match. No masks/tolerances, recapture
  or raw-zero claim. Evidence: session `refactor-services-git/{source-proof.json,
  selected-gate.log,strict-gate.log,normal-dependencies.log,before.json,after.json,
  pixels.json}` and both original images.
- No real Bin/clipboard, user-program close, association, installer, registry
  write, account, permission, mount or disk mutation was requested. Passive app
  startup can list WSL. This is a bounded service extraction, not a new whole-app/
  workspace/final-system result. Broader service boundaries, provider/case/target
  integrity, symbolic compatibility, CI/docs and final regression remain open.

### Headless folder-size service (complete)
- The folder-size cache and owned worker now live in shared services. The
  app facade preserves existing state/view callers; `app/folder_sizes.rs`
  owns pane selection, eligibility, repainting and notifications. The scheduling
  timestamp is window presentation state, initialized to None as before.
  Both operation and explicit-refresh invalidations still reset it after cache
  invalidation and before blanking pane sizes.
- Request priority, cache freshness, pending identities, stale-result rejection,
  failure/retry policy, cancellation and actual-exit ownership remain. The same
  300-ms interval drives UI polling and the worker's existing idle receive wait.
  No new dependencies, versions, JSON formats or native policies change.
- Eight exact source comparisons against `9ddfd00` verify all moved code,
  bootstrap/module/visibility adaptations and both timestamp resets. All six
  original lifecycle cases move unchanged. An incorrect Changes import in the
  first app compile is corrected before final gates; it is not behavioral-red
  evidence.
- **706 app cases pass / eight ignored**, and **74 shared-service cases pass /
  one ignored** (780 runnable total). Counts reflect relocation, not removed
  coverage. Formatting, isolated strict services and strict app/launcher
  all-target Clippy, app/launcher builds and whitespace pass. Evidence:
  session `refactor-services-foldersize/{source-proof.json,regression-gate.log,
  app-strict-gate.log}`.
- Native app 7248 exits zero, preserves exact repository/tab/five file hashes
  and displays the same 13-B folder size/main/four changes. The accepted
  `refactor-services-git/after.png` is reused only after checking its binary hash
  against the pre-split `9ddfd00` source binary. All **2,052,000 RGBA pixels**
  match, with zero masks/tolerances or recapture. The owned fixture is cleaned.
  The replay includes scripted F5; independent command acknowledgment remains
  R4 CI work and is not inferred solely from unchanged pixels. Evidence:
  `refactor-services-foldersize/{after.json,after.png,native-verification.json}`.
- No shared clipboard/Bin, user-program close, association, installer, registry
  write, account, permission, mount or disk mutation was requested. Passive
  startup can list WSL. This is not a new whole-workspace or final-system gate.
  The broader service audit, provider/case/target/diagnostic/symbolic work,
  CI/docs and final regression remain open.

### Headless folder watcher (complete)
- The per-tab filesystem watcher, path ownership, unavailable state and 400 ms
change coalescing now live in `lucis-rover-services`. Its poll result is
renderer-independent; the app adapter retains egui repaint scheduling and the
existing tab refresh policy.
- Same-path follow, `None` stop, watcher-error refresh behavior, hidden-tab
pending changes and debounce timing are preserved. The service crate gains
only the existing workspace `notify` dependency; its normal dependency tree
still contains no egui/eframe/epaint/winit.
- Three service regressions cover debounce/coalescing, same-path retention and an
actual owned temporary-directory event waking and satisfying the poll. The app
suite passes **714 tests / eight ignored**; the complete services suite passes
**77 tests / one ignored**. Strict selected-package all-target Clippy,
formatting and whitespace checks pass. The initial concurrent test-and-Clippy
run had 12 content/index condition timeouts; the affected suites passed
serially, followed by the full serial app/services gate. No native UI,
workspace-wide or final system regression is claimed.

### Headless tag model and query service (complete)
- `TagDef`, `Tagged`, `Tags`, their serialized model/normalization, mutation
and move behavior, palette and `tag:` parser now live in shared services.
The app retains the store facade and tag-color conversion in the view, so
services has no egui dependency. JSON v1 shape and existing query/UI policy
are preserved; the three model/query tests moved with the implementation.
- The final serial app/services gate passes **711 app tests / eight ignored**
and **80 services tests / one ignored**. Strict selected-package all-target
Clippy, formatting and whitespace checks pass; the services normal dependency
tree has no egui/eframe/epaint/winit.
- The model's existing lower-cased lexical path keys are intentionally unchanged.
Filesystem case-sensitive identity remains part of `r4-native-location-identity`.
No new native UI/pixel, workspace-wide or final-system regression is claimed.

### Filesystem-aware entry identity and case-only rename (complete)
- Inline rename silently cancelled case-only changes (`a.txt` -> `A.txt`): it
compared the destination with the case-insensitive lexical `same_path`. It now
compares exact native units, so a case-only change becomes a real rename.
- New `lucis_rover_platform::fs::entry_identity` returns the no-follow native
object identity (Windows volume serial + 128-bit file ID; Unix dev/inode from
`symlink_metadata`). `ops::names::same_entry` requires the lexical key to match
and, when both entries can be inspected, the same object. Case-sensitive
directories (WSL, per-directory NTFS) holding `a` and `A` are therefore distinct
for conflict resolution, folder merging, "already in this folder" and same-item
moves. Hard links/junction aliases keep their previous "different entry" result;
uninspectable entries keep the lexical answer.
- **Identity policy:** lexical keys (`path_key`/`same_path`/`is_within`) remain
for traversal, display, cache invalidation and refresh scopes, where over-matching
only causes extra refresh or a conservative refusal (on case-sensitive filesystems
`is_within` may over-report containment, which only blocks a recursive operation;
link/junction aliases are not resolved by these lexical keys). Mutation decisions about a selected entry use
`same_entry`. Backend/provider routing is owned by `r4-providers`.
- Tests: injected identity veto matrix, a real case-insensitive folder, and an
owned executor case-only `Step::Move` that renames in place without a conflict
question or Bin use. Ops 118 / platform 208 / app jobs 21 pass; strict platform/
ops/app all-target Clippy, formatting and whitespace pass. Enabling per-directory
case sensitivity needs host features/administration, so a real case-sensitive
directory was not exercised; that branch is covered by the injected veto.

### Producer-owned symbolic links (complete within documented limits)
- Symbolic creation and copies previously recorded path-only inverses (`Unlink`,
`Trash`), which `e6ba752` correctly refused to replay. They now record guarded
`UnlinkOwned` history, and Redo/restore rebuilds the exact original reparse data.
- **Developer Mode compatibility is preserved.** `CreateSymbolicLinkW` (the only
documented unprivileged producer) returns no handle, and `FSCTL_SET_REPARSE_POINT`
needs the symbolic-link privilege, so the platform now:
  1. creates a creator-handle-owned staging folder with a random name in the link's
     parent;
  2. calls `CreateSymbolicLinkW` inside it;
  3. opens the entry relative to the staging folder's handle and verifies its kind,
     file/directory flag and, for restore/copy, byte-identical reparse data;
  4. moves that exact handle into place without replacing anything;
  5. removes the empty staging folder.
- The resulting identity comes from the moved object, never a later lookup of the
public path. Results:
  - Occupied destinations are refused.
  - Mismatched rebuilt data is discarded.
  - Foreign or unopenable staged objects are left alone and reported as uncertain,
    which blocks replay.
  - Adapters without owned symbolic support (non-Windows) keep the legacy producer,
    whose path-only inverse stays refused by history guards.
- **Residual limit:** a same-user process that discovers the random staging name
during the brief creation window could substitute an equivalent symbolic link.
Junctions and hard links keep their direct creator-handle producers.
- Tests:
  - Owned, `Unsupported` legacy and uncertain injected executor outcomes.
  - The real symbolic copy route, generalized platform copy, verification and
    guarded Undo, using an unprivileged junction source reported as symbolic.
  - Parsing of print and substitute targets (NT, UNC, relative).
  - A native test asserting that refused creation leaves no link and no staging
    folder.
- Ops 120 / platform 210 / app jobs+link 31 tests pass. Strict platform, ops and app
  all-target Clippy, formatting and whitespace checks pass.
- **Not exercised here:** this account lacks the symbolic-link privilege and Developer
Mode (`CreateSymbolicLinkW` returns error 1314). The privileged and Developer Mode
round trips are written but skip on this machine, so real symbolic creation, Undo
and Redo remain unexercised.

### WSL Properties edits bound to the reviewed Linux object (complete)
- Linux permission/owner edits ran separate path-based `chmod` and `chown`
processes against whatever the path named at that time. `chmod` on a symbolic
link also silently changed the link's *target*.
- Linux metadata now includes the device number and file-type bits. One `sh`
script per edit:
  - checks device, inode and type before each change;
  - prints a marker after each completed step;
  - exits 90 (a replaced, retargeted or missing item is refused with no change),
    or 91/92 (chmod/chown failed).
- The app reports these outcomes precisely, keeping the "earlier step completed" and
partial-effect wording. Symbolic links refuse permission edits before starting any
command; owner edits use `chown -h` (plus `-P` when recursive), so neither the
link target nor links met during recursion are followed. Read-root and requested-user
policies, the five-minute deadline and the output bounds are unchanged.
- **Limits (explicit):** coreutils has no handle-based chmod/chown, so a Linux
process could still swap the path between the in-script check and the change.
Recursive edits apply to the folder's contents at run time; those children
were not individually reviewed. Termination of the Windows client is not proof
the Linux command stopped.
- Tests:
  - Injected tests cover the exact single-script arguments (native path
    injection-safe), refusal, partial chown after chmod, timeout, symbolic-link
    refusal/owner handling and nine-field parsing. Properties/WSL 41 pass; strict
    app Clippy, formatting and whitespace pass.
  - The real script ran under Git's POSIX `sh` on an owned temporary file:
    matching identity ran the step; a wrong inode, wrong type and missing path all
    exited 90. The fixture was removed.
  - No real WSL command or Linux permission change was run.

### Service boundary audit (complete)
- **Audit:** every non-test module under the app's `services/` is renderer- and
view-independent, with one exception: `watch.rs`, the documented adapter that turns
headless watcher wake-ups into egui repaints. (Earlier `Settings` matches were the
font file `seguisb.ttf`, not egui.)
- **Shared crate:** `lucis-rover-services` contains no unsafe code and has no egui
dependency. It owns:
  - protected stores, recovery and update artifacts/lifecycle;
  - Git and refresh scopes;
  - the folder-size cache/worker;
  - the folder watcher;
  - the tag model and query parser.
- **Kept in the app crate on purpose:** the remaining app services depend on app
platform facades, the shared `Wake`/task types and feature-owned lifetimes (accepted
work, close/Keep running). Moving them gives no build or test isolation beyond what
the guard below enforces, and moving feature lifetime orchestration into disposable
objects would break the shutdown contracts. This is a declared boundary, not
unfinished work.
- **Guard:** `services::boundary_tests` fails if any non-test service module mentions
`egui::`, eframe, epaint, winit, `crate::ui`, `crate::views`, `crate::features` or
`crate::app`. A negative control with a temporary `egui::` probe failed as expected,
and the probe was removed. Strict app Clippy and formatting pass.

### Location providers and capabilities (complete)

- `lucis_rover_core::provider` classifies every address losslessly into `LocalFs`, `Wsl`,
  `RemoteShare` (UNC/WebDAV), `ThisPc`, `NetworkPage`, `ServerPage` or `Ftp`, with
  capabilities: `filesystem`, `app_page`, `explorer_only` and a `case_sensitive_hint` (WSL).
- `Lister` asks the provider before `read_dir`: app pages and FTP fail with an explicit
  `Unsupported` reason instead of a misleading not-found error. Filesystem providers keep
  the existing bounded listing unchanged.
- Folder sizes, drop targets, sidebar drop hover and bookmark metadata now share
  `provider::is_filesystem` instead of four copies of `!is_page && !is_ftp`; the old and new
  predicates are proven equal in tests.
- Not providers by design: mounted cloud drives (they are ordinary volumes), archives and
  search results (opened by their own features, not addresses). Case-sensitivity is a hint;
  mutation decisions still use `ops::names::same_entry`.
- Tests: classification matrix including native unpaired UTF-16, page/FTP policy equivalence,
  and a listing regression for refused pages. Core 51 passed; app drag/navigation/places
  subsets pass; strict core/app Clippy, fmt and whitespace pass.

### Deterministic UI smoke and performance gates (complete; CI run not yet observed)

*(superseded 2026-12-25: hosted Regression ran and passed, e.g. on `34c9da9` and `4146b72`; see "Hosted CI" and "Goal 05 remains active" near the top.)*

- The self-snapshot harness now asserts its own readiness: every scripted step is parsed up
  front (an unknown step aborts with no image), clicks move the pointer in a separate frame
  before pressing, the capture waits for all steps plus a settle period, for the app's listing
  and icon work to finish (bounded at 20 s, reported as `idle=false`), and for two identical
  consecutive frames. The caret does not blink while capturing. `<out>.report.txt` records it.
- `scripts/ui-smoke.ps1`: five scenes on an owned fixed fixture with fresh config per scene,
  failing on exit code, harness errors, missing steps, busy timeout or unstable frames;
  optional strict reference comparison. `scripts/screenshot-diff.ps1` now exits 0 on success
  (a stale exit code previously leaked into callers).
- `scripts/perf-gate.ps1`: 100k-file index walk/cache/query budgets with count assertions.
- `.github/workflows/regression.yml` runs both (wgpu renderer). It is separate from the
  release-gating Checks workflow until a runner result is observed.
- Evidence: four snapshot unit tests; local glow and wgpu smoke runs pass; a bad script
  produces no image and a report error; repeated runs match raw-zero for palette and Go to
  folder after icon readiness and caret pinning. Main/Settings vary only by the host's
  intermittent WSL-list failure (os error 64), shown by the app as a diagnostic. Perf gate
  passes locally and fails as expected with an impossible budget.
- Phase 0 candidate lints (`unwrap_used`, `expect_used`, `too_many_lines`) are not promoted:
  their counts are not zero, and CI uses `-D warnings`.

### Phase 5 documentation (complete)

- `docs/ARCHITECTURE.md` rewritten from the code: crate table with actual dependency edges, the
  platform-only `unsafe` rule (verified against each crate root), app layout (composed App,
  command table, overlay registry, admission, shutdown), location providers and entry identity,
  owned-task concurrency, protected JSON persistence and the regression gates. The still-accurate
  process model, Linux backends, storage, rendering and milestone sections are kept; the stale
  SQLite, worker-pool and planned-crate claims are removed.
- `docs/adr/` records ten decisions: ADR process, glow default, WSL backend, two-level signing,
  unelevated UI with helper, platform-only unsafe, command/overlay/feature layout, owned tasks
  and protected persistence, providers/identity, and the user's no-Force cloud disconnect.
- `CONTRIBUTING.md` covers checks, rules and step-by-step "add a feature" / "add a location
  type" checklists that name the real registration points (verified with the checksum feature).

### Final system and regression gate (complete)

Run after every planned refactor item was finished (evidence in the session artifact
`final-regression/`):

- `cargo fmt --all -- --check` and strict `cargo clippy --workspace --all-targets -D warnings`
  pass.
- `cargo test --workspace -- --test-threads=1`: **1,280 passed, 0 failed, 10 ignored** across 13
  test binaries. The first run had one failure in a test fixture: the update-download loopback
  server's accepted socket inherited the listener's non-blocking mode on Windows, so a read
  could fail with WSAEWOULDBLOCK (10035) before curl's request arrived. The fixture now sets the
  accepted socket to blocking (as the cloud-control fixture already did); 10/10 repeats pass.
  No product code changed.
- `scripts/ui-smoke.ps1` passes all five scenes with both the glow and wgpu renderers.
- `scripts/perf-gate.ps1`: walk 219 ms, cache 35.7/89.6 ms, query + sort 90.9 ms (100k files).
- UI listing of the retained 100,000-file corpus: all 100,000 items shown, idle and stable,
  97 MiB private / 172 MiB working set; the owned corpus was then removed.
- Not exercised (unchanged limits): symbolic-link creation needs the create-symlink privilege
  or Developer Mode (this account has neither, so those round trips skip); real WSL mounts and
  Linux permission edits; disk, SMART, eject, UAC/helper and other administrator actions; real
  network shares, cloud accounts and the Recycle Bin; a real case-sensitive directory; the new
  Regression CI workflow on a GitHub runner. The host's `wsl --list` intermittently fails with
  os error 64 and the app shows that diagnostic.

### Native drive-health fact integrity (complete; inventory diagnostics remain open)
- Two actual supplied-data/owned-worker reds reproduce accepted invalid NVMe
  descriptors and loss of returned native metrics after a late wake failure.
  The new portable `ReadReport<T>` keeps readable facts separate from typed
  Unsupported, Unavailable and InvalidData source diagnostics. SMART/helper
  serialization, administrator precedence and request-generation guards remain.
- Native health probes share one retained device handle, validate returned byte
  counts, descriptor versions/protocols, complete log ranges and all advertised
  temperature-sensor bytes. Valid NVMe metrics still win over the fallback
  temperature; independent fallback metrics/limits survive a failed source.
  An invalid NVMe descriptor cannot manufacture a zero critical-warning value.
  This handle does not establish identity against a previously reviewed UI disk.
- Unsupported native-function/not-supported results are informational; access
  denial and ambiguous errors remain unavailable, not guessed unsupported.
  The health window retains source diagnostics beside usable metrics; late task
  failure cannot erase those metrics. Retired results cannot update a new window.
  Pre-dispatch cancellation is explicit, not successful empty data.
- The native IOCTL helper keeps the existing bounded growth policy and aligned,
  initialized buffers; existing inventory optional wrappers are not yet migrated.
  The normal-close fixture now returns an obsolete successful native snapshot
  after observing cancellation, matching boundary-only native cancellation and
  asserting rejection before the resumed 35-C snapshot. Its initial expectation
  failure and the unused test-import warning are corrected development evidence.
- Seven added regressions plus related cases: **63 selected pass** (51 app,
  nine platform, three storage). Formatting, isolated strict platform and strict
  storage/app/helper/launcher all-target Clippy and all three binary builds pass.
  The final focused gate also covers malformed-source fallback without invented
  health flags. Evidence: session `refactor-storage-diagnostics/health-*`.
- Descriptor validation follows Microsoft's [NVMe query examples](https://learn.microsoft.com/en-us/windows/win32/fileio/working-with-nvme-devices),
  [protocol descriptor](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ns-winioctl-storage_protocol_data_descriptor)
  and [temperature descriptor](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ns-winioctl-storage_temperature_data_descriptor).
  Both the sample's fixed protocol-header size and documented total-size form
  are accepted with complete returned-range checks.
- Validation uses supplied buffers, injected query outcomes and managed test
  workers only: no physical-device/WMI/SMART query, UAC, actual helper, WSL,
  disk/mount/permission mutation or native Health UI/system test is claimed.
  Inventory/WMI diagnostics and resource lifetime, delayed device identity,
  other service/provider/case/symbolic/CI/docs and final regression remain open.
- Restart recovery (2026-12-10): all nine expected changed/new files survived.
  The interrupted final log had completed tests/Clippy but not the final build.
  Fresh `health-restart-gate.log` confirms the same 63 cases, both strict
  Clippy invocations, app/helper/launcher build, formatting and whitespace pass.

### WMI inventory diagnostics and resource ownership (complete slice)
- Reuses the existing thread-bound COM apartment guard, balancing successful
  initialization after all WMI interfaces release. Initialization, connection,
  query, iteration, inconsistent row-count and property-read/type failures now
  produce source diagnostics rather than a silently empty WMI map. Successful
  rows remain available after a later enumeration failure.
- Property outputs have a VARIANT owner across early exits/unwinding. Normal
  cleanup is checked and reported, including alongside a failed property read;
  Empty/Null remain absent facts, not errors. Existing health/media mappings
  and native disk/volume inventory remain otherwise unchanged.
- Snapshot diagnostics reach the Storage window's persistent Rescan error while
  usable native inventory remains visible. A clean rescan clears the error.
  `--dump-storage` retains the same top-level disk/volume/mapping fields and
  adds diagnostics only when present. Legacy snapshots still deserialize;
  diagnostic-free serialization remains byte-for-byte unchanged.
- Four new focused cases cover enumeration status/counts, supplied native
  property values/errors/types, partial-inventory display/recovery state and
  old/new JSON compatibility. **46 selected cases pass** (27 app, 13 platform,
  six storage), including existing COM balance, health and storage regressions.
  Isolated strict platform and strict storage/app/helper/launcher all-target
  Clippy, binary builds, formatting and whitespace pass. Evidence:
  session `refactor-storage-diagnostics/{wmi-selected-final.log,wmi-strict-build.log}`.
  The first supplied-VARIANT test compile required explicit ManuallyDrop
  dereferencing; this is corrected development evidence, not a behavioral red.
- No live WMI, device/SMART, administrator helper, mount, disk or permission
  operations were exercised. WMI calls retain the existing blocking semantics;
  no timeout/cancellation guarantee is added. Other native device/disk/volume
  suppression, inventory late-outcome preservation and delayed target identity
  remain open; the storage-diagnostics aggregate is not complete.

### Current inventory data survives late worker failure (complete)
- A red owned-worker case reproduced the current Storage inventory request
  discarding its returned disk snapshot when the worker's wake later failed.
  Current returned data now replaces the displayed inventory while the late
  failure becomes a persistent "incomplete; use Rescan" error and notice. Snapshot
  diagnostics share the same message. Retired requests still cannot replace newer
  data and still report both result and exit failures. A missing/cancelled current
  result remains an explicit inventory failure.
- **17 storage/shutdown cases pass**; strict app all-target Clippy, formatting
  and whitespace pass. Evidence: session
  `refactor-storage-diagnostics/{inventory-late-red.log,inventory-late-gate.log}`.
- Injected worker outcomes only; no native inventory, WMI, helper, mount, disk or
  WSL operation ran. WSL distribution discovery keeps its existing conservative
  late-failure policy; native device/volume/mapping suppression remains open.

### Disk enumeration and unknown partition layouts (complete)
- Source audit found that a failed or malformed partition-layout read silently
  stayed `Raw`. Raw is shown as "Not initialized", so a managed disk without
  readable partitions could offer **Initialize disk…** and display its whole
  usable range as unallocated free space. The elevated helper still rechecks
  Windows' RAW state before `Initialize-Disk`; no destructive bypass is claimed.
- New `PartitionStyle::Unknown` means Windows didn't return a usable layout.
  Unknown layouts show "Layout unavailable", list confirmed partitions only,
  derive no free gaps/unallocated bytes, and offer neither initialization nor
  New partition. Genuine RAW, MBR and GPT layouts keep existing behavior.
- Layout parsing now reads only the header before entries, so real RAW/empty
  replies that end at the first entry remain Raw. Unknown style values, short
  headers, missing advertised entries, invalid GPT ranges and negative offsets
  are explicit InvalidData. Device-list, interface, access, number, descriptor,
  geometry, non-optional media and layout failures now reach Snapshot
  diagnostics instead of silently hiding disks or facts. Unsupported optional
  seek-penalty probes remain represented by Unknown media without a warning.
- Two new supplied-data/model cases plus related regressions: **72 selected
  pass** (51 app, 14 platform, seven storage). Isolated strict platform and
  storage/app/helper/launcher all-target Clippy, three binary builds, formatting
  and whitespace pass. First strict lint caught an undocumented unsafe block
  introduced in enumeration; it was fixed before final gates. No hardware
  inventory or prior-code native failure was executed, so this slice relies on
  source evidence plus focused post-fix regressions rather than a runtime red.
  Evidence: session `refactor-storage-diagnostics/disk-layout-*`.
- Older snapshots containing Raw still deserialize. Volume, extent and mapping
  native suppression, WMI blocking and delayed physical identity remain open.

### Volume-map and drive-mapping diagnostics (complete)
- Source audit found volume enumeration, mount-point and disk-extent failures
  silently returned empty data. A mounted data partition could therefore look
  "Not mounted", while Format/Delete/Resize and Linux mounting stayed available.
  Mounted-disk WSL attachment and boot/system disks still have native helper
  checks; Format-Volume has no equivalent "is this a mounted data volume" check.
- Volume list, enumeration continuation, mount-point and extent failures now
  produce diagnostics and set `Snapshot::volume_map_incomplete`. Disk changes
  and Linux mounts are then disabled with a Rescan explanation; existing mount
  actions on known volumes remain available. Optical/RAM/media-less volumes
  that report unsupported or not-ready extents are still treated as having no
  physical extents, avoiding false incomplete maps.
- Extent replies now reject truncated advertised entries and negative offsets/
  lengths. Drive-letter lookup and network-target failures are diagnosed; a
  disconnected persistent share keeps its remembered target. Label, filesystem
  and free-space failures remain optional unknown display facts.
- Pure Storage action policies moved from rendering into `features/storage/state.rs`.
  New supplied-extent and policy/serialization regressions bring the selected gate
  to **74 passing cases** (52 app, 15 platform, seven storage). Strict isolated
  platform and storage/app/helper/launcher Clippy, three builds, formatting and
  whitespace pass. First strict lint caught the obsolete Option IOCTL wrapper;
  it was removed. Evidence: session `refactor-storage-diagnostics/volume-map-gate.log`.
- Legacy snapshots default to a complete map, and complete maps serialize as
  before. Dialogs opened before a later incomplete Rescan are not revalidated by
  the UI; helper-side native checks remain. No live storage reads or disk/WSL
  mutations ran. WMI blocking/cancellation and delayed physical identity remain.

### Bounded WMI inventory waits (complete)
- WMI disk health/media enumeration used `WBEM_INFINITE`, so a stalled provider
  could keep a cancelled or closing inventory read alive indefinitely.
- `ConnectServer` now uses `WBEM_FLAG_CONNECT_USE_MAX_WAIT` (Windows' two-minute
  connection bound). Row enumeration waits in 250 ms slices, accepts
  `WBEM_S_TIMEDOUT` only as an empty pending slice, checks cancellation between
  slices and stops after 20 seconds with an explicit Unavailable diagnostic,
  retaining rows already returned.
- `snapshot_until(stop)` feeds the inventory task's cancellation token through the
  platform facade; cancelled reads return no snapshot. `snapshot()` keeps its
  original non-cancelled behavior for the dump command.
- Scripted slow/cancelled/stalled enumeration and timed-out status regressions
  pass: 15 platform and 19 app storage cases, strict platform/app all-target
  Clippy, formatting, app build and whitespace (session
  `refactor-storage-diagnostics/wmi-bounded-gate.log`). No live WMI query was run.
  An individual native COM call already in progress, including connection setup,
  is not forcibly interrupted. `r4-storage-diagnostics` is complete; delayed
  physical target identity remains `r4-storage-target-identity`.

### Delayed storage target identity (complete)
- Storage snapshots now retain each disk's present PnP instance ID. Helper protocol
  v5 carries that identity and disk size with delayed disk operations; disk
  management rechecks the ID, size, and partition number/offset/length inside
  the helper process immediately before invoking Windows Storage cmdlets. Missing
  physical IDs fail closed, and older serialized disk/mount records remain
  readable; legacy Linux mount records stay uncertain until checked.
- WSL mount/remount/unmount/check requests revalidate the host disk identity and
  size at execution. Mount and remount additionally recheck Windows system and
  mounted-volume protections. WSL disk lookup requires matching serial and size,
  while partition lookup requires exact number, start offset (Linux `START`
  sectors converted to bytes), and size. WSL disk identity cannot be locked
  atomically across `wsl.exe --mount`'s physical-disk-number interface; a narrow
  hotplug race between the native check and WSL dispatch remains explicit.
- Native health reads open the matching PnP device interface and recheck disk
  number and size; administrator health reads recheck PnP ID and size in the
  helper. Eject requests capture the device behind the drive letter, then verify
  the same number and PnP ID again before requesting removal. Removing a volume
  mount point now carries its volume GUID and verifies the GUID currently mounted
  at that path before deletion.
- Targeted regressions cover PnP/size mismatches, reused disk and partition
  numbers, stale eject/volume targets, WSL offset/serial mismatches, missing
  identities, and legacy serialization. Gate: **714 app, 9 helper, 208 platform,
  and 20 storage tests passed** (8 app tests ignored); strict all-target Clippy,
  formatting, and whitespace checks passed. No live hardware, WMI, elevation,
  eject, mount-point mutation, or WSL disk command was exercised. WSL matching
  fails closed when Windows or WSL does not expose a usable disk serial.

### Phase 0 safety baseline (complete; lint enforcement intentionally deferred)
- Before Phase 0, copied the entire clean repository at `0b446cd` to
  `C:\source\LucisRover-backup-20261207`. Verified both trees contain 15,072 files and
  9,742,438,159 bytes; the copy includes `.git`, `target` and `dist`.
- Captured 11 independent UI screenshots: main, dual pane, command palette, Settings, content
  search, storage, duplicates, disk usage, folder compare, Network and a 100k-file folder.
  Screenshots and `manifest.json` are outside the repository in the session's
  `phase0-screenshots` artifact directory. Each screen used a fresh isolated config.
- Added `scripts/screenshot-diff.ps1` to compare screenshots with configurable per-channel and
  changed-pixel thresholds. Verified exact self-comparison passes and a deliberately changed
  pixel fails. Usage is in `docs/BUILDING.md`.
- R0.2: see [PERF.md](PERF.md) for five-run startup/memory results, the 4,863-item folder
  measurement, the 100k-file UI/index/search/sort results and their limitations.
- R0.3: baseline Clippy diagnostics were captured for production targets (`--bins --lib`) and
  all targets. Production counts: 106 `unwrap_used`, 31 `expect_used`, 213
  `undocumented_unsafe_blocks`, 77 `too_many_lines` (Clippy's default 100-line threshold), and
  0 `large_enum_variant`. All-target counts: 657, 60, 427, 154, and 0 respectively.
- Did not enable these lints in workspace manifests: CI currently runs Clippy with `-D warnings`,
  so adding warning-level lints would turn existing debt into build failures. Keep the existing
  CI gate intact; roll these out after reducing the baseline or adding an explicit baseline-aware
  CI check. *(superseded 2026-12-25, in part: the workspace now sets `unsafe_code = "deny"` and Clippy `large_enum_variant = "warn"` (root `Cargo.toml`, added in `d421211` and `a2180de`), and `lucis-rover-platform/src/lib.rs` denies `clippy::undocumented_unsafe_blocks`. `unwrap_used`, `expect_used` and `too_many_lines` are still not enabled.)*

### Pre-release legacy-name cleanup (done)
- Removed former-name settings-folder and cloud-key migration code and the legacy backup
  ignore rule. Current-name settings, credential targets and signing keys are unchanged.
- Audited all 183 tracked files, including binary assets: no former-name references remain.
  Git history is preserved, as requested.
- Deleted obsolete named build artifacts and cleared the compiler cache: dependencies had
  baked in the former repository path. Rebuilt the debug app, release app, installer and
  signed update package from the current path with the existing signing key.
- Verified 10 generated binaries/manifests and both update-package payloads contain no former
  name; generated filenames are clean. Release startup, formatting, strict Clippy and all
  100 runnable app tests pass (5 opt-in tests remain ignored).

### Repository ignore rules (done)
- `.gitignore` covers nested Rust build directories, installer output, private signing material,
  local environment files, IDE state and temporary/OS files. Removed the blanket `*.7z` rule
  so archive fixtures can be committed. Lockfiles, public signing files and sample WASM stay tracked.
- Verified 16 ignore/keep cases and confirmed no tracked files match the ignore rules.

### Batch from the 2026-12-06 audit (done; 16 skipped by the user)

User asked for all of these, one commit each, then a fresh audit. Order: 9 long paths + reserved names (long paths on by default) → 22 recycle >260 chars → 8 close locking programs → 7 create links → 3 own Properties window (with "Windows Properties" option) → 15 Linux read-write → 4 Linux metadata + chmod/chown → 5 checksums → 6 staging basket → 11 folder-size column → 1 sunburst → 2 saved searches as virtual folders → 10 persistent/reorderable queue → 12 write 7z/tar → 13 SMART → 14 format/repartition (gated) → 19 rename bookmark group → 20 drop on tabs/breadcrumbs → 21 redo → 23 live compare badges → then 16 (Btrfs/XFS, user unsure) → final audit. Session todos `b*` mirror this list; each item's entry below is added when it's committed.

### Gap batch (after the final audit)
User asked to fix the audit gaps, plus configurable shortcuts with conflict checks and colours
for the sunburst. One commit each; todos `g*`, `k1-shortcuts`, `s1-sunburst-colors`.

#### Keyboard shortcuts settings, F3 fix (done)
- Settings → **Keyboard shortcuts**: every command with its keys as chips (click to remove),
  **+** records a new chord (Esc cancels), ↺ resets one command, "Reset all shortcuts".
  The Settings search finds commands by name or key.
- `keymap.rs`: live `Keymap` = `COMMANDS` defaults + `settings.shortcuts` (command name →
  chord list, e.g. `"Refresh": ["F5","Ctrl+T"]`; only changed commands are saved). Installed in
  egui temp data from `apply_settings`; `shortcut_text`, the palette and `handle_keys` use it.
- Matching is now **exact** (`keymap::consume`): extra Shift/Alt no longer trigger the shorter
  chord, so `COMMANDS` order no longer matters.
- `keymap::check` refuses: keys Windows reserves (Alt+F4, Alt+Tab, Alt+Esc, Ctrl+Esc,
  Ctrl+Shift+Esc, Ctrl+Alt+Del, Alt+Space, F10); fixed app keys (Ctrl/Ctrl+Alt/Alt+Shift + 1…9,
  list arrows/PgUp/PgDn/Home/End, Enter, Backspace, Esc, Tab, Ctrl+Space); plain letters
  (type-to-jump); text-editing keys for commands that also work while typing; plugin chords.
  A chord another command has offers **Move it here**. Hand-edited clashes are listed in red.
- F3 now only opens the search box (as in Explorer); dual pane keeps Ctrl+\. Ctrl+A is the
  Select all command's default instead of a hard-coded list key.
- Tests: defaults are valid and clash-free, chord text round-trips, each refusal kind.
- Verified: Ctrl+X on Refresh refused; Ctrl+T offered "Move it here" → saved
  `NewTab: [], Refresh: [F5, Ctrl+R, Ctrl+T]` and Ctrl+T refreshed; F3 focused search.

#### Sunburst colours (done)
- Disk usage → Sunburst has **Color by**: file type (default), size or age, saved as
  `settings.disk_usage_color`. A legend sits top-left of the chart.
  - Type: every slice takes the colour of its main category by bytes (Video, Images, Audio,
    Documents, Archives, Disk images, Code and builds, Programs, Other); mixed folders fade to
    grey. The legend lists each category's share and size in the zoomed-in folder.
  - Size: blue (a sliver of this folder) → red (15%+), log scale.
  - Age: newest change inside — green this week … red untouched for 3+ years.
  - Rings darken slightly outwards; tooltips add "Mostly video (72%) · newest change 5 years ago".
- Summaries come from the scanned tree (`Summary::add`); the "smaller files" lump counts as Other.
#### Address box selects the path (done)
- Ctrl+L / Alt+D / clicking the address box selects the whole path, so typing replaces it.

#### Drops from Explorer target what's under the pointer (done)
- winit reports no pointer position during OLE drags, so `dragdrop::track_external_drag`
  feeds egui the cursor (`GetCursorPos` + `ScreenToClient`) and Ctrl/Shift state while files hover.
- `App.external_drag` opens the same drop targets as in-app drags: folder rows, tabs (with
  spring-loading), breadcrumbs, sidebar entries and the basket. The badge shows
  "Move/Copy X to "dest"" or "Can't drop here"; the old full-pane overlay is gone.
- `handle_drops` uses the hovered target (`drop_hover`); otherwise it falls back to the pane's folder.
- Harness steps `hover-file:a;b` and `drop-file`. Verified: drop on a folder row and on a breadcrumb.

#### Windows menu for items in several folders (done)
- `shellmenu::context_menu`: when the items don't share a parent (search results), it binds
  to the Desktop folder with absolute IDs, so one native menu covers every selected item.
  `shell_target` no longer drops the other folders' items.
- Ignored test `one_menu_covers_items_from_several_folders` (it uses the clipboard): the shell's
  own Copy verb puts files from two folders on the clipboard. Run it with `-- --ignored`.

#### Checkbox column has no dead gap (done)
- In Details/List views the whole strip left of the icon toggles the item; before, clicks between
  the 16 px box and the icon replaced the selection. Verified: box click + gap click = 2 selected.

All five audit gaps are fixed (`g1`–`g5`); the untested hardware/admin paths below remain.

### Final audit after the batch
- 16 (Btrfs/XFS beyond WSL): skipped by the user. Btrfs/XFS still work through WSL 2 mounts.
- Gaps found:
  - Files dropped **from Explorer** always go to the pane's open folder, not to the folder row,
    tab or breadcrumb under the pointer. In-app drags can target those.
  - Ctrl+L / Alt+D opens the address box without selecting the path (Explorer selects it).
  - F3 is bound to both the search box and Toggle dual pane.
  - Older notes: checkbox-column gap in checkbox mode; the native shell menu on cross-folder
    search results only gets the first folder's items (`shellmenu.rs` binds to one parent).
  - F3 never toggles dual pane: Filter is listed first in `COMMANDS` and consumes it.
- Untested here (no hardware, admin rights or WSL distro): elevated SMART, disk management
  on a real spare disk, WSL Linux mounts and chmod/chown, UAC ISO/VHD and eject, elevated
  fast MFT index, symlink creation without Developer Mode, Windows Search index path. *(superseded 2026-12-25, in part: WSL Linux mounts, a VHDX mount/eject and Windows Search queries were run live on 2026-12-15/16, see "Live integrations" and "Live WSL checks" near the top.)*
- User's manual steps: push to GitHub, add the `RELEASE_KEY` secret, move `root.key` offline. *(superseded 2026-12-25, in part: the repository is on GitHub and `RELEASE_KEY` is configured as an Actions secret, see "Installer and GitHub Releases" near the top.)* *(superseded 2026-12-25: `root.key` has been moved offline (owner confirmed))*
- `target\` is ~100 GB; `cargo clean` frees it.

### 23 · Live compare badges (done)
- While split panes are being compared, `compare_ui::LiveWatch` watches both roots
  recursively (access events ignored). After changes settle for 800 ms (`SETTLE`), and when no
  job is running and no sync preview is open, the panes are compared again in the background.
- Those automatic rescans are quiet (`quiet_scan`): the bar keeps the current counts instead of
  the spinner, and the marks switch when the new result arrives.
- Verified: A | B matched, then `new.txt` was written to B from outside → "1 only right" and a
  "new" badge appeared with no click. A deep change in `sub\` marked the folder too.
- Harness note: Ctrl+L doesn't select the old path in scripted runs; send `ctrl+a` before typing.

### 21 · Redo (done)
- Ctrl+Y / Ctrl+Shift+Z (palette "Redo last undone file operation"; also in the list's
  background menu and the toolbar "More" menu) puts back the most recently undone operation.
- `Journal` entries gain `redo` (serde default, so old `journal.json` loads). When an undo
  succeeds, its own inverse steps become the redo; redoing runs them (`What::Redo`) and
  stores the new inverse as the entry's undo. Any new operation clears every redo, as in editors.
- Redo goes oldest-undone first (`next_redo`); the toast after a redo offers Undo again.
- Redo is listed before Undo in `COMMANDS`: egui's `consume_shortcut` lets Ctrl+Z match Ctrl+Shift+Z.
- Verified: copy+paste → Ctrl+Z (copy recycled) → restart → Ctrl+Y (copy restored from the
  Recycle Bin, toast "Redid …"). Journal test extended.

### 20 · Drop onto tabs and breadcrumbs (done)
- While dragging items, every tab and breadcrumb that is a real local folder is a drop target
  (same move/copy rules and badge as other targets; `dragdrop::droppable`).
- Spring-loading: resting a drag on an inactive tab for 700 ms switches to it
  (`App.tab_spring`, `dragdrop::SPRING_DELAY`), so you can keep dragging into its list.
- Harness: `snapshot::scripted()` makes scripted drags count as ours; doc lists the
  `click-down|move|click-up` drag steps.
- Verified: drop on the `lr_drag` crumb moved the file; hovering the "src" tab activated it.

### 19 · Rename bookmark group (done)
- Right-click a bookmark group → "Rename group…" (above Ungroup) opens a small modal
  (`sidebar.rs` `GroupRename`, `group_rename_dialog`; Enter consumed up front).
- `Bookmarks::rename_group(from, name)` renames only the last level, keeps subgroups, and
  refuses empty names, "/" and a name a sibling group already has. Test added.
- Verified end to end: Work/Clients → Work/Customers saved to `bookmarks.json`.

### 14 · Format / partition / resize (gated) (done)
- Off by default: "Disk management" checkbox in the Storage window (`settings.disk_management`).
  When on, non-Windows disks get Format… / Resize… / Delete… per partition, "New partition…" on
  unallocated space (aligned to 1 MiB, ≥ 16 MB) and "Initialize disk…" (GPT) on blank disks.
  The disk Windows runs from (`diskmgmt_ui::is_windows_disk`: EFI/MSR/recovery partitions or the
  `%SystemRoot%` volume) shows "can't be changed here"; system partitions get no buttons.
- `diskmgmt_ui.rs`: dialog with size (GB), file system (NTFS/exFAT/FAT32/ReFS), label, quick
  format; Format/Delete/Initialize need "ERASE" typed. Checks labels (per-FS length and
  characters), FAT32 ≤ 32 GB, sizes, and resize bounds before asking for admin.
- Helper protocol v4 (`DiskRef {number,size}`, `PartRef {disk,number,offset,length}`,
  `FsChoice`, `label_problem`). `lucis-rover-helper/src/diskadmin.rs` runs the Storage cmdlets
  (Format-Volume, New-Partition, Remove-Partition, Resize-Partition with
  Get-PartitionSupportedSize bounds, Initialize-Disk) with every value passed through
  environment variables (never in the script text), re-checks disk size and partition
  offset/size against the live disk, and refuses boot/system disks, read-only disks and
  system/reserved/recovery partitions (plus the helper's own system-disk check).
- Tests: request building/validation (app), env-only values and refusals (helper), protocol
  round-trip and label rules (storage).
- NOT run against any disk (by design; this PC has only the Windows disk, which is protected).
  Try it first on a spare USB stick or a VHDX attached in Disk Management.

### 13 · SMART / drive health details (done)
- `lucis-rover-storage/src/smart.rs`: `SmartReport` (temperature + limits, life used, spare,
  power-on hours, power cycles, unsafe shutdowns, data read/written, media/error-log counts,
  read/write errors, start-stop and load-unload cycles, time over temperature limits),
  `from_nvme_log` (NVMe log page 2), `ReliabilityCounters` → report, `merge`, `verdict`
  (critical-warning bits explained) and `rows` with Normal/Warning/Bad levels.
- `winstorage.rs`: `drive_health(disk)` without admin: NVMe health log through
  `IOCTL_STORAGE_QUERY_PROPERTY` / `StorageDeviceProtocolSpecificProperty` (output buffer must be
  ≥ the request, else error 87) plus `StorageDeviceTemperatureProperty` (temperature and
  warning/critical limits; works for many SATA/USB drives too).
- Helper protocol v3: read-only `ReadDriveHealth { disk_number }` runs
  `Get-StorageReliabilityCounter` (hidden PowerShell) and returns a JSON `SmartReport`.
- `health_ui.rs`: "Drive health" window from the "Health…" button on each disk card in Storage:
  verdict, coloured table, "Read more (administrator)…" (UAC, merges Windows' counters), Refresh.
- Verified live on this PC's NVMe drive (no admin). The admin path is untested here (no UAC
  approval available in this session); its JSON parsing is unit-tested.

### 12 · Write 7z and tar archives (done)
- `zipjob.rs`: `compress` takes a `Pack` (format, level, 7z password). Formats: ZIP, 7z (LZMA2,
  optional AES-256 with encrypted file names), tar, tar.gz, tar.xz, tar.bz2 (`PackFormat`).
  Levels Fast/Normal/Smallest map to 1/6/9. Source reads go through `Counted` (progress +
  cancel; errors with `Other`, not `Interrupted`, which readers retry). A file that can't be
  opened is skipped and reported; a failure mid-entry aborts (tar/7z can't skip a half-written
  entry) and the partial archive is removed. tar uses GNU headers (long names), 0644/0755.
- `pack_ui.rs`: "Compress to…" dialog (right-click, palette "Compress to… (7z, tar, …)"): name
  (typing "x.tar.gz" picks that format), format combo, level, password + Show for 7z, clash and
  invalid-name checks. Last format/level remembered (`settings.pack_format`/`pack_level`).
  "Compress to ZIP file" still does the quick one-click ZIP.
- zstd isn't offered for writing: the pure-Rust `ruzstd` encoder has no streaming mode.
- Cargo: `sevenz-rust2` gains `compress`, `lzma-rust2` gains `encoder`.
- Tests: every format round-trips through Extract (including an empty folder); encrypted 7z
  can't be read without the password.

### 10 · Persistent, reorderable transfer queue (done)
- `jobs.rs`: unfinished copy/move jobs (planning, review, queued, running) are written to
  `queue.json` (`SavedTransfer`: kind, sources, dest, policy, verify, interrupted) whenever the
  set changes (`Ops::save_queue`, skipped once quitting so cancel-on-close doesn't erase it).
  User-cancelled jobs aren't saved. On start they show in the transfer panel as "N transfers left
  unfinished last time" with Resume / Discard / per-item ✕; Resume re-plans them in order.
- New `Policy::SkipSame` (ops `exec.rs`): skips files already at the destination with the same
  size and date (±2 s), asks about the rest. Interrupted jobs resume with it when they were on
  "Ask"; also offered in the review dialog. Test `skip_same_resumes_an_interrupted_copy`.
- Queue controls: "N waiting" header with Hold queue / Run queue (`Ops.held`; "Start now" still
  overrides via `Job.forced`), ▲/▼ on queued jobs (`move_queued` swaps with the neighbouring
  queued job; `pump_queue` already runs in list order), "#n in the queue" status.
- Quit dialog says unfinished transfers will be offered next time.
- `start_transfer` now returns the job id. Test `unfinished_transfers_are_saved_in_order`.
- Not live-tested: reordering two transfers on one busy drive (needs a long real copy).

### 2 · Saved searches as virtual folders (done)

- Any search-box query (full query language: `ext:pdf dm:thisyear`, `size:>1gb`, `tag:red`, `content:"budget"`…) can be saved: **Save search** link in the results status bar, or the palette "Save search as virtual folder…". A dialog asks for the name (defaults to the query) and lets the query be edited.
- Saved searches appear under **SEARCHES** in the sidebar (after Bookmarks; hidden when there are none). Click opens in the current tab, middle-click / menu opens a new tab; menu: Rename or edit…, Remove saved search. Hover shows query and folder.
- An opened saved search behaves like a folder: the tab title and the heading show its name, results stay live (refreshed from the file-name index as files change), all file operations work on them. Editing the query in the box turns it back into an ordinary search; Esc leaves it.
- Tabs showing a saved search are restored after a restart (`SideState.searches`, only for searches that still exist). Renaming/editing updates open tabs; removing un-labels them.
- `searchfolders.rs` (`search-folders.json`), `BoxSearch.label`; test `names_and_lookup`. Verified by screenshots (save via palette + Enter, sidebar entry, restart restore with a newly added matching file). The search drawer's own saved searches are unchanged.

### 1 · Sunburst disk-usage view (done)

- Disk usage toolbar: **Treemap | Sunburst** switch (remembered in `settings.disk_usage_sunburst`).
- Sunburst: up to 6 rings around the zoomed-in folder; slice angle ∝ size; slices under ~0.23° are left out. Each top-level folder gets its own hue and everything inside it shares that colour family (lighter/greyer with depth); files use the file-type colours, "smaller files" grey. Names are drawn on slices with room (dark or light ink by brightness). The centre shows the folder and its size; clicking it goes up.
- Same interactions as the treemap: hover tooltip (path, size, files, % of the shown folder), click selects (syncs with the list), double-click a folder zooms in, right-click menu (Zoom in / Open / Show in file list / Move to Recycle Bin).
- `diskusage_ui.rs`: `segs` (slice builder, cached per focus/tree version), `sector`/`fill_sector` (egui meshes), `sun_hit` (polar hit-testing); test `sunburst_slices_share_the_circle_by_size`. Verified by screenshots (repo folder, `C:\Program Files`).

### 11 · Folder sizes in the Size column (done)

- Details view shows each folder's total size (local drives only — network, FTP and virtual pages are skipped), worked out on a background thread with rayon (`du::folder_size`: links and junctions not followed). "…" shows while a folder is being sized; the hover tip already said "Calculating size…".
- Sizes go into `Entry.size`, so **sort by size**, the selection total in the status bar ("4 selected, 4.0 MB") and the details panel include folders. Group by size still keeps folders in "Folders".
- `foldersize.rs`: LIFO queue (the listing's top folders first), only visible folders of the shown tab(s) are sized, work on folders that left the screen stops, cache (max 100k) with a 10-minute freshness (re-sized when shown again; old value stays meanwhile).
- Invalidation: finished operations drop every ancestor of each path they touched (`touched_ancestors` over the job's undo steps); F5 drops everything below and above the folder. Panes blank those sizes (`Pane::forget_dir_sizes`) until re-worked out.
- Settings › (file list) **Folder sizes** toggle (`settings.folder_sizes`, default on). Core: `Pane::set_dir_sizes` (re-sorts when sorting/grouping by size) + test; ops: `du::folder_size` (test added to the du scan test); app test `touched_folders_include_every_ancestor`. Verified by screenshots (test folder, and `C:\` filling in top-down without blocking the UI).

### 6 · Staging basket (done)

- **BASKET** section at the top of the sidebar, shown only when it has items (or while files are being dragged, so they can be dropped into an empty basket). Kept between runs (`session.json` → `basket`).
- Add: right-click → **Add to basket**, **Ctrl+B**, the palette, dragging items from a file list onto the section, or dropping files from another app on it (`basket_rect`). Duplicates are skipped ("Already in the basket.").
- Use: **Copy here** / **Move here** / **Clear** under the list, the palette ("Copy/Move basket items here", "Clear basket"), or the folder background menu ("Copy basket here (N)", "Move basket here (N)"). Transfers go through the normal job system (conflicts, progress, Undo). Moved items leave the basket; copied ones stay. Items already in the destination are skipped; items that no longer exist are dropped with a notice.
- Basket rows: click opens, right-click → Open / Open containing folder / Remove from basket / Clear; drag a row into a folder, a pane or another app.
- `basket.rs`; internal drags use the `::basket` drop-hover sentinel handled in `dragdrop.rs`. Verified by screenshots (add with Ctrl+B, de-duplication, persistence after restart, Copy here + Undo toast).

### 5 · Checksums (done)

- Right-click a file → **Checksums…** (also in the palette). One read computes any of CRC32, MD5, SHA-1, SHA-256, SHA-512, BLAKE3 (ticked choices are remembered in `settings.checksum_algos`; default SHA-256), on a worker thread with a progress bar and Cancel.
- Each digest is selectable with a copy button; "Copy all" copies a list; "Save .sha256 list" (or .md5/.sha1/.sha512/.b3/.sfv) writes a `sha256sum`-style list next to the files (never overwrites; relative `/` names).
- **Compare with**: paste a digest (case, spaces, `0x` and `:` ignored) → "Matches name (algorithm)" with the digest highlighted, or "No match". Two selected files → "The files are identical / different".
- Opening Checksums on a checksum list (`*.sha256`, `*.md5`, `*.sha1`, `*.sha512`, `*.b3`, `*.sfv`, `SHA256SUMS`, `*.sha256sum`, …) verifies it: GNU, BSD (`SHA256 (name) = …`) and SFV formats; each file OK / FAILED (with the expected digest) / Missing, plus totals.
- `checksum.rs` (engine, 5 tests incl. known vectors for all six algorithms) and `checksum_ui.rs`. Crates: `blake3` (feature `pure`, no C compiler on this toolchain), `md-5`, `sha1`, `crc32fast`. Verified by screenshots (two identical files, list with OK/failed/missing, pasted match).

### 4 · Linux metadata view and chmod/chown editor (done; needs a WSL distribution to validate)

- For anything under `\\wsl.localhost\<distro>\…` or `\\wsl$\…` (distributions and our mounted Linux partitions), the Properties window replaces the Windows sections with **LINUX**: kind, permissions (`rwxr-xr-x (0755)`, with s/S/t/T), owner and group with uid/gid, symlink target as stored, inode and hard-link count, file system type ("names are case-sensitive"), and extended attributes (when `getfattr` exists).
- **Change permissions and owner**: Read/Write/Execute grid for owner/group/others, Set user ID / Set group ID / Sticky with explanations, live mode text, owner and group fields, "Also everything inside" for folders, "As root". Apply runs `chmod`/`chown` in the distribution (as the default user, or `--user root`), then refreshes.
- `wsl.rs`: `linux_location`, `linux_meta` (one `sh -c` script with the path passed as `$1`, never spliced into the command), `parse_meta`, `mode_text`, `valid_account` (lower-case Linux names or numbers only), `set_linux_meta`. Test `reads_linux_locations_and_metadata`.
### 15 · Linux partitions read-write (done; hardware validation pending)

- Storage dashboard: unmounted Linux partitions offer **Mount read-only** (unchanged) and **Mount read-write…**; mounted ones show "read-only"/"read-write" with **Make writable…** / **Make read-only**. Read-write always goes through a confirmation: other OS / hibernated Linux warning, Linux owners and permissions apply, unmount before unplugging.
- `wsl::mount_partition(.., writable)` uses `rw,noatime` (journal replay allowed) for ext2/3/4, Btrfs, XFS, F2FS; read-only keeps the no-replay options. The real mode is read back with `findmnt -o OPTIONS` (`is_rw_options`) and stored per mount (`LinuxMount.writable`, `#[serde(default)]` for old records). `wsl::remount_partition` switches modes by unmount + mount and restores the previous mode if the new mount fails.
- Tests: `mount_options` for both modes, `is_rw_options`. Not exercised for real: this PC has no Linux partition or WSL distribution (same as the read-only path).
### 3 · Our own Properties window (done)

- **Alt+Enter / Properties** now opens our window (`props_ui.rs`, data in `props.rs`, gathered on a worker thread; Esc closes). **Windows Properties…** in the window, in right-click → More, and in the palette ("Windows Properties (Explorer's dialog)", `Cmd::WindowsProperties`) still opens Explorer's dialog for sharing, security tabs, previous versions and shell-extension tabs.
- Shows: name, type, location (Copy path), size with exact bytes, **size on disk** (files: `FileStandardInfo.AllocationSize`; folders and multiple items: walked in the background with live totals, compressed/sparse files asked via `GetCompressedFileSizeW`, others rounded to clusters, online-only cloud files count 0) and "saves X", contents count and unreadable items, created/modified/accessed.
- Attributes: Read-only and Hidden toggles (apply immediately, panes refresh), plus chips for Archive, System, Compressed, Encrypted, Sparse, Offline, Not indexed, Integrity, Always keep on this device, Online-only (with explanations on hover).
- Links: reparse kind (symbolic link, junction, cloud placeholder, dedup, WOF/CompactOS, app execution alias, Unix socket, WSL special file, or the raw tag), target with **Go there** and "missing" when broken, **hard-link count**, file ID + volume serial.
- **Alternate data streams** with sizes; `Zone.Identifier` is explained and has **Unblock**.
- Owner (`GetNamedSecurityInfoW` + `LookupAccountSidW`) and the programs that have the file open (Restart Manager).
- Test: `props::tests::reads_links_streams_and_sizes` (hard-link count, ADS listing and unblock, read-only toggle, folder totals). Verified by screenshots for a file (hard link, ADS) and a folder with 11k files.
### 7 · Create symbolic links, hard links and junctions (done)

- New steps in `lucis-rover-ops/src/step.rs`: `Step::MakeLink { target, link, kind: LinkKind }` and `Step::Unlink(path)`. Undoing a symbolic link or junction is `Unlink` (removes only the link, refuses real files/folders); undoing `Unlink` recreates the same link (so redo will work too). Undoing a **hard link** recycles that name instead, since it may be the last name by then. An existing name is never overwritten.
- `Platform::create_link` / `link_kind`: portable symbolic and hard links in `platform::make_link` (a missing-privilege error says Developer Mode or administrator rights are needed); `WinPlatform` adds **junctions** (`FSCTL_SET_REPARSE_POINT` mount-point buffer, local folders only) and reads the reparse tag via `FindFirstFileW` to tell junctions from symbolic links. `osfs::plain` strips `\\?\` from link targets.
- UI: right-click an item → **Create link ▸** (files: Symbolic link / Hard link; folders: Symbolic link / Junction) creates "name - Link" next to it. Folder background → **Paste as link ▸** (Symbolic / Hard / Junction) links to the files on the clipboard with their own names (Link Shell Extension style). All six are palette commands. Hard links to folders or across drives, and junctions to files, are refused with a note. Jobs read "Created a junction in X" with Undo.
- Tests: `hard_links_are_made_and_undone_by_recycling`, `symbolic_links_undo_and_redo_without_touching_the_target` (skips when the account can't create symlinks — this PC has no Developer Mode), `junctions_are_made_undone_and_redone` (real, through the executor). Verified in the app: hard link and junction via the palette, Paste as junction, both menus.
### 8 · Close the programs that lock a file (done)

- When an operation fails because a file is open elsewhere, the error dialog (which already named the programs via the Restart Manager) has **Close programs…**. It switches to a confirmation listing them with **Close programs** (asks them to close, `RmShutdown` without flags, like Windows Update), **End programs** (`RmForceShutdown`, red, loses unsaved work) and **Back**. It runs on a worker thread with a spinner; on success the step is retried automatically, otherwise the reason is shown and you can force or go back.
- `winops::close_lock_holders` refuses when the holder is this app, a critical system process or Explorer (closing Explorer would take the shell down). The session code is shared with `lock_holders` through `with_rm_session`. Folders still show no holders (the Restart Manager only tracks files).
- Note: ending a *console* program closes its console; that's why the test gives its child its own console.
- Tests: `ends_programs_that_lock_a_file` (`#[ignore]`, real PowerShell child). Verified in the app: a file locked by a hidden PowerShell, Shift+Delete → error → Close programs… → End programs → deleted.
### 22 · Recycle Bin for long and special paths (done)

- `SHFileOperationW` can't recycle paths of 260+ characters or names like `CON`/`dot.`. `WinPlatform::trash` now splits the batch: those paths (anything `os_path` would prefix) go through `recycle_directly`, the rest through the shell as before.
- `recycle_directly` does what the shell does: finds the user's SID (`GetTokenInformation(TokenUser)` + `ConvertSidToStringSidW`), writes a version-2 `$I` record (`info_file_bytes`: header, size — folder sizes summed — FILETIME, path) into `<volume>\$Recycle.Bin\<SID>`, then renames the item to the matching `$R` name (random 6-character id, original extension). If the rename fails the `$I` is removed. If the bin folder doesn't exist yet it refuses with a message (we don't create it with guessed permissions).
- Restore and `$I` reading go through `osfs`, so these items come back too. Explorer lists them; it may not be able to restore them itself.
- Tests: `info_files_round_trip`; `recycles_and_restores_long_and_special_paths` (real Recycle Bin, `#[ignore]` like the existing trash test; passes with `--include-ignored`).
### 9 · Long paths and special names (done)

- `lucis_rover_core::path::os_path` adds `\\?\` (or `\\?\UNC\`) when a path is 248+ characters **or** has a component Win32 would mangle: device names (`CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM1-9`, `LPT1-9`, including superscript digits, with or without an extension) and names ending in a dot or space (`is_special_name`). Std only does the long-path half by itself.
- `lucis-rover-ops/src/osfs.rs` wraps every `std::fs` call the ops crate makes (copy/move/delete/plan/verify/compare/names) so they go through `os_path`; its `DirEntry::path()` keeps the caller's ordinary form. Core listing (`read_dir`, `Entry::from_path`, new `Entry::from_dir_entry_in`), preview, archive open, diff load/save and details use it too. `winops::wide_path` uses `os_path`; results from `GetVolumePathNameW`/`GetLongPathNameW` are un-prefixed by `plain_path`.
- Names: `invalid_name_reason` now only rejects truly impossible names (empty, `.`/`..`, `<>:"/\|?*`, control chars, >255). Special names are allowed with a warning (`names::special_name_warning`) on rename; batch rename still refuses them (likely accidents). Inline rename no longer strips trailing dots.
- **Long paths on by default**: every exe (app, launcher, helper) embeds a manifest with `longPathAware` (crate `embed-manifest`, pure Rust — no windres; also declares PerMonitorV2 DPI, which winit set anyway). The installer has a "Windows settings" task, checked by default and only shown when off, that runs `reg add …\FileSystem /v LongPathsEnabled /d 1` elevated. Settings › Components › Windows settings shows the state with a "Turn on" button (UAC); on first start with it off the app says so once (`settings.long_paths_offered`).
- Tests: `os_paths_for_special_names` (core), `lists_folders_with_special_names` (core listing: a folder named `dot.` holding `CON`), osfs round trip with `CON`, `nul.txt`, `dot.` and a 300+ character path, updated `validates_names`. Installer compiles with ISCC. App launch verified by screenshot. Note: the agent shell blocks `\\?\` paths, so manual checks with such folders are for the user.
### File diff and toolbar buttons (done)

- **Compare files** (`lucis-rover-ops/src/textdiff.rs` engine + 6 tests, `diff_ui.rs` window), Beyond Compare style:
  - Side-by-side, aligned lines (Patience diff via `similar`, 2 s limit then "approximate"), line numbers, red = only left, green = only right, amber = changed, with the changed **words** highlighted inside the line and syntax colours kept (`highlight::line_spans`).
  - Prev/next difference (F7/F8 or Alt+Up/Down), "Difference n of m", added/removed/changed pills, an overview bar on the right (click/drag to jump), Shift+wheel scrolls sideways.
  - Options: ignore whitespace, ignore case, only differences (3 lines of context; gaps are clickable to expand).
  - Merge: ›/‹ arrows on each block copy it to the other side; Undo (Ctrl+Z), Save per side or Ctrl+S, asks on close/reload with unsaved changes. Saving keeps the encoding (UTF-8, UTF-8 BOM, UTF-16 LE/BE) and main line ending, and refuses if the file changed on disk since it was opened. Files with undecodable bytes are read-only.
  - Binary files (NUL in the first 8 KB): aligned hex + ASCII view with differing bytes marked, "N bytes differ · first at 0x…", next/prev jumps between rows with differences. Limit 64 MB per file.
  - Entry points: right-click a file → "Compare files" (two selected files; one selected in each pane; a file and its namesake in the other pane; otherwise it is *picked* and the next file's menu shows `Compare with "name"`), the palette ("Compare files…" opens an empty window with path fields), and **double-click a file in Compare folders** (the folder window steps aside and comes back on close, rescanning if a file was saved).
  - The window owns the keyboard while open (app shortcuts like Ctrl+Z don't fire behind it).
- **Toolbar**: two buttons right of the search box — Search inside files (Ctrl+Shift+F) and Command palette (Ctrl+Shift+P).
- Test harness: `dclick:x,y` step in `LUCIS_ROVER_TEST_KEYS`. Debug builds load syntect grammars on first use (~1 s), so scripted clicks right after opening a diff need wait steps (`move:` repeats).
- Verified by screenshots: text diff with word highlights, block copy (dirty marker, Save, Undo), hex view with F8, only-differences gaps, double-click from Compare folders and Esc back to it, toolbar buttons.

### Rename to "Lucis Rover File Manager" (done)

- Display name **Lucis Rover File Manager** (window title, installer, Start menu); short prose name "Lucis Rover"; exe `LucisRover.exe` (`[[bin]]` in `crates/lucis-rover/Cargo.toml`); crates `lucis-rover*`; env vars `LUCIS_ROVER_*`; key folder `%USERPROFILE%\.lucis-rover`; repo folder `C:\source\LucisRover`. Installer AppId GUID unchanged so upgrades replace old installs.
- Pre-release cleanup: former-name settings-folder and cloud-credential migrations were removed because the app has not shipped. Settings/index folders and the cloud credential target use `LucisRover`; existing current-name data and signing keys are unchanged. Git history is preserved.
- Signed message texts changed ("Lucis Rover update" / "Lucis Rover release key"), so release key #1 was re-certified with the root key; root public key unchanged. Verified: package chain with Python `cryptography`, title, data migration; fmt/clippy/tests pass.

### Search & preview completion (done)

Finishes Milestone 6 (the MFT/USN index, tags and duplicate finder were already done in `e08f779`, `4ee0240` and `22a56b2`).

- **Archives** (`archive.rs`): one format layer for ZIP, 7z (`sevenz-rust2`, including AES, BZip2, Deflate and PPMd), tar, tar.gz/tgz, tar.xz/txz (`lzma-rust2`), tar.bz2/tbz2 and tar.zst/tzst (`ruzstd`, multi-frame), plus single `.gz`/`.xz`/`.bz2`/`.zst` files. All pure Rust.
  - `catalog()` lists entries once; `children()` builds a folder view; `walk()` streams entries for extraction.
  - `safe_archive_name` rejects absolute paths, `..`, Windows-invalid characters (`:` blocks `C:x` and alternate data streams), and parts ending in a dot or space (`.. ` would mean `..`). Tar symlinks, hard links and device entries are skipped and counted.
  - Archive browser: the catalog is read once on a worker, so navigation is instant. Double-click a file to open a temporary copy (`%TEMP%\LucisRover\archive-<hash>`). It has an **Extract all** button.
  - **Extract all** (`zipjob::extract`) handles every format with progress, cancel, undo, and the single-root-folder rule. It names the folder after the archive (`src.tar.gz` → `src`).
- **Disk usage** (`lucis-rover-ops/src/du.rs`, `diskusage_ui.rs`):
  - The scan runs in parallel with rayon and doesn't follow links or junctions. Each folder keeps its 64 largest files, and the rest become one "N smaller files" node, so whole drives fit in memory.
  - The window shows a sorted list with bars next to a squarified treemap coloured by file type (`theme::file_type_color`). It has folder headers, a hover tooltip, double-click to zoom, a breadcrumb and Up. Right-click gives Open, Show in file list and Move to Recycle Bin, and the tree updates.
  - Opened from the command palette ("Disk usage (treemap)…"), the folder and background context menus, the ⋯ menu, and This PC drive cards.
- **Code preview** (`highlight.rs`): syntect with pure-Rust `regex-fancy`, default grammars and themes (base16-ocean.dark / InspiredGitHub).
  - Highlighting runs on the preview worker, capped at 512 KB / 10k lines; the rest stays plain.
  - The coloured galley is laid out once per preview, not every frame. Files are detected by extension, special names (`Makefile`) or the shebang line.
- **Media and documents** (`media.rs`):
  - Quick Look and the details pane show Windows property-system values, the same as Explorer's Details pane: duration, artist, album, frame size and rate, bit rates, camera, exposure, date taken, pages, and so on. Windows formats them.
  - Video, audio, HEIC/RAW and Office files show a shell thumbnail with `SIIGBF_THUMBNAILONLY`, never a generic icon.
  - PDF page 1 is rendered by Windows' built-in engine (`Windows.Data.Pdf`) through `PdfCreateRenderer` on a **WARP (software) Direct2D device**.
    - The default `RenderToStreamAsync` path picks the GPU. Combined with our OpenGL UI, it crashed the Intel D3D driver (`igd10um64gen11.dll`) at process exit (`0xC0000005`).
    - WARP avoids GPU drivers entirely. It runs on a fresh MTA thread with `CoUninitialize`.
- Verified:
  - `cargo fmt`, strict workspace Clippy and `cargo test --workspace` pass. New tests cover format detection, unsafe names, ZIP/tar.gz/tar.xz/tbz2/tar.zst (two frames)/7z/.gz listing and extraction, treemap layout (area, no overlap, aspect ratio), the du scan (sums, small-file collapse, removal), highlighting, the PDF render (exact size, white background) and WAV properties.
  - Screenshots: the treemap on a 312 MB demo tree (with the right-click menu), the tar.xz browser (symlink skipped), Rust highlighting, a WMV frame with properties, and a PDF first page with page count. The app exits with code 0 after a PDF preview.
- After moving the repository folder, Cargo can reuse builds with the old path baked in (`env!("CARGO_MANIFEST_DIR")` in the plugin test). `cargo clean -p lucis-rover-plugins`, or a full `cargo clean`, fixes it.

| Milestone | Status |
|---|---|
| 1. Browsing foundation | **Done** |
| 2. Navigation productivity (tabs, split pane, favorites, command palette, terminal-here, folder watching) | **Done** |
| 3. Safe file operations | **Done** |
| 4. Storage dashboard & Windows mounts | **Implemented and verified without disk mutations**; hardware/UAC validation pending |
| 5. Linux partitions (WSL backend; read-write since item 15, Linux metadata/chmod/chown since item 4) | **Implemented**; hardware validation pending (no WSL distro or Linux disk here) *(superseded 2026-12-25: Ubuntu was installed and a disposable ext4 VHDX was mounted read-only, remounted read-write and detached through the helper on 2026-12-15; app file operations in WSL were checked on 2026-12-16, see "Live WSL checks")* |
| 6. Search & preview | **Done** (index, content search, quick look with code/PDF/media, archives, tags, duplicates, treemap) |
| 7. Formatting & repartitioning (gated) | **Implemented** (item 14); not yet tried on a real spare disk |
| 8. Remote locations, custom actions, accessibility, packaging | **Implemented**: Network page + cloud connections, plugin script actions (`{dir}`/selection tokens), installer + signed updates + rollback, High contrast palette, zoom, AccessKit semantics for custom controls. Windows UI Automation tree verified; Narrator-specific interaction remains untested. |

### Milestone 8 accessibility polish

- The file browser is exposed as a named list; each custom file/folder row is a focusable
  list item with its name, type and selected state. Details-view columns expose column-header
  roles.
- Sidebar navigation is a named tree. Rows expose tree-item names, selection and expanded
  state; custom chevrons expose labelled expand/collapse controls.
- The tab strip is a named tab list; tabs expose their title and selected state, with named
  Close-tab and New-tab controls. Breadcrumbs, bookmark star, and icon-only navigation/search
  controls have accessible names.
- Verified against the live Windows UI Automation tree: named Navigation/Tree/List/Tabs
  containers and focusable file rows (including a folder and a file) were present. Narrator
  itself was not interactively tested.

### Milestone 4 checkpoint

- Added the storage inventory model and unelevated Windows enumeration for disks, partitions, volumes, mount paths, aliases/network mappings, health/media, plus safe-eject APIs.
- Wired the storage dashboard into the app, added a sidebar entry and eject controls, refreshed inventory on device-change events, and added mount actions for ISO/VHD/VHDX through the Windows shell.
- Fixed `subst` drives being displayed with misleading target-volume capacity; the sidebar now labels the mapping instead.
- Added a UAC helper with versioned JSON protocol over a random, local-only, one-use named pipe. The app verifies the connected process ID against the helper launched by UAC and times out connection after 30 seconds. It supports drive-letter and folder mount points, rejects invalid paths/volume IDs, and blocks changing/removing the Windows system-drive root. UI requires confirmation before removing a mount point and hides mount-point controls on system partitions.
- Resumed after interruption: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (**51 passed, 1 ignored**), and `cargo build --workspace --release` passed. Release `--dump-storage` returned 1 disk, 3 volumes, 1 `subst` alias; the storage-dashboard screenshot rendered correctly at 1800 × 1140 (~40 MB private memory).
- Exercised the **actual helper process and named-pipe protocol** with an invalid volume identifier; it returned a structured error without touching a disk. Unit tests cover malformed/versioned requests and mount-point path validation. Corrected mount-point enumeration to grow the buffer and unused-letter detection to consult Windows' actual drive mask.
- **Not yet verified:** an actual UAC elevation/mount/unmount cycle on a disposable VHD, ISO/VHD mount or detach, and USB/optical safe eject. *(superseded 2026-12-25, in part: on 2026-12-15 a disposable VHDX was mounted at a folder, unmounted, shell-mounted and ejected live from an elevated shell, which fixed two defects; see "Live integrations". ISO images, USB/optical eject and the helper's UAC mount path were not covered.)* Do not treat these as hardware-certified. Test only with expendable media, with the user's authorization; never mutate the shared machine's real partitions.
- Milestone 5 came next; its first (read-only) design and verification limits are recorded below. It became read-write later (item 15).

## Milestone 5 — Linux partitions through WSL 2 (implemented; manual validation pending)

- Discovery confirmed WSL 3.0.5.0 with kernel 6.1.58.1-1 is installed, but the only registered distro is `docker-desktop`; the app filters its internal distro and does not install a user distro automatically.
- The WSL helper protocol is now version 2 and adds only validated physical-disk attach (`wsl --mount ... --bare`) and detach operations. The helper independently blocks the Windows system disk and disks with Windows-mounted volumes; it never offlines, formats, or repartitions disks.
- The dashboard discovers/selects normal WSL distributions, explains when none are installed, blocks removable USB/SD devices and Windows-mounted/system partitions, and exposes read-only mount/open/unmount actions for Linux partitions.
- The WSL provider verifies a WSL 2 kernel before elevation, uses argument-separated commands, exact disk-size plus partition-number/size matching, supported filesystem allowlisting, read-only/no-recovery options (ext2 `ro`; ext3/4 `ro,noload`; Btrfs `ro,nologreplay`; XFS/F2FS `ro,norecovery`), and collision checks for its mount path. Disk attach is undone after failed mount attempts only when the provider can verify that the disk is unused. Successful mounts are recorded by disk number, size, serial, partition, and distro so the UI can safely offer unmount after restart when the same disk is still present.
- **Not yet verified:** this machine has no normal WSL distro, and no disposable Linux disk/image was attached or mounted. *(superseded 2026-12-25: see "Live integrations" (2026-12-15) and "Live WSL checks" (2026-12-16) near the top; Ubuntu is installed and an ext4 VHDX was mounted through the helper.)* UAC disk operations, filesystem mount behavior, and UNC navigation therefore remain for the user’s manual test. Do not test against the Windows disk or valuable media.
- Verified: WSL distribution parsing, internal-distro filtering, WSL 2 kernel identification, exact `lsblk` disk/partition matching, Linux device/path validation, filesystem option selection, helper protocol round trips, and all workspace tests. `cargo fmt --all`, strict workspace Clippy, `cargo test --workspace` (**54 passed, 1 ignored**), and `cargo build --workspace --release` pass. The release storage inventory smoke test reports 1 disk and 3 volumes; the release dashboard screenshot shows the expected “install a normal WSL 2 distribution” state.
- Safe-point note: no physical disk was attached, mounted, detached, formatted, or repartitioned. Proceed to Milestone 6 while leaving hardware/UAC validation for the user's manual test.

## Milestone 6 — Search & preview (done)

- Discovery found no whole-drive index, recursive/content search, quick-look viewer, archive browser, file tags, duplicate finder, or disk-usage view. Current-folder filtering and command-palette fuzzy matching already exist.
- Added asynchronous recursive name/content search: case-insensitive substring or regex, name globs, hidden-file toggle, cancellation, 1,000-result cap, bounded 8 MiB UTF-8 reads, binary/large-file skip counts, and visible traversal errors. Directory symlinks are not followed. Up to 50 saved search definitions persist in a separate JSON settings file and can be reloaded in the search window; they became virtual folders later (`7e7b881`).
- Added Spacebar quick look for folders, UTF-8 text, and common images. Text, image file size, and decoded pixel count are bounded. At this stage PDF/audio/video showed only metadata; `d883aae` later added PDF pages, video frames and media properties.
- Added read-only ZIP browsing from double-click, the command palette, or the context menu. Listing runs on a worker thread, caps visible entries at 10,000, filters absolute and traversal paths (including backslash variants), and never extracts or modifies archive contents. Extract all (`fd241dc`), 7z/tar reading (`d883aae`) and writing (`fc6f6d9`) came later.
- `Ctrl+Shift+F` is ordered before `Ctrl+F` in the shared command table because egui treats extra modifiers as compatible; otherwise the filter command consumed the search shortcut. (Obsolete since `3ff9ae6`: `keymap::consume` matches exactly, so order no longer matters.) UI smoke testing also exposed an over-wide resizable sidebar, now capped at 360 logical pixels.
- Verified: `cargo fmt --all -- --check`, strict workspace Clippy, workspace tests (**59 passed, 1 ignored**), and `cargo build --workspace --release`. Focused tests cover search, preview, ZIP listing, and traversal filtering. Screenshot smoke checks show the search dialog opening via `Ctrl+Shift+F`, the normal file pane, and a sample ZIP listing (~40 MB private memory).
- Completed later (see "Search & preview completion" below and the Everything-style index, tags and duplicate-finder sections): USN/MFT indexing, tags, duplicate finder, disk-usage treemap, syntax-highlighted code preview, PDF/audio/video/photo preview, and 7z/tar archives.

## File-manager reliability and Explorer integration (done)

- Added Windows "Open with..." to the context menu and command palette for a single selected file. The shell's `openas` verb runs on a worker thread; the command palette entry was screenshot-tested, but the interactive Windows chooser was not automated.
- New-folder path probing, directory creation, and inline rename now use background operation jobs and the existing undo journal. Completion refreshes/selects the result; successful folder creation still opens inline rename, and failed or cancelled renames restore the edit field when the original folder is still active.
- Job completion now avoids replacing a newer inline edit or opening a stale rename field after navigating away; a focused unit test covers those pane/edit-state guards.
- UI smoke test created and renamed a folder successfully. `cargo fmt --all -- --check`, strict workspace Clippy, workspace tests (**60 passed, 1 ignored**), and `cargo build --workspace --release` pass.
- Followed up later: native shell menus (`f8e5a1b`), drag-out to other apps (`288a25f`), and the error dialog with Try again / Skip / Cancel (Milestone 3 (c) notes).

## UI/UX — rejected redesign and reset

- The user rejected the browsing redesign in `470dd4f`. Reverted only that checkpoint; all file-manager functionality through `572f8ff` remains intact.
- Do not treat the rejected light palette, hand-drawn icons, spacing, or toolbar as an approved design system.
- The user requested research into attractive Windows and Linux file managers and a custom design inspired by their best elements. Agree on a visual mockup before implementing another UI overhaul.
- UI implementation follow-ups were paused until a direction was approved (it was: see UI v2). The release executable has been rebuilt and its startup screenshot confirms the pre-redesign UI; manual runs no longer show the rejected redesign.
- Revert checkpoint: `31aa706`; the application sources match the pre-redesign reliability checkpoint.

### Reference research (direction and mockup approved; built as UI v2)

- Visually reviewed official screenshots, not just search descriptions: [Files for Windows](https://files.community/screenshots/home/hero-app-light.webp), its [dark toolbar/list](https://files.community/screenshots/home/feature-dualpane-dark.webp), [GNOME Files list view](https://static.gnome.org/appdata/gnome-48/files/list.png), [Dolphin](https://cdn.kde.org/screenshots/dolphin/dolphin.png), and [File Pilot](https://filepilot.tech/Assets/SplashProgressive.jpg).
- Use Files as the primary Windows visual reference: recognizable file-type icons, readable typography, restrained selection, tabs, and an organized sidebar. Do not copy its branding/assets or add decorative backgrounds.
- Use GNOME Files for simplicity: quiet neutral surfaces, clear breadcrumbs, few competing controls, and secondary commands in menus. Do not adopt its oversized row spacing as the only density.
- Use Dolphin for optional productivity: split view, a places/devices hierarchy, and a terminal/information pane available on demand rather than always visible.
- Use File Pilot for compactness and file-focused panels: efficient tabs, a searchable command palette, and quick inspection. Avoid crowding the initial browsing screen with every advanced feature.
- Proposed first mockup: tabs above a navigation/address row, a small coherent action strip, one resizable sidebar, a details list with understated selection, and a thin status bar. Preview/split view remain optional; storage tools are not the main browsing screen.
- The user chose the Files/GNOME hybrid, with both light/dark themes and both compact/comfortable densities shown before implementation.
- Offline mockup: `design/ui-mockup.html`. Open it in a Windows browser; use the Theme and Density controls to compare all four variants. Preview toggling and single-row selection are illustrative; other actions explicitly report that this is only a mockup and do not access/change files.
- The mockup uses installed Segoe UI/MDL2 fonts and a licensed Microsoft Fluent folder SVG, with the MIT notice embedded. File-type badges are placeholders for actual shell artwork, not a final icon system.
- Visually inspected all four 1440×900 variants and a 900×800 preview-open layout. Columns adapt to the available file-pane width so the optional preview does not cut off the file list. The HTML is self-contained and its JavaScript parses.
- Application code and the restored release executable remain unchanged by the mockup. Obtain approval of the rendered design before implementing it in Rust.

## UI v2 — approved design + settings + Explorer features (done; awaiting user's manual test)

The user approved the mockup ("looks good") and asked for everything below in one pass. **Ask before adding any Explorer feature not on this list** (Libraries and OneDrive overlays were explicitly not selected; partition modification is deferred *(superseded 2026-12-25: disk management shipped in `b367cea`, behind the off-by-default Storage "Disk management" setting, `features/disk_management/`)*).

Work items (session todo ids in brackets), roughly in order:

1. [v2-design] Port the mockup to egui: Light/Dark palettes, Compact/Comfortable density, Segoe UI + Segoe MDL2 Assets icons, restyled tabs / nav row / command strip / sidebar / list / status bar.
2. [v2-settings] Settings page (sidebar Settings button, `Ctrl+,`), persisted in `settings.json`, live-switchable: Theme Light/Dark/System, Density; Folder Options: show hidden, show protected OS files, hide known extensions, single vs double click, open folders in same tab/new tab/new window, full path in title bar, drive letter before/after label, folder size info in tooltips, encrypted/compressed in color, remember per-folder view, confirm delete, recycle vs permanent default, folders first, natural sort, item checkboxes, relative/absolute dates, KB vs KiB, startup location Home/This PC/last session, restore previous tabs.
3. [v2-shell-icons] Native file-type icons and thumbnails (shell, cached off the UI thread).
4. [v2-grid-views] Icon/grid views (small/medium/large).
5. [v2-details-pane] Details pane.  6. [v2-group-by] Group by type/date/size.
7. [v2-shell-menu] Native shell context menu (shell extensions, Send to, Share).
8. [v2-dragdrop] OLE drag and drop to/from other apps.  9. [v2-properties] Native Properties dialog.
10. [v2-thispc] This PC page with drive cards, network locations and mapped drives.
11. [v2-zip] Compress to ZIP / Extract all.  12. [v2-frequent] Quick access frequent folders.
13. [v2-winsearch] Windows Search index (fallback to built-in recursive search).
14. [v2-verify] fmt, clippy, tests, release build, screenshots.

Progress notes for each item are appended below as they land.

- **v2-design, v2-settings, v2-grid-views, v2-group-by, v2-details-pane (first pass) — landed.**
  New layout modules: `theme.rs` (palettes, density, painters, vector folder/page icons), `topbar.rs
  (tab strip, nav row, breadcrumbs, filter box), `side.rs` (command strip, title, status bar),
  `filelist.rs` (Details + Small/Medium/Large icon views, sortable/resizable columns, group headers,
  checkboxes, single-click mode, folder tips), `sidebar.rs` (MDL2 icons, collapsible sections,
  capacity bars, Settings button), `details.rs` (right pane: preview + metadata, loaded off-thread),
  `settings_ui.rs` (Settings window: Appearance / Files and folders / Views and sorting / Behavior /
  Startup; every change applies live and is saved to `settings.json`), `tips.rs` (folder tips).
  Per-folder views (sort, group, layout) are remembered (LRU 500) in the session. "Confirm before
  deleting" shows a Recycle Bin confirmation. Screenshots verified: light/dark, compact/comfortable,
  icons view, dual pane + filter, settings window.
- **v2-shell-icons — landed.** `icons.rs`: cache of native shell icons (per extension; per file for
  exe/ico/lnk/url/...) via SHGetFileInfoW and thumbnails via IShellItemImageFactory, loaded on 2 COM
  worker threads (LIFO queue, 1500-thumb cap). Folders keep the vector art. Refresh forgets cached icons.
- **v2-shell-menu + v2-properties — landed.** `shellmenu.rs`: a dedicated STA thread with a hidden
  window hosts IContextMenu (IContextMenu2/3 messages forwarded so Send to / owner-drawn items work).
  Item menus via SHParseDisplayName + GetUIObjectOf; folder background via BHID_SFViewObject.
  Verbs with in-app equivalents (cut/copy/paste/delete/rename/newfolder/refresh/open folder) are routed
  back to the app (undo stays intact). Commands: Properties (Alt+Enter), Show more options (Shift+F10),
  plus folder variants; Shift+right-click opens the native menu directly (extended verbs). Shift is
  captured from the right-click message in `keyhook.rs` (egui's modifiers lag). After the popup closes
  a synthetic mouse move is posted so egui doesn't drop the next click (popup causes mouse-leave).
  The egui item menu was redesigned Win11-style (icon row + short list + More submenu) to fit on screen.
- **v2-thispc — landed.** `path::THIS_PC` (the shell's This PC CLSID path) is a real address: breadcrumbs
  start with "This PC", Up from a drive root goes there, the address box accepts "This PC"/"computer"/
  `shell:MyComputerFolder`, and Startup = This PC opens it. `pane.rs` doesn't list it; `thispc.rs` draws
  cards (Folders, Devices and drives with capacity bars/"X free of Y", Network locations, Linux (WSL))
  with shell icons (`icons.path_image`), filter-aware; click/middle-click/menus (Open, new tab, other
  pane, Eject, Storage, Properties, Show more options; Shift+right-click = native menu).
  `App::current()` excludes This PC (no paste/new folder/terminal/watch/recent there);
  `App::location()` is the raw address. Sidebar has a This PC item under DRIVES.
- **v2-zip — landed.** `zipjob.rs`: "Compress to ZIP file" (item menu / command palette) and "Extract all"
  for `.zip` run as normal jobs (progress, pause/cancel, toast with Undo; undo recycles the output).
  Compress names the archive after the single item or the folder (`free_path` avoids clashes), skips
  directory links, stores already-compressed formats (jpg, mp4, zip…) uncompressed. Extract is "smart":
  an archive with one top-level folder extracts to that folder name, otherwise to `<archive name>\`.
  Unsafe entry paths (zip-slip) are skipped and encrypted entries are reported as errors. Cancel or
  total failure removes the partial output.
- **v2-frequent — landed.** `session::Visit` (path, count, last visit) is saved in `session.json`;
  each folder opened counts once per arrival (only while Settings › Frequent folders is on). The
  sidebar FREQUENT section shows the top 6 by frecency (count × age weight: ≤3 days 1.0 … >90 days
  0.1), needs ≥3 visits, and skips favorites and Quick access entries. 200 folders max (lowest score
  evicted). Right-click: Pin, Remove from Frequent, Clear frequent folders.
- **v2-winsearch — landed (index path not live-tested: WSearch is stopped on the dev machine).**
  `winsearch.rs` queries `SystemIndex` over OLE DB (`Search.CollatorDSO`; path, attributes, size
  bound as VARIANTs). `search::run_best` uses it when Settings › Use Windows Search index is on, the
  content query isn't a regex, the WSearch service is running (checked via the SCM first, because COM
  calls into a stopped service hang) and the folder is in the crawl scope (3 s timeout); otherwise
  it walks the folder and says why. Names are re-checked with `filter::matches` so wildcard rules
  match the walk; content uses the index's word search (finds Office/PDF text too). Hidden/system
  items are filtered by attributes. To test the live path: start WSearch and run
  `cargo test -p lucis-rover winsearch -- --include-ignored`.
- **v2-dragdrop — landed.** `dragdrop.rs`: rows drag selected items; folder rows, the list body
  and sidebar places are drop targets (accent outline + badge "Move/Copy … to …"). Ctrl = copy,
  Shift = move, default = move on same volume else copy (Explorer rules); dropping a folder into
  itself is refused. Leaving the window (or moving over another app's window) hands off to a real
  OLE drag (`SHDoDragDrop` on a shell-item data object) so files can be dropped into Explorer,
  mail, editors, etc.; a synthetic pointer release follows because the modal loop eats mouse-up.
  Drops *in* from Explorer/other apps use egui's dropped files (`jobs.rs` `handle_drops`, overlay in
  `ops_ui.rs`): same drive moves, other drive copies, Ctrl/Shift override; they go to the folder
  open in the pane under the pointer.
  Tested: in-app move onto a folder row; drag-out moved a file into an Explorer window. Drop-in was
  not re-tested by hand in the UI v2 round.
  Done later: tabs/breadcrumbs as drop targets (`ba9d986`); drop-in from Explorer onto a folder row,
  tab or breadcrumb (`a78d2f8`).
- **Network locations / mapped drives** — mapped network drives appear in the sidebar (tooltip
  "Network drive → \\server\share") and in This PC's "Network locations" group; `\\server\share
  paths open from the address bar. Network page, server shares, map/disconnect and saved network
  locations came later (`d943f9f`, see "Network").
- **Share / Send to** — come from the native Windows menu (`shellmenu.rs`, "Show more options" or
  Shift+right-click), so they match Explorer, including third-party Send to targets.
- **v2-verify — done.** fmt, clippy `-D warnings`, `cargo test --workspace` (74 passed, 2 ignored),
  `cargo build --release` (16.1 MB exe, ~120 MB working set at startup) and a release smoke run.
  Gaps noted then, all fixed since: checkbox-column gap (`9aed208`), shell menu on cross-folder
  search results (`3f3a7cd`), tabs/breadcrumbs as drop targets (`ba9d986`). Still untested: the
  Windows Search index path (WSearch stopped on the dev machine).

## Network (done; awaiting user's manual test)

All five user-approved items, in `network.rs` (Win32 backend) and `network_ui.rs` (pages/dialogs):

1. **Network page** (`network`, `shell:networkplacesfolder`, sidebar NETWORK → Network): computers
   found via shell enumeration of `FOLDERID_NetworkFolder` (only `\\NAME` items; streamed as found,
   a full pass takes ~30 s where discovery is off; auto-rescans 3× 5 s apart), mapped drives, saved
   locations, "Sharing settings" button.
2. **`\\server` page**: `NetShareEnum` disk shares as cards; hidden `$` shares need Ctrl+H.
   Up goes share root → `\\server` → Network. Breadcrumbs: Network › server › share › ….
3. **Map / Disconnect network drive**: dialog (letter, folder or https URL, reconnect, other
   credentials) → `WNetAddConnection3W`; disconnect via `WNetCancelConnection2W`, offers force if
   files are open. Also in This PC / sidebar menus and the command palette.
4. **Sign-in**: `FsErrorKind::SignInRequired` (errors 86, 1244, 1326, 1327, 1330, 1907); the error
   page shows "Sign in…" for network paths → Windows' own credential dialog (`CONNECT_PROMPT`).
   Server pages have "Sign in as someone else".
5. **Saved network locations** (`session.network_places`): https → WebDAV UNC
   (`\\host@SSL@port\DavWWWRoot\path`), shown in sidebar + Network page, Edit/Remove menus.

Limitations: **FTP isn't browsable in-app** (not a filesystem) — `ftp://` opens in Explorer.
Command line accepts pages too (`LucisRover.exe network`, `LucisRover.exe \\server`).
Verified: fmt, clippy, tests (77 passed), release snapshots of the Network page, `\\localhost`,
Map dialog and Add-location dialog. **Untested** (no LAN/WebDAV here): discovery finding real
computers, credential prompt, mapping/disconnecting a real share, WebDAV (needs WebClient service).

## UI v3 batch — frameless, tree, appearance, column view, instant search (done)

User request: tree sidebar, tab bar as title bar (no native caption), theme/color/opacity
customization, Finder-style column view (configurable count, default 3), Everything-style search
(clean-room — we do **not** decompile Everything; we use the documented NTFS MFT/USN techniques and
an Everything-compatible query syntax).

1. **Frameless window** (done, `d656909`): `chrome.rs` — `with_decorations(false)`, own caption
   buttons (46 px, red close), drag + double-click maximize in empty tab-bar space, edge resize via
   `BeginResize` (winit does no hit-testing for undecorated windows), DWM rounded corners + 1 px
   extended frame for the shadow. Aero Snap keeps working (winit keeps `WS_CAPTION`).
2. **Sidebar tree** (done, `d656909`): `navtree.rs` (state, row painting, subfolder loader) +
   `sidebar.rs`. Favorites/Quick access folders expand; LOCATIONS → This PC → drives → folders,
   Network → computers/places → folders, Linux → distros → folders. Indent guides, chevrons,
   double-click toggles, context menu Expand/Collapse, auto-reveal of the current local folder.
   Subfolder cache resets when hidden/protected visibility changes. Folder glyphs are vector-drawn.
3. **Appearance** (done): Settings → Appearance has theme, 8 color schemes (`theme::seeds`,
   others derived), accent (scheme / Windows `DWM\AccentColor` / custom + presets, auto-adjusted
   for contrast), folder color, backdrop (Mica / Mica Alt / Acrylic via
   `DWMWA_SYSTEMBACKDROP_TYPE`; frame extended **from the bottom** because a full -1 sheet makes
   DWM draw native caption buttons), background opacity 50–100 % (window is always
   `with_transparent`, `clear_color` = 0; only main panels use `chrome_bg`/`surface_bg`), font
   (Segoe UI, Segoe UI Variable, Bahnschrift, Calibri, Arial, Verdana, Tahoma), interface scale
   (`set_zoom_factor`), density, toolbar icons (MDL2 / Fluent `SegoeIcons.ttf`), file icons
   (Windows / simple). Toolbar hides Terminal/Details labels below 1120 px.
4. **Column view** — done. `ViewMode::Columns` (Ctrl+Shift+5, View menu, default-view choice);
   `settings.column_count` (2–6, default 3; Settings → Views). `columns.rs`: parent columns are light
   listings loaded on threads (`Msg::ColumnList`, `ColumnCache` keeps only visible ones); the current
   folder column is the normal `list_ui` (selection, rename, drag, menus) in one-line mode with ›
   chevrons; the last column previews the cursor folder's contents or a file's icon/kind/size/date.
   Click in a parent column = go there and select (`Pane::navigate_selecting`); Left = parent,
   Right = enter folder. Verified by snapshot.
5. **Instant search** (done). Crate `crates/lucis-rover-index` (clean-room, no Everything code):
   - `store.rs`: compact index (one name arena + 40-byte `Rec` per item: parent, flags, size,
     mtime, ctime), `search(query, scope, visibility, cancel)`, `sort` (name sort uses an 8-byte
     lowercase prefix key). `walk.rs`: parallel walker + `fixed_drives()` (skips subst drives).
   - `query.rs`: Everything-style syntax — AND (space), `|` OR, `!` NOT, `< >` groups, `"quotes"`,
     `*`/`?` wildcards (whole name; with `\` against the full path, and a relative path such as
     `system32\*.exe` matches below any folder), `case: path: wfn: regex: file: folder: ext:a;b
     size:>10mb dm:/dc:today|lastweek|2024|a..b parent:`. Tests in the module.
   - `cache.rs`: `MPIX` v1 binary cache, temp file + rename, validated on load.
   - `ntfs.rs`: MFT enumeration via `FSCTL_ENUM_USN_DATA` (needs admin) — used only by the
     optional "Fast first index (administrator)" setting through the elevated helper
     (`--index-pipe CD <pipe>`, one UAC prompt). **Not yet tested elevated.**
   - App: `index_svc.rs` loads the cache (`%LOCALAPPDATA%\LucisRover\index.bin`, or the config dir
     when `LUCIS_ROVER_CONFIG_DIR` is set), watches roots with `notify` (dirty folders rescanned every
     second, overflow → rebuild), rebuilds in the background 20 s after start, swaps + replays
     changes, saves every 5 min and on exit. (The separate instant-search window, `quick_ui.rs`, was
     replaced by the toolbar search box in UI v4 — see below.)
   - Settings → Search and history: "Instant file name index", "Fast first index (administrator)".
   - Benchmark (`cargo run --release -p lucis-rover-index --example bench -- C:\ "*.dll"`), C:, 827k
     items: walk 10–21 s, cache 57 MB, save 50 ms, load 70–90 ms, `*.dll` 24 ms, `report` 27 ms,
     `windows\system32\*.exe` 100 ms, empty query sorted by name 420 ms.
   - Snapshot testing: `LUCIS_ROVER_INDEX_ROOTS="<dir>\"` limits roots; `LUCIS_ROVER_SNAPSHOT_DELAY` is
     in ms; `LUCIS_ROVER_TEST_KEYS="ctrl+f|text:*.txt"`.

## UI v4 batch — menu icons, dark menus, WSL, sidebar toggles, search box, gloss (done)

User requests and answers (ask_user): gloss = "translucent glass + gentle gradient sheen on buttons and
selections"; menu icons = same monochrome MDL2/Fluent set as the toolbar; search = "current folder and
all subfolders, results in the main file list" using the index engine (no separate window).

1. **Menu icons** (`3135945`): `theme::menu_glyph(label)` maps labels to glyphs, `theme::mi(label)`
   returns `egui::Atoms` with a 16 px icon gutter; used in every context/sidebar/item menu.
2. **Dark native "Show more options" menu**: uxtheme ordinals 135 `SetPreferredAppMode` (2 dark /
   3 light) + 136 `FlushMenuThemes` in `shellmenu::set_dark`, called from `apply_settings`.
3. **WSL**: `\\wsl.localhost` lists only running distros, so `win::registered_wsl_distros` reads
   `HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss\*\DistributionName` like Explorer; the
   Linux sidebar section shows all registered distros (opening one starts it).
4. **USB / ISO**: `win::drives()` includes removable and optical (mounted ISO) drives; the key hook
   catches `WM_DEVICECHANGE` → `storage_ui::watch_devices` → `rescan_devices` → `load_places`, so
   they appear/disappear live. Not physically tested. The index covers fixed drives only; searches in
   USB/network/WSL folders scan instead.
5. **Sidebar toggles**: `side_quick`, `side_recent`, `side_linux`, `frequent_folders` in Settings →
   Appearance → Sidebar.
6. **Search box** (`a54a95c`, `boxsearch.rs`): the toolbar box (Ctrl+F / F3) searches the current
   folder and all subfolders as you type (120 ms debounce) and shows results in the file list
   (`Pane::show_results` / `end_results` / `is_results`; `refresh` is a no-op in results mode).
   Indexed folders use `Index::search` (scoped, live: re-runs when the index epoch/changes move);
   others are walked breadth-first evaluating the same `Query` via `EntryItem` with partial results
   every 300 ms. Cap 20 000 results (status bar says so). Details view shows a **Folder** column
   (`SortKey::Folder`) and the heading reads "Results in …"; status bar shows count and "Found in N ms
   from the index / by scanning". Esc or ✕ clears; opening a folder from results leaves search.
   Hovering the search icon shows the syntax + index status. Search window = file contents only
   (Ctrl+Shift+F, or the right-hand button of the empty box). `IndexService::search` and
   `quick_ui.rs` removed.
7. **Gloss**: `settings.gloss` (0–100 %, default 60; Settings → Appearance → Window → Gloss),
   `Theme.gloss`. `theme::sheen` tessellates the rounded rect and recolors vertices: white light
   fading from the top to 60 % height, faint shade at the bottom, 1 px top rim; `gloss_fill` = fill +
   sheen. Used on selected/hovered rows (list, columns, tree), sidebar items, command buttons, hover
   fills, tabs (active tab without bottom shade). Window glass = existing backdrop/opacity settings.
   **Glass menus/popups** (user chose "Both"): `Theme::glass_fill` = surface at up to 20 %
   transparency (scaled by Gloss) for `window_fill`, so menus, popups, tooltips, toasts and dialogs
   are see-through; `theme::glass_pass` (end of `App::ui`, before the snapshot) adds the sheen under
   each area's contents by wrapping the layer's first shape (the Frame background). egui can't blur,
   so transparency is capped for readability. High contrast forces gloss 0. The native Windows
   "Show more options" menu stays an opaque dark Win32 menu. Verified by dark and light snapshots.
8. **Snapshot harness**: steps `click:x,y`, `rclick:x,y`, `move:x,y` (logical points; the image is
   1.5×), injected in `raw_input_hook`. `|` separates steps, so it can't be typed with `text:`.

## UI v5 — search drawer + filters, acrylic default (done)

User request: "the filter modal is not good enough… whole design should follow modern glassy UI".
User answers: layout = **drawer** (right side, stays open while browsing); filters = **File type,
Date modified, Size, Case-sensitive / whole word**; glass = **acrylic** (stronger).

1. `search_ui.rs` rewritten. `App::search_drawer(ui)` is drawn in `Panel::right("search-drawer")`
   (resizable 340–620, default `DRAWER_W` 392) before the `CentralPanel` while `search.open`; the old
   floating `search_window` is gone. Ctrl+Shift+F / the filter icon toggles it.
   Layout: header badge + "Search in files", Look in (+ "use current folder"), File name,
   Containing text with Match case / Whole word / Regex chips, a collapsible **Filters** section
   (summary of active filters on the right; auto-collapses when a search starts) with File type,
   Date modified (presets + custom YYYY-MM-DD), Size (presets + custom "10 MB"), Include hidden;
   footer Saved ▾ / Reset / Search|Stop; virtualized result list (Open, Open containing folder, Copy
   path). Enter in any field searches. Saved searches store the whole `Form` (old JSON still loads).
2. Backend: `search::FileKind`, `SearchOptions`, `SearchRequest::new(options)`, `accepts(...)`
   (size filters skip folders; lower bound inclusive, upper exclusive). Whole word = `\b(?:..)\b`.
   Windows Search (`winsearch::build_sql`) gets `System.Kind`/`FileExtension`, `System.Size`,
   `System.DateModified` (UTC) clauses; Match case/regex bypass the index.
3. `Backdrop` now defaults to **Acrylic** (Win11 22H2+; older systems fall back silently).
   Note: `LUCIS_ROVER_SNAPSHOT` can't capture the DWM backdrop, so translucent areas look grey in
   snapshots; a real screen capture looks right.
4. **Reverted** (user: "side bar and top bar was nicer before"): `Backdrop` default is `None` again.

## UI v6 — Liquid Glass (done; mockup approved)

User asked for an Apple Liquid Glass–inspired design across the app (ref liquidglassdesign.com).
Answers: built-in **gradient wallpaper** behind the glass (customizable); **floating** inset sidebar +
capsule toolbars; glass **intensity setting** (Subtle/Balanced/Strong, default Balanced); mockup
first. Mockup: `design/liquid-glass-mockup.html` (live switches for theme/intensity/wallpaper/menu).
Rust note: egui can't blur, but the wallpaper is a smooth gradient so translucent fills + specular
rim + sheen reproduce the look; content under floating bars needs higher opacity.

Implementation (Settings › Appearance › Liquid Glass: Glass Off/Subtle/Balanced/Strong + Wallpaper
Aurora/Ocean/Sunset/Graphite; `settings.glass`, `settings.wallpaper`; Off = classic flat look):
- `theme.rs`: `Theme.liquid: Option<Liquid>` (tint/rim/popup opacity per level; never for High
  contrast); `paint_wallpaper` (vertex-colored mesh on the background layer), `glass_panel`/
  `glass_shapes` (feathered tinted fill + top glow + directional specular `rim_mesh`),
  `GlassSlot` (pill behind a later-laid-out LTR/RTL group), `group_break` (pill split vs `vsep`),
  `Theme::round` (pill radius), translucent fields/chips in `style()`, popups get rim + glow.
- `app.rs`: `liquid_layout` (10 px gaps; sidebar card from below the tabs, nav row + sheet +
  drawer + transfers as floating cards) vs `classic_layout` (unchanged).
- Topbar: tab = glass pill, nav buttons in one pill, address/search = glass pills (`field_frame`).
- Command strip groups are pills; rows/tree selection = rounded 10 px, no accent bar; divider lines
  skipped. Verified dark, light, menu, settings, drawer and Glass Off via snapshots.

## UI v7 — Liquid Glass tuning (done; awaiting user review)

User feedback: no true dark, no iOS tint, no glass controls, corners too round, Settings not glassy, secondary text too faint.
- **True dark**: new `Plain (true dark)` wallpaper (near-black) + smoky dark glass (`0x0b0c10`) in dark theme.
- **Settings › Appearance › Liquid Glass**: preset (Off/Subtle/Balanced/Strong/Custom — presets set the sliders, moving a slider switches to Custom), wallpaper + brightness (30–150%), Transparency, Frost, Edge highlight, Shadow depth, Glass style Clear/Tinted (+ tint color & strength, also tints popups/dialogs), Corner radius (0–16 px, default 8 = Windows 11; controls use half = 4).
- All windows (Settings, palette, menus, dialogs, toasts) use the glass fill + card radius; popups stay ~94–98% opaque because egui can't blur.
- Liquid mode lifts `muted`/`faint` text toward `text` for contrast.
- Sliders: accent trailing fill + round handle.
- Fix: glass mesh blends in gamma space (linear premultiplied blending turned a 4% haze into ~20% gray).
- Snapshot harness: new `scroll:x,y,dy` step. WARNING: `delete` steps in snapshots hit real files — use a temp dir.
## Next-level features (user picked 10; one commit each)
Order: batch rename → duplicate finder → color tags → workspaces → git badges → terminal pane → folder sync → content index → cloud → plugins. SQL todos `f-*` mirror this list. **All 10 are done.**

### Batch rename (done)
- Engine `lucis-rover-ops/src/batch.rs`: find/replace (literal or regex with ``), scope (name/ext/both), template tokens `{name} {n} {n:W} {date} {parent}`, case, extension keep/lower/change, counter start/step. Flags invalid names, in-batch duplicates and clashes with existing files (and items blocked by them). Swaps/chains use a two-phase rename through temp names. 7 unit tests.
- Dialog `lucis-rover/src/rename_ui.rs`: live preview table; Ctrl+Enter or the Rename button applies through the job system, so Ctrl+Z undoes the whole batch.
- Entry points: Ctrl+Shift+F2, context menu "Batch rename…", command palette, and **F2 with several items selected** (replaces Explorer-style numbering).
- Verified by snapshot run: 7 files renamed, then Ctrl+Z restored all names.

### Duplicate finder (done)
- Engine `lucis-rover-ops/src/dups.rs`: walk (skips symlinks/junctions, optionally hidden/system) → group by size → XXH3 of the first 64 KiB → full XXH3-128 only for big files that still match. Hashing runs on up to 8 threads; `Progress` atomics give stage/bytes and a cancel flag. 2 unit tests.
- Dialog `lucis-rover/src/dups_ui.rs`: scans the selected folders (or the current one) in the background with a progress bar; min-size filter and hidden toggle rescan; groups sorted by wasted space; auto-select keep newest/oldest/shortest path; refuses to delete a group where every copy is ticked; "Move to Recycle Bin" runs a normal Trash job (Undo works); double-click a row shows it in its folder.
- Entry points: folder background right-click "Find duplicate files…", ⋯ menu, command palette.
- Verified by snapshot: 3 identical JPGs found, 2 recycled, 1 kept.

### File tags (done)
- User choices: central store `tags.json` in the settings folder (works on any drive/filesystem); 7 Finder colours (renamable) + unlimited custom named tags (colour optional, hollow dot when none); sidebar TAGS section with a Settings toggle (Sidebar → Tags, `side_tags`).
- Store `lucis-rover/src/tags.rs`: keyed by lower-cased path; `set/create/edit/delete/count/matching/moved`; `rev` bumps on every change. `split_query` parses `tag:red`, `tag:"Project X";blue` (`;` = OR, several `tag:` terms = AND). 3 unit tests.
- UI `lucis-rover/src/tags_ui.rs`: dots in every view (details: right end of the name column; small icons/columns: before the chevron; tiles: top-right), item right-click "Tags" submenu with ticks (applies to the whole selection), New/Edit tag dialog (name + palette + no colour; Delete when editing), sidebar section with counts (click = show tagged items; right-click edit/delete/new).
- Search: `tag:` terms in the search box (boxsearch.rs) list tagged items from every drive ("Tagged items" heading, full parent path in the Folder column); remaining text filters them with the normal query language.
- Moves/renames done in the app carry tags (`finish_job` replays `Step::Move` undo steps), and undo moves them back. Not tracked: changes by other programs; deleted items keep their entry (hidden from results, still counted).
- Verified by snapshots: dots, submenu toggle, New tag dialog, sidebar click → results, F2 rename kept tags.

## Workspaces (done)
- `workspaces.rs`: named sets of tabs (both panes, each tab's view mode, split + ratio) in `workspaces.json`.
- Opening a workspace **replaces** the tabs. The open workspace **autosaves** with the session save. Loose tabs from before the first switch are kept as `previous` ("Previous tabs" in the sidebar; "Close workspace" restores them).
- UI: the title-bar switcher (replaces the brand label over the sidebar) with the list, Save tabs as workspace…, Rename, Delete, and Close. Sidebar WORKSPACES section (shown once one exists; `settings.side_workspaces` toggle; right-click to open/rename/delete). Name dialog (`ws_dialog_window`).
- Palette: "Save tabs as workspace…", "Close workspace", "Open workspace: <name>". Shortcuts: Alt+Shift+1..9.
- Tests: names unique (case-insensitive), rename follows current, JSON round-trip. Verified by snapshots (menu, dialog, sidebar, Alt+Shift+1 switch).
## Git status badges (done)
- `git.rs`: finds the work-tree root (walks up for `.git`, cached; skips `\\` network/WSL paths). Runs `git --no-optional-locks status --porcelain=v1 -b -z --ignored=matching` on a background thread (CREATE_NO_WINDOW). The result comes back as `Msg::Git`. It refreshes at most every 3 s, or 10× the last run time if that's longer, while the folder is visible. F5 forgets cached roots. If `git` is missing, the feature turns off.
- List: letter badges (M/A/R/D/U/!) in VS Code colours on files. Folders with changes get a dot (conflict > change > untracked). Ignored items are dimmed. All views are supported (details, one-line/columns, tiles).
- Status bar: "Git: <branch> ↑ahead ↓behind — N changes" (the tooltip explains the letters).
- Setting: `git_status` (default on), Settings › Display › "Git status".
- Tests: porcelain parsing (renames, untracked/ignored dirs, conflicts, case-insensitive lookup) and branch header variants. Verified by a snapshot on this repo.
## Embedded terminal (done; awaiting user review)
- `terminal.rs`: a real terminal panel (ConPTY via `portable-pty`, VT parsing via `vt100`) docked at the bottom; **Ctrl+`** toggles it (command "Toggle terminal panel"). The external terminal stays on Ctrl+Shift+`.
- Shell: `pwsh` if installed, else Windows PowerShell. Answers DSR cursor queries (ConPTY inherit-cursor). Header has Restart / Hide / Close buttons. When the shell exits, Enter restarts it.
- Follows the browsed folder (Settings › Display › "Terminal follows the folder", `terminal_follow`). It sends `Set-Location -LiteralPath` only when the shell is idle at a prompt: nothing typed, not full-screen, not scrolled back. Recognised prompt endings: `>`, `$`, `#`, `❯`, `λ`, Nerd Font glyphs, and similar.
- Input: text, keys mapped to VT sequences, bracketed paste, Ctrl+C copies the selection (otherwise sends ^C), drag to select, right-click copies or pastes (copied files paste as quoted paths), wheel scrollback. App shortcuts are disabled while the terminal has focus.
- Fonts: Cascadia Mono (falling back to Consolas) for the Monospace family, plus any installed Nerd Font (system or per-user) for prompt glyphs.
- Verified by snapshot: oh-my-posh prompt renders; `Get-Location` output appears; opening `docs` auto-cds the shell.
## Folder compare & sync (done; awaiting user review)

- Core: `crates/lucis-rover-ops/src/compare.rs` (`compare`, `plan`, `steps`; 6 tests). Compares by size + modified time (2 s tolerance), with an optional content hash. Names pair case-insensitively; links and junctions are not followed.
- States: same, only-left, only-right, left/right newer, differ, conflict (file vs folder).
- Sync modes: two-way, update L→R, mirror L→R, mirror R→L. Mirror deletes go to the Recycle Bin. A review screen with per-item checkboxes always appears before syncing.
- UI: `crates/lucis-rover/src/compare_ui.rs`.
  - In place: command "Compare split panes" (palette / More menu) shows a compare bar above the split panes and new/newer/older/differs pills on each entry.
  - Window: "Compare folders…" (palette, More menu, background context menu) opens a diff tree with chevrons, options, count pills, a mode combo and Preview → Sync now.
- The sync runs as a job (`What::Sync`, overwrite policy) and rescans when it finishes.
- Verified: preview list, a real two-way sync (6 items copied both ways), and the rescan reporting "The folders match".
- Nits: in-place badges refresh only after a rescan (refresh button, folder change or sync).
## Content search (done; awaiting user review)
- User choices: text + Office (docx/xlsx/pptx/odt) + PDF + RTF/HTML; both the main search box (`content:` prefix) and the drawer, each showing the matching line; live updates; Everything's official IPC when running + our own index; whole drives.
- Crate `lucis-rover-content`: `extract.rs` (format readers) and `store.rs` (on-disk index). Service `lucis-rover/src/content_svc.rs`: builds/diffs the index in the background, `covers(folder)` (rejects folders with an excluded name in their path), query helpers, `Snippets` (background reader of matching lines, `get()` → `None` while reading).
- `everything.rs`: IPC client (`query`, `scope`) and `status(ctx)`, a cache refreshed every 3 s off the UI thread.
- Engine order: our index (if ready and covering the folder) → Everything → walk that extracts files on the fly. The drawer skips the indexes for regex / match case / whole word and walks. The meta line says "from the index" when an index answered.
- Snippets: drawer rows (second line + tooltip), list row tooltip, status bar for the cursor row.
- Settings › Search (new page): file-name toggles (moved from Behavior), File contents (toggle `content_index`, status + Rebuild, excludes `content_exclude` with Reset), Everything (`everything_ipc` toggle + status).
- Verified by snapshots: box `content:zebrafish` (txt/docx/pdf + snippet), drawer index path and whole-word walk path with snippets, Everything-backed box search, a file created while running is found live.
- Harness note: put `move:x,y` before `click:` right after a dialog opens; otherwise a press can start an OLE drag that blocks the test.
## Cloud connections (done; awaiting user review)
- User choices: all 7 providers (SFTP, FTP/FTPS, WebDAV, S3 and compatibles, Google Drive, OneDrive, Dropbox); secrets protected through Windows Credential Manager; sidebar CLOUD section with a Settings toggle (Sidebar → Cloud, `side_cloud`); approach A = **rclone + WinFsp** mounts on drive letters (so every program sees them), auto-reconnect at startup.
- Backend `lucis-rover/src/cloud.rs`: connection list `cloud.json` (non-secret fields only). rclone config `cloud-rclone.conf` is **encrypted by rclone**; its random key lives in Credential Manager (`Lucis Rover/cloud-config-key`), passed via `RCLONE_CONFIG_PASS`. Passwords are stored with `--obscure` inside that encrypted file. Mount: `rclone mount ID:root L: --network-mode --volname \\cloud\<Name> --vfs-cache-mode full …` in a kill-on-close job object; the app polls for `L:\` (45 s) and a watcher reports a crashed mount. OAuth (Drive/OneDrive/Dropbox) uses `rclone authorize` (browser sign-in), then answers rclone's follow-up questions with defaults. Save = create/update + `lsjson` check; a new remote is deleted if the check fails. Tool detection: env `LUCIS_ROVER_RCLONE` / `LUCIS_ROVER_WINFSP`, PATH, WinGet, scoop, choco, Program Files; "Install with winget" (`Rclone.Rclone`, `WinFsp.WinFsp`, UAC prompt).
- UI `lucis-rover/src/cloud_ui.rs`: provider tiles → per-provider form (name, fields, folder, drive letter, connect at startup, read-only, sign in again when editing); errors shown in the dialog; body scrolls in small windows. Sidebar rows show letter badge + status dot; right-click Open / Connect / Disconnect / Edit / Remove. Entry points: sidebar "Add cloud connection…", command palette, This PC background menu.
- Verified with portable rclone 1.69.1 against local `rclone serve sftp`: tiles, form, save + server check (encrypted config confirmed), wrong password error in the dialog (not saved), sidebar row, mount failure reported when WinFsp is missing.
- **Needs manual check by the user:** install WinFsp (admin/UAC), then verify a real mount appears as a drive letter, and an OAuth sign-in (Google Drive/OneDrive/Dropbox) in the browser.
## Plugins (done; awaiting user review)
- User choices: script actions **and** WebAssembly; every hook (item/background menus, palette + shortcuts, toolbar, previews, list columns); a Settings → Plugins page; sample plugins. Reference: `docs/PLUGINS.md`.
- Crate `lucis-rover-plugins`: `manifest.rs` (plugin.toml schema + validation), `action.rs` (token expansion, PATH/PATHEXT `which`, `plan` → processes; PowerShell runs without `PSModulePath`), `wasm.rs` (wasmi 2 sandbox: no imports, 1e9 fuel, 256 MiB, 4 MiB output, fresh instance per call), `lib.rs` (`scan`, duplicate ids marked broken). 11 tests, including running the real samples.
- App `plugins_ui.rs`: global enabled-plugin set (`plugins_enabled` setting; new plugins start off), menu items, shortcuts (built-in shortcuts win), previews (`PreviewContent::Plugin` in Quick Look + details pane), Details-view columns (between Type and Size, dropped first when narrow, header right-click toggles them → `plugin_columns_hidden`), background `ColumnCache` worker, actions run on a thread → `Msg::PluginDone` (notify / clipboard / refresh), confirm dialog, Settings page (trust warning, Open folder / Reload / Install samples, per-plugin cards with switches and errors).
- Samples in `plugins/samples/` (embedded with `include_bytes!`): image-size (WASM column), hex-view (WASM preview), open-in-vscode, copy-sha256, resize-images. `scripts/build-plugins.ps1` rebuilds the .wasm files; the root workspace excludes `plugins/`.
- Also fixed: Quick Look showed the modified date as a raw `SystemTime { … }`.
- Verified by snapshots: Dimensions column, VS Code toolbar button, context menu items with icons and shortcut, hex/PE Quick Look on explorer.exe, Settings → Plugins page, Copy SHA-256 put the right hash on the clipboard.
- Note: wasmi is slow in debug builds (hex preview takes a few seconds); release is fine.
## Bookmarks (done; awaiting user review)

Chrome-like bookmarks replace Favorites. The address-bar star (or Ctrl+D) adds the bookmark and
opens a popup editor: Name, Folder (`a/b` nesting, chips for existing groups), Color tag, Note,
Shortcut **Ctrl+Alt+1..9** (user's choice — Ctrl+1..9 already switches tabs). Files and folders.
- `bookmarks.rs`: model + sanitize (dedupe, unique shortcuts, normalized folders), JSON in
  `bookmarks.json` written atomically via `Session::write_config`; migrates `session.favorites`
  on first load (session now writes `favorites: []`). Unit tests cover migrate/sanitize/groups.
- `bookmark_ui.rs`: popup (egui::Area, near-opaque frame, no ComboBoxes so outside-click works).
- `sidebar.rs`: BOOKMARKS section (toggle `side_bookmarks`, Settings › Sidebar), nested
  collapsible groups (Library glyph, context "Ungroup"), rows with color dot + shortcut badge,
  context menu Edit/Move up/Move down/Remove. File-list/tree context "Bookmark" / "Add bookmark".
- `app.rs`: `handle_keys` checks Ctrl+Alt+digit before Ctrl+digit (egui matches Ctrl loosely).
- Renaming a group was added later (item 19, `887553a`).

## Installer, updates, rollback, admin, Settings window (done; awaiting user review)

Reference: `docs/UPDATES.md`. User choices: Inno Setup; rclone bundled, with WinFsp,
Everything, Git and WSL as installer checkboxes plus an in-app Components page; update source
is GitHub Releases (default) or a custom URL/folder; Ed25519-signed packages; keep 3 versions;
"check at startup and tell me".
- `a49504f` Settings window: search box (filters rows on every page; "No settings match"),
  draggable and resizable.
- `fb4cee2` Run as administrator (`Cmd::RunAsAdmin`, pane `…` menu and palette; UAC
  relaunch at the same folder; title gets "(Administrator)").
- `3668bb8` Settings > Components: detect, install and update the tools via winget/wsl.
- `498d2ba` Launcher crate: versioned `app\<v>` layout, `versions.json`, falls back to the
  newest good version when one fails to start.
- `d4c6614` Updater (`update.rs`): check/download/verify (SHA-256 + Ed25519)/extract, config
  backup, rollback list with "Restart and switch", pruning; `lucis-rover-release` crate
  (keygen/sign); Settings > Updates page. Verified end to end with a test key and a folder
  source.
- `8811209` `installer/lucis-rover.iss`, `scripts/package.ps1` (rclone is fetched from GitHub
  releases because downloads.rclone.org fails TLS on this network), `scripts/release-key.ps1`.
  Verified: package built, silent install, launcher started the app, silent uninstall
  removed everything.
- **User to do:** commit `update-key.pub` (done: `e17f91b`, key at `%USERPROFILE%\.lucis-rover\release.key`).
  Push to GitHub, add secret `RELEASE_KEY`, then tag `v<version>` and
  `.github/workflows/release.yml` builds, signs and publishes the release (the repo name is
  built in as the default update source). Test the UAC flows (Run as admin, WinFsp/WSL installs)
  and the installer's winget checkboxes. Untested: Inno's `skipifdoesntexist` on the
  WindowsApps `winget.exe` alias, and the workflow itself (it needs a GitHub remote).
- Two-level signing keys (user's choice, TUF-style): the embedded `update-key.pub` is the
  **root** key, kept at `%USERPROFILE%\.lucis-rover\root.key` and meant to live offline. It
  certifies numbered **release** keys (`release\release-cert.json`, committed). `update.json`
  carries the certificate. Installs record the highest key number seen in `trust.json` and
  refuse older numbers. `scripts\release-key.ps1` rotates the key; `lucis-rover-release
  certify`; `sign --cert`. Release key #1 has been created. Tests in `update.rs`
  (`release_key_rotation`).
- Release automation (all four options the user picked): `ci.yml` checks on every push; the
  Release workflow has a one-click patch/minor/major bump (it commits, tags and publishes only
  after the checks and build pass); release notes come from the commit subjects since the
  previous tag; `release-key.ps1` commits, sets the `RELEASE_KEY` secret, pushes and offers a
  release. Tested locally: the bump logic, notes generation, and a rotation to key #2 in a
  throwaway clone (chain verified independently; a stale key is refused by `sign --cert`).
  Fixed the key-file permissions to (R,W,D) so retiring a key can rename it. Not tested: the
  workflows on GitHub (no remote yet). *(superseded 2026-12-25: the workflows have run on GitHub and published v0.1.0-v0.1.2; under git-flow the version bump moved to Start release / `scripts\set-version.ps1`, and `release-key.ps1` opens a PR instead of pushing, see "git-flow branching model" near the top.)*

## Milestone 1 — Browsing foundation (done)

**Core (`crates/lucis-rover-core`, no dependencies, unit tests in each module):**
- `listing.rs`: background directory lister; streams batches; only the latest request is delivered (stale results dropped).
- `pane.rs`: navigation (back/forward/up/refresh), view rebuild (throttled while loading), sort, filter, hidden toggle, Explorer-like selection (click/Ctrl/Shift, cursor, type-ahead).
- `path.rs`: address-bar input resolution (quotes, `%VAR%`, `~`, `/`, `D:`, relative, `..`), breadcrumbs, `\\?\` display stripping.
- `entry.rs`, `sort.rs` (natural sort, folders first), `filter.rs` (substring or `*`/`?`), `format.rs`, `history.rs`, `error.rs` (Win32 errors → plain-language messages).

**UI (`crates/lucis-rover`):**
- Toolbar (back/forward with history menus on right-click, up, refresh), breadcrumb address bar (click or Ctrl+L / Alt+D to type), filter box (Ctrl+F).
- Sidebar: Quick access, drives with usage bars, WSL distros (loaded off the UI thread).
- Virtualized sortable table, hidden/system items dimmed, context menu (Open, Copy path/name, Show in Explorer), status bar (counts, selection size, load time, warnings), error panel (Retry / Go back / Open file).
- Keyboard: Alt+←/→/↑, mouse back/forward, F5/Ctrl+R, Ctrl+H, arrows/PgUp/PgDn/Home/End (+Shift/Ctrl), Ctrl+A, Ctrl+Space, Enter, Backspace, Esc, type-ahead.
- `fonts.rs`: lazy script fallbacks; `snapshot.rs`: self-screenshot for smoke tests; `win.rs`: ShellExecute, Explorer reveal, drives, WSL, long-path expansion, critical-error dialog suppression.

**Measured (release, this machine):** `C:\Windows\System32` (4,863 items) lists in ~20–40 ms warm; ~41 MB private memory; 12 MB exe.

**Verified:** fmt + clippy clean, 12 tests pass, screenshots of System32, Unicode names (CJK, Korean, Hindi, Thai, Arabic, Hebrew, Greek, Cyrillic, emoji), error panel for a missing path, 8.3 short-path expansion.

## Milestone 2 — Navigation productivity (done)

- [x] core `tabs.rs`: generic `TabSet<T>` (open, close, reopen closed, move, cycle) + tests
- [x] core `fuzzy.rs`: subsequence fuzzy scorer (words in any order) + tests; `path.rs` `wsl_location
- [x] app `session.rs`: `%APPDATA%\LucisRover\session.json` (tabs per side, active side, split + ratio, favorites, recent, hidden toggle); `LUCIS_ROVER_CONFIG_DIR` overrides the folder
- [x] app `watch.rs`: `notify` watcher per visible tab, debounced refresh that keeps the selection
- [x] UI split into modules: `side.rs` (tab bar, toolbar, table, status bar per side), `sidebar.rs`, `commands.rs` (single command table = shortcuts + palette), `palette.rs`; dual pane with draggable splitter (double-click resets)
- [x] favorites (Ctrl+D / ☆ button, right-click to unpin or reorder) and recent folders in the sidebar
- [x] terminal here (Windows Terminal → PowerShell fallback; WSL paths open `wsl.exe --cd`)
- [x] command palette (Ctrl+Shift+P) and go-to (Ctrl+P): favorites, recent, open tabs, quick access, drives, WSL, subfolders of the current folder, plus typed-path autocompletion (`C:\Win` → children)
- [x] verified: fmt, clippy (0 warnings), 17 tests, release build, scripted UI tests

**Shortcuts added:** Ctrl+T / Ctrl+W / Ctrl+Shift+T (new, close, reopen tab), Ctrl+Tab / Ctrl+Shift+Tab / Ctrl+PgUp/PgDn, Ctrl+1…9, Ctrl+Enter (open folder in new tab), middle-click (new tab), Ctrl+\ (dual pane; F3 later went to the search box only), F6 (switch side), Ctrl+Shift+U (swap sides), Ctrl+Shift+O (show folder in other side), Ctrl+D (favorite), Ctrl+Shift+` (terminal), Ctrl+Shift+C (copy path), Ctrl+P / Ctrl+Shift+P, Esc in the filter clears it.

**Testing hooks:** `LUCIS_ROVER_TEST_KEYS="ctrl+p|text:prog fi|enter"` injects key steps (used by `scripts/screenshot.ps1 -Keys`), `LUCIS_ROVER_SNAPSHOT_DELAY` (ms), `LUCIS_ROVER_CONFIG_DIR`. Scripted checks that passed: go-to fuzzy + Enter, Ctrl+Enter new tab + favorite, palette toggles split, tab ops, typed path completion, hidden toggle, Esc clears the filter, even split layout, stable sidebar width. Memory stays ~41 MB private.

**Bugs found and fixed while testing:** first-frame page-size overflow (Rect::NOTHING), `"C:\"` CLI arg arriving as `C:"`, extra home tab when started with a folder, sidebar width creep (full-width progress bar in a resizable panel), uneven split widths, egui 0.38 `TextEdit` `has_focus()` returning false (use `memory.has_focus(id)`).
## Milestone 3 — Safe file operations (done)

Design: new crate `crates/lucis-rover-ops` (platform-neutral, tested with temp folders). Every operation is a list of primitive `Step`s (MkDir, Copy, Move, Link, RemoveDirIfEmpty, Trash, Restore, Delete). The planner builds them (dry run), the executor runs them on a worker thread and records the inverse steps, the journal keeps those for undo. OS services come through the `Platform` trait (Windows impl in the app).

- [x] (a) ops crate: `plan.rs` (dry run: totals, conflicts, free space, into-itself, "X - Copy" when duplicating in place, same-drive move = renames with folder merge), `exec.rs` (progress, pause/cancel via `Control`, conflict policies Ask/Skip/Overwrite/KeepBoth/ReplaceOlder, retry/skip/skip-all/cancel on errors, cross-drive move = copy + delete, XXH3 verify, overwritten files go to the Recycle Bin so undo restores them, undo compaction), `journal.rs`, `names.rs` (Windows name rules, unique names), `verify.rs`; core `FsErrorKind` gained InUse/DiskFull/AlreadyExists/Cancelled + `reason()`. 17 tests.
- [x] (b) Windows platform in the app (`crates/lucis-rover/src/winops.rs`; paths are expanded from 8.3 short names before recycling because `$I` files store long names; real Recycle Bin test is `#[ignore]`, run with `cargo test -p lucis-rover winops -- --include-ignored`): CopyFileExW with progress/cancel, Recycle Bin (SHFileOperationW; tickets = `$I` files in `$Recycle.Bin\<SID>`; restore = rename `$R`→original), "has Recycle Bin" check (fixed drives only), Restart Manager lock holders, free space, volume ids (GetVolumePathNameW), CF_HDROP clipboard with Preferred DropEffect (Explorer interop)
- [x] (c) UI (`jobs.rs` = job model/queue/commands, `ops_ui.rs` = transfer panel + dialogs + toast + drop overlay + inline rename field, `keyhook.rs`): F2 inline rename (stem pre-selected, invalid names rejected in place), Ctrl+Shift+N / toolbar `+📁` new folder (named inline), Del → Recycle Bin, Shift+Del permanent (confirm; also when the drive has no Recycle Bin), Ctrl+C/X/V with real CF_HDROP (works with Explorer both ways), Duplicate, Copy/Move to the other pane, files dropped from Explorer (Ctrl = copy, Shift = move, else Explorer's same-drive rule), review dialog when there are conflicts/problems/not enough space (policy radios, verify checkbox, Enter = Start), conflict dialog (sizes, dates, "(newer)", apply to all), error dialog (Try again / Skip / Skip all / Cancel, names the programs holding a file), transfer panel (progress, speed, ETA, pause/resume, cancel, "Start now" for queued jobs; one running job per volume, different volumes in parallel), toast with Undo, Ctrl+Z (undoes the latest journal entry), journal persisted to `journal.json`, closing while jobs run asks first; results are selected after each operation. Context menu gained Cut/Copy/Paste/Duplicate/Rename/Delete/Delete permanently/Copy or Move to other pane.
- [x] (d) verified: fmt + clippy clean, 37 tests + 1 ignored (real Recycle Bin), release build, scripted UI runs (new folder + name, F2, Ctrl+C/V duplicate, Del, Ctrl+Z restore, Shift+Del dialog, paste from a .NET-set clipboard → review → conflict dialog, 3 GB copy → transfer panel at ~845 MB/s, cut + paste into a subfolder), and real Win32 key messages through `scripts/sendkeys.py` (Down, Ctrl+C → Explorer-readable clipboard, Ctrl+V of a files-only clipboard, Ctrl+Z, Shift+Del).

**Why `keyhook.rs`:** egui-winit 0.38 turns Ctrl+C/X/V into Copy/Cut/Paste events (dropping the key), maps Shift+Del to Cut, and sends nothing for Ctrl+V when the clipboard holds only files. A window subclass records those chords and `raw_input_hook` turns them back into key events (only when no text field wants the keyboard).

**Shortcuts added:** F2, Ctrl+Shift+N, Del, Shift+Del, Ctrl+C, Ctrl+X, Ctrl+V, Ctrl+Z (Ctrl+Insert / Shift+Insert also copy/paste). Duplicate and Copy/Move to other pane are in the palette and the context menu.

**Bugs found and fixed while testing:** first new folder was "New folder (2)" (numbering started at 2), 8.3 short paths from other apps' clipboard data shown in the panel, "1 files"/"1 items"/"already exist" grammar.
## Milestone 4 — Storage dashboard & Windows mounts (implemented; hardware validation pending)

Design: new crate `crates/lucis-rover-storage` (platform-neutral: model + filesystem detection from raw superblock bytes, tested with synthetic images). Windows enumeration lives in the app (`winstorage.rs`) and works **unelevated**: disks/partitions via `\\.\PhysicalDriveN` opened with zero access + IOCTL_STORAGE_QUERY_PROPERTY / IOCTL_DISK_GET_DRIVE_GEOMETRY_EX / IOCTL_DISK_GET_DRIVE_LAYOUT_EX (all FILE_ANY_ACCESS); volumes via FindFirstVolumeW + GetVolumePathNamesForVolumeNameW + IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS; health/media type via WMI `MSFT_PhysicalDisk`; `subst` via QueryDosDeviceW. Reading raw sectors (to identify Linux filesystems precisely) needs admin, so unelevated the partition type GUID/MBR id is used ("Linux filesystem"), and the elevated helper refines it later. Privileged actions (drive letters, folder mount points; M5: wsl --mount) go through `crates/lucis-rover-helper`, started on demand with UAC and talking JSON lines over a named pipe the app creates.

- [x] (a) storage crate: model types, filesystem detection (ext2/3/4, Btrfs, XFS, swap, LUKS, LVM, NTFS, FAT12/16/32, exFAT, ReFS, ISO 9660, UDF), GPT/MBR partition type names, tests
- [x] (b) Windows enumeration (`winstorage.rs`): disks, partitions, volumes, mount points, bus/removable/media type, health, subst and network drives; labels `subst` capacity correctly
- [x] (c) UI: storage dashboard window (disk list, partition bar, details, actions) + sidebar device kinds, `subst` labels, ⏏ eject controls
- [x] (d) actions: safe eject (CM_Request_Device_EjectW, veto reason, programs running from the drive, our own watchers released first), mount ISO/VHD(X) through the Windows shell; detach image/physical eject remains unverified on hardware
- [x] (e) elevated helper + named-pipe protocol: assign/remove drive letter, add/remove folder mount point (safe path/unit validation covered; no privileged disposable-volume integration run yet)
- [x] (f) format, lint, tests, release build, storage inventory and dashboard smoke test, helper protocol negative test; update this log and commit

## Known issues / follow-ups

- The `Y:` folder alias now shows its target path instead of duplicating `C:` capacity.
- The elevated helper has no end-to-end privileged test on a disposable volume yet. *(superseded 2026-12-25, in part: on 2026-12-15 the helper attached, mounted, remounted writable and detached a disposable ext4 VHDX for WSL, `live_ext4_partition_mounts_reads_remounts_writes_and_detaches` in `services/wsl/mounts/tests.rs`. The VHDX folder-mount test, `live_disposable_vhd_is_listed_mounted_at_a_folder_and_ejected` in `lucis-rover-platform/src/storage.rs`, calls the platform API from an elevated shell, not through the helper, so the helper's drive-letter/mount-point requests still lack a live test.)* Do not exercise mount removal on the system disk; test on a disposable VHD with explicit authorization and verify reconnect/undo.
- File-operation audit (2026-12-11): redo is implemented (`features/jobs/controller.rs::redo_last`),
  unfinished transfers are persisted in protected `queue.json` and replanned on explicit Resume,
  and external drops use folder-row/tab/breadcrumb targets. Do not reimplement these from older
  milestone notes. Native recycling uses `IFileOperation` plus an extended/special-path direct
  adapter, not the older `SHFileOperation` 260-character-only path. Real long/special-path and
  `subst` recycle/restore still need authorized live verification; a passing owned-adapter test
  is not proof of those integrations. *(superseded 2026-12-25: both were verified live on 2026-12-15, and the `subst` run found and fixed a defect, see "Live integrations" near the top.)* Folder lock-holder reporting also remains a live check. *(superseded 2026-12-25: folder lock-holder reporting was verified live (owner confirmed))*
- Automated real-input tests need `scripts/sendkeys.py` (SendInput can't reach the window when the desktop is locked).
- Native shell icons/thumbnails are implemented in `ui/icons.rs` and the bounded headless
  `services/icon_loader` (built-in glyphs remain the loading/unavailable fallback).

## Optional integrations — Goal 02 (implemented; live installation validation deferred)

- Setup detects Everything, Git, rclone and WinFsp before offering absent prerequisites.
  Missing choices are selected by default; detected or unverified ones are disabled.
  Cloud installs only the missing rclone/WinFsp parts. Silent setup skips optional
  installations, and WSL is not an installer choice.
- Existing rclone files are not replaced or deleted during uninstall. The bundled
  binary is checked against rclone's signed SHA-256 manifest and pinned signing key;
  its MIT notice accompanies only a newly staged binary. Release CI verifies GnuPG.
- `scripts\test-installer.ps1` passes: source invariants, signing/checksum/hash rejection
  cases, GnuPG fallback resolution, and Inno compilation with owned stand-in payloads.
  PowerShell parsing and `git diff --check` pass.
- No installer, WinGet, UAC, registry change or reboot was exercised. Present/absent,
  offline/partial and interrupted-install UI behavior plus actual uninstaller preservation
  remain unverified without a disposable Windows VM. Goal 03 may proceed; this limitation
  remains an explicit final verification item.

## Optional integrations — Goal 03 (implemented; live validation deferred)

- Startup now performs read-only component discovery. Settings exposes status/recheck and
  disables Git, Everything, Cloud and Linux controls when requirements are missing or
  unverified without rewriting saved preferences. Windows Search service state is read
  separately; search engines honor effective readiness. Git status display/request paths
  are gated by detected Git readiness.
- Cloud has a separate persisted enable preference: disabling it blocks new connections
  and startup auto-connect while retaining existing mounts; re-enabling resumes eligible
  connections. WSL status distinguishes discovery, errors, no distro and detected distros;
  no distro is installed or WSL configuration changed implicitly.
- User decisions recorded: legacy settings without `cloud_enabled` keep connections enabled
  (independent of `side_cloud`), preserving prior behavior. The Linux toggle controls the
  sidebar only; This PC, Command Palette and Storage actions remain unchanged. WSL setup is
  explicit (`--install --no-distribution` or `--update`), discovery is read-only, and no
  distro is installed implicitly.
- Missing rclone is downloaded on demand and validated against its signed SHA-256 manifest
  using the embedded pinned key. ZIP extraction is bounded to expected files and publication
  never replaces an existing managed executable. The install is app-managed, not a separate
  system installation.
- Validation: **742 app tests passed / 10 ignored**; strict app all-target Clippy, app build,
  formatting and `git diff --check` pass. The 12-scene UI smoke passed on both actual glow and
  wgpu renderers; the Settings glow scene passes. Headless egui tests cover readiness changes,
  disabled preference preservation, no install on page render, and explicit Install-button
  action emission. No install action was selected in the native smoke.
- Follow-up decision/verification: legacy profiles keep Cloud enabled independently of
  `side_cloud`; a regression covers a hidden-sidebar legacy profile and an explicit disabled
  Cloud round trip. Runtime-missing versus runtime-installed/no-distro WSL status is distinct,
  and the Linux toggle is explicitly labeled sidebar-only. The fresh Settings glow smoke exits
  zero; no install action was selected.
- Actual installer, UAC, WSL distro, account, credential and mount effects remain untested;
  no system changes are claimed. Goal 03 implementation is complete, with live validation
  deferred.

## Optional integrations — Goal 04 (implemented; live validation deferred)

- Goals 03-04 implementation checkpoint: `54c8cab`. Next implementation goal is
  Goal 06 (Settings > About); Goal 05 remains the final release-verification gate. *(superseded 2026-12-25: Goal 06 was completed in `2fa060f`; only Goal 05 remains.)*
- Scope decision: the Linux toggle remains sidebar-only. Goal 04 will not add a global WSL
  enable/disable control or change This PC, Command Palette, Storage, or Linux mount behavior
  when sidebar visibility changes.
- Implemented the one-time long-path warning preference, app-only Windows Search behavior,
  dedicated Recycle Bin controls in Find Duplicates/Disk Usage, and distinct recycle versus
  permanent-delete confirmations. Normal Delete always tries recycling; fallback lists only
  known-unrecycled remaining paths and excludes confirmed receipts and uncertain effects.
- Implementation is complete. Focused fallback-state tests cover confirmed receipts,
  uncertain/overlapping paths, cancellation and queued prompts; the full app suite passes
  (**745 passed, 10 ignored**). Formatting, strict app all-target Clippy, app build and
  `git diff --check` pass. The 12-scene UI smoke passed on both actual glow and wgpu renderers.
- Live Recycle Bin interaction, Windows system-setting changes, installer/UAC and WSL
  distribution actions remain deferred. The fallback tests exercise report-to-prompt
  selection/queueing rather than an end-to-end injected native recycle flow.
  *(superseded 2026-12-25: the live Recycle Bin interaction, including the Delete fallback, was
  exercised end to end (owner confirmed); the other items remain deferred.)*

## How to resume

1. Read the root `CLAUDE.md`, then the Working agreement and Status sections at the top of this log.
2. Set up the toolchain per BUILDING.md (already installed on the original machine).
3. Confirm a clean state with the CI checks plus `--locked`: `cargo fmt --all -- --check`,
   `cargo clippy --workspace --all-targets --locked -- -D warnings` and
   `cargo test --workspace --locked`.
4. Unless the owner says otherwise, continue with the current priority listed in `CLAUDE.md`
   (fixing outdated documents). Optional-integration Goals 01-04 and 06 are implemented; only
   Goal 05 (release and regression verification) remains, and its remaining live installer,
   update, cloud and Recycle Bin scenarios are blocked until a disposable Windows VM is
   available (`docs\plans\optional-integrations\README.md`). Don't mark Goal 05 complete
   without live evidence. Record and verify each milestone here.
