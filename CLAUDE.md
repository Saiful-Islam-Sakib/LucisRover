# Lucis Rover: notes for Claude Code

Lucis Rover is an open-source (Apache-2.0) file and storage manager for **Windows only**,
written in Rust (edition 2024) with egui/eframe. The default renderer is glow. wgpu is used
automatically in Windows Sandbox and RDP sessions, and in CI. Plugins are WebAssembly modules run
by wasmi. It is a standalone app, not an Explorer shell replacement. The repository is public
on GitHub. The latest release is **v0.1.2**. The app version lives only in
`crates/lucis-rover/Cargo.toml`, and every other crate stays at 0.1.0.

Most of the project was built by GitHub Copilot CLI. Its transcript was lost: the org policy
disables cloud session storage, and the local events were dropped. Its working memory is
`docs/PROGRESS.md`. This file was rebuilt on 2026-12-25 from a review of every document, checked
against the code, with the owner's decisions where the docs disagreed.

## Read first

1. This file.
2. `docs/PROGRESS.md`: the **Working agreement** and **Status** sections at the top (about the
   first 240 lines) are the latest state. Search the rest by topic. Don't read all 7,300 lines.
3. `docs/ARCHITECTURE.md`: its crate table is the accurate dependency graph. Also read the ADRs
   in `docs/adr/`.
4. `CONTRIBUTING.md`: rules, how to add a feature, git-flow.
5. `docs/BUILDING.md`: toolchain, environment variables, gated integration tests.

**The docs are partly stale. Check claims against the code before relying on them.** The known
problems are listed under "Current priority" below. `docs/FEATURE_GUIDE.md` is the source of truth
for what ships. `docs/REQUIREMENTS.md` is a wish list, not a status list. `design/*.html` are
historical mockups, not the current visual target.

## Working agreement

- **Ask the owner before any `git push`, PR creation or merge.**
- **Work autonomously, milestone by milestone.** At the end of each milestone, commit and append a
  dated entry to `docs/PROGRESS.md`, so that every commit is a safe point to stop or resume.
  `PROGRESS.md` stays the running log. Pruning its stale sections is a separate, later task.
- **Keep every affected document current in the same PR.** That means `README.md`,
  `docs/FEATURE_GUIDE.md`, `docs/REQUIREMENTS.md`, `docs/TECHNICAL_GUIDE.md` (code map),
  `docs/ARCHITECTURE.md`, `docs/PLUGINS.md`, the `website/` pages and `docs/PROGRESS.md`. The
  website needs updating when features change, not just the guides.
- **Settled decisions; don't ask again:** Windows only. Linux partitions are read and written
  through WSL 2: read-only by default, read-write as an explicit choice per mount after a warning.
  Disk management (format and partitions) is a shipped feature (see below).
- **Report exactly.** Separate what was verified live from what was only unit-tested or
  deferred. Don't mark Goal 05 (release verification) complete without live evidence.

## Never touch

