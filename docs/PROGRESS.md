# Progress log

Read this first when resuming. Specs: [REQUIREMENTS.md](REQUIREMENTS.md), design: [ARCHITECTURE.md](ARCHITECTURE.md), toolchain: [BUILDING.md](BUILDING.md).

## Working agreement

- Built autonomously, milestone by milestone (see the list in ARCHITECTURE.md).
- Usage limit: pause at 50% of the monthly plan, but finish a task already in progress. The agent can't read the usage figure, so it **stops after each complete milestone** and waits for "continue". (Users can show it with `/settings footer.showQuota on`.)
- Decisions already made (don't re-ask): Windows only; direct Linux partition access with read **and** write; formatting/repartitioning included later behind safety gates.

## Status

| Milestone | Status |
|---|---|
| 1. Browsing foundation | **Done** |
| 2. Navigation productivity (tabs, split pane, favorites, command palette, terminal-here, folder watching) | Next |
| 3–8 | Not started |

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

## Known issues / follow-ups

- `Y:` shows the same capacity as `C:` (likely a subst/mapped drive onto C:) — label it as such in Milestone 4's storage work.
- Keyboard and mouse interactions were verified by code review and unit tests, not by automated UI input tests.
- File icons are generic glyphs; real shell icons (SHGetFileInfo, cached per extension) are planned with the `winshell` work.
- No folder watching yet (Milestone 2); press F5 to refresh.

## How to resume

1. Set up the toolchain per BUILDING.md (already installed on the original machine).
2. `cargo test; cargo clippy --all-targets` to confirm a clean state.
3. Pick the first unchecked milestone above; plan it in this file, implement, verify with `scripts/screenshot.ps1`, update this log, commit.
