# Progress log

Read this first when resuming. Specs: [REQUIREMENTS.md](REQUIREMENTS.md), design: [ARCHITECTURE.md](ARCHITECTURE.md), toolchain: [BUILDING.md](BUILDING.md).

## Working agreement

- Built autonomously, milestone by milestone (see the list in ARCHITECTURE.md).
- Usage limit: pause at 50% of the monthly plan, but finish a task already in progress. The agent can't read the plan-usage figure from inside a session, so it keeps working milestone after milestone and **commits + updates this log at the end of every milestone** — each commit is a safe point to stop or resume. The user watches usage with `/settings footer.showQuota on` (or `/usage`) and interrupts when it reaches 50%.
- Decisions already made (don't re-ask): Windows only; direct Linux partition access with read **and** write; formatting/repartitioning included later behind safety gates.

## Status

| Milestone | Status |
|---|---|
| 1. Browsing foundation | **Done** |
| 2. Navigation productivity (tabs, split pane, favorites, command palette, terminal-here, folder watching) | **Done** |
| 3. Safe file operations | In progress (a, b done) |
| 4–8 | Not started |

## Milestone 1 — Browsing foundation (done)

**Core (`crates/myproject-core`, no dependencies, unit tests in each module):**
- `listing.rs`: background directory lister; streams batches; only the latest request is delivered (stale results dropped).
- `pane.rs`: navigation (back/forward/up/refresh), view rebuild (throttled while loading), sort, filter, hidden toggle, Explorer-like selection (click/Ctrl/Shift, cursor, type-ahead).
- `path.rs`: address-bar input resolution (quotes, `%VAR%`, `~`, `/`, `D:`, relative, `..`), breadcrumbs, `\\?\` display stripping.
- `entry.rs`, `sort.rs` (natural sort, folders first), `filter.rs` (substring or `*`/`?`), `format.rs`, `history.rs`, `error.rs` (Win32 errors → plain-language messages).

**UI (`crates/myproject`):**
- Toolbar (back/forward with history menus on right-click, up, refresh), breadcrumb address bar (click or Ctrl+L / Alt+D to type), filter box (Ctrl+F).
- Sidebar: Quick access, drives with usage bars, WSL distros (loaded off the UI thread).
- Virtualized sortable table, hidden/system items dimmed, context menu (Open, Copy path/name, Show in Explorer), status bar (counts, selection size, load time, warnings), error panel (Retry / Go back / Open file).
- Keyboard: Alt+←/→/↑, mouse back/forward, F5/Ctrl+R, Ctrl+H, arrows/PgUp/PgDn/Home/End (+Shift/Ctrl), Ctrl+A, Ctrl+Space, Enter, Backspace, Esc, type-ahead.
- `fonts.rs`: lazy script fallbacks; `snapshot.rs`: self-screenshot for smoke tests; `win.rs`: ShellExecute, Explorer reveal, drives, WSL, long-path expansion, critical-error dialog suppression.

**Measured (release, this machine):** `C:\Windows\System32` (4,863 items) lists in ~20–40 ms warm; ~41 MB private memory; 12 MB exe.

**Verified:** fmt + clippy clean, 12 tests pass, screenshots of System32, Unicode names (CJK, Korean, Hindi, Thai, Arabic, Hebrew, Greek, Cyrillic, emoji), error panel for a missing path, 8.3 short-path expansion.

## Milestone 2 — Navigation productivity (done)

- [x] core `tabs.rs`: generic `TabSet<T>` (open, close, reopen closed, move, cycle) + tests
- [x] core `fuzzy.rs`: subsequence fuzzy scorer (words in any order) + tests; `path.rs` `wsl_location`
- [x] app `session.rs`: `%APPDATA%\myProject\session.json` (tabs per side, active side, split + ratio, favorites, recent, hidden toggle); `MYPROJECT_CONFIG_DIR` overrides the folder
- [x] app `watch.rs`: `notify` watcher per visible tab, debounced refresh that keeps the selection
- [x] UI split into modules: `side.rs` (tab bar, toolbar, table, status bar per side), `sidebar.rs`, `commands.rs` (single command table = shortcuts + palette), `palette.rs`; dual pane with draggable splitter (double-click resets)
- [x] favorites (Ctrl+D / ☆ button, right-click to unpin or reorder) and recent folders in the sidebar
- [x] terminal here (Windows Terminal → PowerShell fallback; WSL paths open `wsl.exe --cd`)
- [x] command palette (Ctrl+Shift+P) and go-to (Ctrl+P): favorites, recent, open tabs, quick access, drives, WSL, subfolders of the current folder, plus typed-path autocompletion (`C:\Win` → children)
- [x] verified: fmt, clippy (0 warnings), 17 tests, release build, scripted UI tests

**Shortcuts added:** Ctrl+T / Ctrl+W / Ctrl+Shift+T (new, close, reopen tab), Ctrl+Tab / Ctrl+Shift+Tab / Ctrl+PgUp/PgDn, Ctrl+1…9, Ctrl+Enter (open folder in new tab), middle-click (new tab), Ctrl+\ or F3 (dual pane), F6 (switch side), Ctrl+Shift+U (swap sides), Ctrl+Shift+O (show folder in other side), Ctrl+D (favorite), Ctrl+Shift+` (terminal), Ctrl+Shift+C (copy path), Ctrl+P / Ctrl+Shift+P, Esc in the filter clears it.

**Testing hooks:** `MYPROJECT_TEST_KEYS="ctrl+p|text:prog fi|enter"` injects key steps (used by `scripts/screenshot.ps1 -Keys`), `MYPROJECT_SNAPSHOT_DELAY` (ms), `MYPROJECT_CONFIG_DIR`. Scripted checks that passed: go-to fuzzy + Enter, Ctrl+Enter new tab + favorite, palette toggles split, tab ops, typed path completion, hidden toggle, Esc clears the filter, even split layout, stable sidebar width. Memory stays ~41 MB private.

**Bugs found and fixed while testing:** first-frame page-size overflow (Rect::NOTHING), `"C:\"` CLI arg arriving as `C:"`, extra home tab when started with a folder, sidebar width creep (full-width progress bar in a resizable panel), uneven split widths, egui 0.38 `TextEdit` `has_focus()` returning false (use `memory.has_focus(id)`).
## Milestone 3 — Safe file operations (in progress)

Design: new crate `crates/myproject-ops` (platform-neutral, tested with temp folders). Every operation is a list of primitive `Step`s (MkDir, Copy, Move, Link, RemoveDirIfEmpty, Trash, Restore, Delete). The planner builds them (dry run), the executor runs them on a worker thread and records the inverse steps, the journal keeps those for undo. OS services come through the `Platform` trait (Windows impl in the app).

- [x] (a) ops crate: `plan.rs` (dry run: totals, conflicts, free space, into-itself, "X - Copy" when duplicating in place, same-drive move = renames with folder merge), `exec.rs` (progress, pause/cancel via `Control`, conflict policies Ask/Skip/Overwrite/KeepBoth/ReplaceOlder, retry/skip/skip-all/cancel on errors, cross-drive move = copy + delete, XXH3 verify, overwritten files go to the Recycle Bin so undo restores them, undo compaction), `journal.rs`, `names.rs` (Windows name rules, unique names), `verify.rs`; core `FsErrorKind` gained InUse/DiskFull/AlreadyExists/Cancelled + `reason()`. 17 tests.
- [x] (b) Windows platform in the app (`crates/myproject/src/winops.rs`; paths are expanded from 8.3 short names before recycling because `$I` files store long names; real Recycle Bin test is `#[ignore]`, run with `cargo test -p myproject winops -- --include-ignored`): CopyFileExW with progress/cancel, Recycle Bin (SHFileOperationW; tickets = `$I` files in `$Recycle.Bin\<SID>`; restore = rename `$R`→original), "has Recycle Bin" check (fixed drives only), Restart Manager lock holders, free space, volume ids (GetVolumePathNameW), CF_HDROP clipboard with Preferred DropEffect (Explorer interop)
- [ ] (c) UI: F2 rename, Ctrl+Shift+N new folder, Del → Recycle Bin, Shift+Del permanent (confirm), Ctrl+C/X/V, copy/move to other pane, preview dialog when conflicts/space issues, conflict + error dialogs (with lock holders), transfer queue panel (per-drive serialization, pause/cancel), toast with Undo, Ctrl+Z, files dropped from Explorer, journal persisted to `journal.json`
- [ ] (d) verify, update this log, commit
## Known issues / follow-ups

- `Y:` shows the same capacity as `C:` (likely a subst/mapped drive onto C:) — label it as such in Milestone 4's storage work.
- Keyboard and mouse interactions were verified by code review and unit tests, not by automated UI input tests.
- File icons are generic glyphs; real shell icons (SHGetFileInfo, cached per extension) are planned with the `winshell` work.
- No folder watching yet (Milestone 2); press F5 to refresh.

## How to resume

1. Set up the toolchain per BUILDING.md (already installed on the original machine).
2. `cargo test; cargo clippy --all-targets` to confirm a clean state.
3. Pick the first unchecked milestone above; plan it in this file, implement, verify with `scripts/screenshot.ps1`, update this log, commit.