- `.lucis-rover.zip` in the repo root (git-ignored) and anything under
  `%USERPROFILE%\.lucis-rover\`. Treat them as secret key material: never open, move, copy,
  publish or commit them.
- Run `scripts\package.ps1`, `scripts\release-key.ps1` or the `lucis-rover-release`
  `keygen`/`certify`/`sign` subcommands **only when the owner asks in that conversation**. They
  use the real signing keys. Releases normally go only through the GitHub workflows.
- Tests must use owned temporary folders and never touch the real Recycle Bin, clipboard, disks
  or other processes. Ignored native integration tests need explicit opt-in variables (see
  `docs/BUILDING.md`). Don't enable them on your own.

## Toolchain (this machine)

- Rust `stable-x86_64-pc-windows-gnu` (1.100.1). The `wasm32-unknown-unknown` target is installed
  for `scripts\build-plugins.ps1`. There is no `rust-toolchain` file. `.cargo/config.toml` sets
  `link-self-contained=yes`.
- MinGW binutils (`windres`, `dlltool`, `as`) come from **WinLibs**
  (`%LOCALAPPDATA%\Programs\winlibs\mingw64\bin`). CI uses MSYS2 UCRT64 binutils instead, and both
  work. `build-support/windows_icon.rs` honours a `WINDRES` override.
- PowerShell 7 (`pwsh`) is installed. Inno Setup and GnuPG are **not** on PATH, so local
  packaging won't run here.

## Before every commit

These are the CI checks, plus `--locked` so that `Cargo.lock` never changes silently:

```powershell
cargo fmt --all                      # CI checks with: cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked      # rerun index/content timeouts with -- --test-threads=1
```

For UI changes, also run the steps CI's Regression workflow runs. The smoke script needs an
existing build:

```powershell
cargo build -p lucis-rover --locked
./scripts/ui-smoke.ps1 -Renderer wgpu -Viewport 1024x760   # 17 scenes by default; also try -Renderer glow
./scripts/perf-gate.ps1
```

Add a smoke scene (`ValidateSet` and the default list in `scripts/ui-smoke.ps1`) for each
user-visible feature. After UI changes that affect the website, re-run
`scripts\website-screenshots.ps1` and review every image before publishing.

## Architecture (verified 2026-12-25)

There are 12 crates under `crates/`. `plugins/` is outside the workspace.

| Crate | Role | Internal deps |
|---|---|---|
| `lucis-rover` | egui app binary (UI, features, app-side services) | all library crates |
| `-core` | panes, tabs, history, sort/filter, `provider`, `path_serde`, `tasks` | none |
| `-storage` | disk/volume model, helper protocol | core |
| `-platform` | **all** Win32/COM code and all `unsafe` | core, storage (Windows only) |
| `-ops` | planner, executor, journal, `names::same_entry`, `Platform` trait | core, platform |
| `-index` / `-content` | name index (MFT and walk) / Tantivy content index | core, platform |
| `-plugins` | manifest, discovery, wasmi runtime | platform |
| `-services` | protected `persistence`, change feeds, watch, updates, git, folder size | core, ops, platform |
| `-launcher` | version selection, rollback, signed updates | platform, services |
| `-helper` | elevated helper binary (mount, WSL disk, MFT, health, disk management) | index, launcher, platform, storage |
| `-release` | signing tool (`keygen`, `certify`, `check-key`, `sign`) | launcher |

`CONTRIBUTING.md`'s one-line layer rule is a simplification. Use the table above. A feature never
imports another feature's view, and nothing imports the app.

## Code rules

- **No `unsafe` outside `lucis-rover-platform`.** This is enforced by workspace lint
  `unsafe_code = "deny"`, by `#![forbid(unsafe_code)]` in every other crate, and by
  `clippy::undocumented_unsafe_blocks` in platform. Every unsafe block needs a `// SAFETY:`
  comment. Expose a safe API and call it from safe code. `crates/lucis-rover/src/platform/` is
  app-side *safe* adapters, not the platform crate.
- **Background work uses owned named tasks** (`lucis_rover_core::tasks`, re-exported in the app as
  `services::tasks`; `LatestQuery` for reads). Never call a bare `thread::spawn` outside tests.
  `thread::scope` / `spawn_scoped` *inside* a task body is allowed. Never drop a result silently.
  Report accepted mutations to `app/admission.rs` and `app/shutdown`.
- **Paths stay lossless:** use `PathBuf`/`OsString` and convert to text only for display. Persist
  with `lucis_rover_core::path_serde`. Use `ops::names::same_entry`, not a lexical comparison.
- **JSON config goes through the protected store** (`lucis-rover-services` `persistence`). Never
  overwrite an unreadable file with defaults.
- **Elevation:** privileged operations go only through the elevated helper, and the UI process
  never elevates itself for them. The one accepted exception is the user command "Open a new
  window as administrator" (`RunAsAdmin`, `commands.rs`), which relaunches the UI elevated at the
  user's explicit request.
- **Disk management** (format, create/delete/resize partition, initialize disk) is a shipped
  feature in `features/disk_management/`. It is off until the user enables "Disk management" in
  Storage, never offers the Windows system disk, requires typing `ERASE`, and runs through
  `lucis-rover-helper/src/diskadmin.rs`, which checks everything again. Keep those safety gates.
- Reusable widgets live in `ui/widgets`. Keep visual variants as parameters.
- Keep bug fixes and refactors in separate commits. A refactor must not change behaviour.
  Add focused tests that fail without the change.

## Adding a feature

Create `crates/lucis-rover/src/features/<name>/` with `state.rs` (renderer-free logic and tests),
`controller.rs` (`impl App` integration), `mod.rs`, and `view.rs` **only if it draws its own
view** (`box_search` has none). Larger features may split these into subfolders. Then:

- register it in `features/mod.rs`;
- add the state field in `app/state/features.rs` and its initial value in `app/bootstrap.rs`;
- add a line to the overlay table in `app/overlays.rs` if it's a window or dialog;
- add a line to `commands.rs`, with a `dispatch_<name>` handler in `app/dispatch.rs`, if it has a
  command;
- persist settings in `services/stores/settings.rs` or its own protected store;
- add a smoke scene and update the docs as listed in the working agreement.

`features/checksum/` is the compact example.

## Branches and releases

- git-flow; `dev` is the default branch. Create `feature/<name>` from `dev` and open a PR into
  `dev` (squash or rebase). The **Start release** workflow creates `release/x.y.z` and bumps the
  version with `scripts\set-version.ps1`. Running **Release** on that branch publishes
  `vX.Y.Z-rc.N` as a pre-release. Merging the release PR into `master` makes **After merge to
  master** tag `vX.Y.Z` and open a back-merge PR into `dev`. Use merge commits between long-lived
  branches. Nobody pushes directly to `master`, `dev` or `release/*`.
- Release notes: the workflow's automatic commit-subject notes are fine. Write
  `docs/release-notes/vX.Y.Z.md` only when the owner asks.
- The app updates from GitHub `/releases/latest`, which never returns an RC.
- Local refs may be stale: local `master` and the tags can lag `origin`, because v0.1.2 hasn't
  been fetched. Check against `origin` before reasoning about release state.

## Current priority: fix outdated docs

Unless the owner says otherwise, this is the next work. The 2026-12-25 review found the following.
Re-check each one before fixing it.

- **Disk management is documented as unshipped.** README "Work safely"/storage notes,
  `docs/FEATURE_GUIDE.md` (lines 17, 74), `docs/REQUIREMENTS.md:78`, `website/features.html`
  (~365) and `website/technology.html:105` all need fixing. The last one says the helper accepts
  only mount/remove/WSL-disk/MFT requests, but it also handles health and disk management.
- **"The UI never elevates"** (README:84, ADR 0004, ARCHITECTURE:14) needs the `RunAsAdmin`
  exception, and FEATURE_GUIDE should mention the command.
- **Scene count:** `docs/BUILDING.md:74` and `docs/PERF.md:96` say fourteen smoke scenes. There are
  17 (`markdown`, `table` and `table-raw` were added).
- **Stale PROGRESS/plan claims:** "repository is private" and "no release published"
  (`PROGRESS.md:182-183`, `:412`, `05-verification.md:46,55`). The logo is listed as deferred
  (`06-about.md`, plans README:45), but it shipped in `2515717`. "How to resume" at the end of
  PROGRESS is outdated.
- **`docs/UPDATES.md:111-113`:** it describes bumping with `cargo update` and pushing a tag. The
  real flow is Start release, `set-version.ps1` and the auto-tag.
- **`docs/BUILDING.md`:** the ignored-test table misses `table_count_speed` and three child
  entry-point tests. The env-var table misses `LUCIS_ROVER_INDEX_ROOTS`, `LUCIS_ROVER_RCLONE`,
  `LUCIS_ROVER_WINFSP`, `LUCIS_ROVER_NO_BROWSER`, `LUCIS_ROVER_UPDATE_REPO` and
  `LUCIS_ROVER_BUILD_ID`. Setup omits `rustup target add wasm32-unknown-unknown`.
- **`docs/PLUGINS.md:41`:** it should say ids allow *lowercase* letters, digits, `-` and `_`, 1–64
  chars (`manifest.rs:164`). The `{count}` token (only in `confirm`) is missing.
- **Website:** `features.html:451` says four sample plugins; there are five (`resize-images`).
- **Architecture docs:** the provider list omits `Archive` (ARCHITECTURE:66). "Every feature has
  view.rs" and "never thread::spawn" need the clarifications above. ARCHITECTURE:166 should give
  the full path `ui/fonts.rs`.
- **PRIVACY.md** doesn't mention that Markdown Quick Look can download a remote image (after
  per-image approval, via `System32\curl.exe`).
- **README** settings list omits Behavior and Files. FEATURE_GUIDE omits the SMART/health window,
  network discovery, checksum list files, Properties unblock/attributes, case-only renames,
  Ctrl+Shift+F2 batch rename and multiple windows.
- Release workflow text calls the tagging workflow "Auto-tag". Its name is "After merge to
  master".

Other open items, recorded in PROGRESS and not yet scheduled:

- Goal 05 live installer, update, cloud and Recycle Bin scenarios, which need a disposable VM.
- UI follow-ups: toolbar overlap on narrow panes, a crash-report dialog, high-DPI and
  accessibility passes, Settings glass contrast.
- WSL gaps: POSIX mode isn't preserved, `wsl --mount` and distro auto-start.
- SignPath Authenticode signing.
- Project/support links in Settings > About.
