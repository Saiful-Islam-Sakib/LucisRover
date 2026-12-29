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
   first 500 lines) are the latest state. Older entries are in
   `docs/archive/PROGRESS-to-2026-12-25.md`; search that by topic, don't read it through.
3. `docs/ARCHITECTURE.md`: its crate table is the accurate dependency graph. Also read the ADRs
   in `docs/adr/`.
4. `CONTRIBUTING.md`: rules, how to add a feature, git-flow.
5. `docs/BUILDING.md`: toolchain, environment variables, gated integration tests.
6. `docs/DESIGN_SYSTEM.md`: **before any UI work**. Which colours, text sizes, spacing, widgets and
   window kinds to use.

The docs were checked against the code on 2026-12-25 (see "Documentation state" below), but code
moves faster than docs. Check a claim against the code before relying on it.
`docs/FEATURE_GUIDE.md` is the source of truth for what ships. `docs/REQUIREMENTS.md` is a wish
list, not a status list. `design/*.html` are historical mockups, not the current visual target.

## Working agreement

- **Ask the owner before any `git push`, PR creation or merge.**
- **Work milestone by milestone.** At the end of each milestone, append a dated entry to
  `docs/PROGRESS.md` and propose a commit (see Git commits), so that every commit is a safe point
  to stop or resume. Never commit without the owner's approval.
  `PROGRESS.md` stays the running log; older entries move to `docs/archive/` when it grows long.
- **Keep every affected document current in the same PR.** That means `README.md`,
  `docs/FEATURE_GUIDE.md`, `docs/REQUIREMENTS.md`, `docs/TECHNICAL_GUIDE.md` (code map),
  `docs/ARCHITECTURE.md`, `docs/DESIGN_SYSTEM.md`, `docs/PLUGINS.md`, the `website/` pages and
  `docs/PROGRESS.md`. The website needs updating when features change, not just the guides.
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

## Git commits

- **Always ask for confirmation before running `git commit`**, whether it was triggered by
  `/commit` or by natural language. First show the list of files to be staged and the exact
  proposed commit message, then wait for explicit approval.
- Use the official [Gitmoji](https://gitmoji.dev) structure:
  `<emoji> [optional-scope]: <imperative summary>`. When no scope applies, leave out the scope
  and its colon. Examples: `✨ Add login flow`, `🐛 auth: Fix token expiry`.
- Pick the emoji strictly from `.claude/gitmojis.json`, based on the intent of the commit.
- Use Unicode emojis, not `:shortcodes:`.
- Keep the subject line under 72 characters, in the present-tense imperative mood.
- Omit `Co-Authored-By` trailers unless the user requests them.
- The tracked hook `.githooks/commit-msg` enforces the subject format. In a new clone, enable it
  with `git config core.hooksPath .githooks`. Never bypass it with `--no-verify`.
- `/commit` (`.claude/commands/commit.md`) runs this flow.

## Toolchain (this machine)

- Rust is pinned by `rust-toolchain.toml` (1.101.0, GNU host, with clippy, rustfmt and the
  `wasm32-unknown-unknown` target for `scripts\build-plugins.ps1`). CI installs the same version.
  Bumping it is a deliberate PR: change `channel`, run the checks and fix new lints.
  `.cargo/config.toml` sets `link-self-contained=yes`.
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
./scripts/ui-smoke.ps1 -Renderer wgpu -Viewport 1024x760   # 18 scenes by default; also try -Renderer glow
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
  delete or overwrite an unreadable file: move it aside (`<name>.damaged-<random>.json`), load the
  last good copy (`<name>.bak`) or the defaults, and say so in a notice. Never save over a file
  from a newer version. Windows and processes share the files; saves merge (owner, 2026-12-29).
- **Elevation:** privileged operations go only through the elevated helper, and the UI process
  never elevates itself for them. The one accepted exception is the user command "Open a new
  window as administrator" (`RunAsAdmin`, `commands.rs`), which relaunches the UI elevated at the
  user's explicit request.
- **Disk management** (format, create/delete/resize partition, initialize disk) is a shipped
  feature in `features/disk_management/`. It is off until the user enables "Disk management" in
  Storage, never offers the Windows system disk, requires typing `ERASE` to format, delete or
  initialize (`disk_management/state.rs`), and runs through
  `lucis-rover-helper/src/diskadmin.rs`, which checks everything again. Keep those safety gates.
- **UI follows `docs/DESIGN_SYSTEM.md`.** Read it before adding or changing any view. Reuse
  `ui/widgets` before drawing something new, keep visual variants as parameters, and take colours,
  text sizes and spacing from `ui/theme`. Add a new token, widget or pattern to that page in the
  same PR. The `ui/design_rules.rs` test fails on new hard-coded colours and font sizes. Generic
  design skills (web, CSS, Tailwind) don't override that page.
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

## Documentation state

On 2026-12-25 every document was checked against the code, clear errors were fixed, and stale
dated claims in `docs/PROGRESS.md` and the plans were annotated `*(superseded 2026-12-25: …)*`
instead of being rewritten. ADRs keep their original decision text, with a dated note added where
the code has moved on. Keep the docs accurate as you change code (see the working agreement).

Code changes from that review, merged into `dev` on 2026-12-25:

- #13: the tagging workflow is called "After merge to master" in `release.yml` and the release
  PR body (it was "Auto-tag").
- #14: the update downloader runs `%SystemRoot%\System32\curl.exe` by full path.
- #15: Settings > About shows the logo and links to the project page, issues and releases.
- #17: Windows' own programs (PowerShell, WSL, Explorer, Control Panel, `reg.exe`) start by full
  path through `lucis_rover_platform::system_info::system_tool`, including in the elevated
  helper. `winget`, `git` and Windows Terminal are user-installed and still start by name.
- #18: Clippy 1.101 fix (`then_some` in the job time estimate).

Other open items, recorded in PROGRESS and not yet scheduled:

- Goal 05: clean install, signed in-app update, repair, uninstall, offline install,
  already-equipped machine, accepted optional installs, About and Recycle Bin passed on
  2026-12-26 in the Hyper-V VM `LucisTest`. Cloud accounts (OneDrive) passed on 2026-12-27 there too.
- The findings from those runs were fixed on 2026-12-26 (see PROGRESS). Uninstall now asks
  about the bundled `tools\rclone.exe` and the WinGet packages setup installed (owner decision).
- `docs/LIVE_TESTS.md`: manual pre-release checks for the full-path launches (#17), the elevated
  helper, the narrow toolbar and disk management on a throwaway VHD. Sections 1 and 3 were run
  on 2026-12-25 on the host; 2.1, 2.2 and section 4 on 2026-12-26 in the Hyper-V VM
  `LucisTest` (host UAC elevates silently, so prompts need the VM), 1.9 and 2.3 there too. Every
  section has now passed. See PROGRESS.
- UI: the crash-report dialog shipped on 2026-12-26; a Narrator pass is not wanted (owner).
- WSL: copies within or between distributions keep Linux permissions, renamed copies included;
  Windows files have none to keep. Read-only, read-write and cold-start mounts passed in the VM.
- When OpenGL can't open the window, the app restarts itself with DirectX 12 (`main.rs`);
  checked live in a Hyper-V basic console session on 2026-12-26.
- Code signing: not pursued for now (owner, 2026-12-28, confirmed 2026-12-29); SignPath is
  dropped. Distribution is the unsigned setup from GitHub Releases only. WinGet publishing was
  dropped on 2026-12-29 (owner): a WinGet install still showed SmartScreen's "Windows protected
  your PC". The app still uses WinGet to install optional components (Everything, Git, WinFsp).
- The helper's 30-second limit on the drive-health PowerShell read ran out once, on the VM's
  first boot after setup; a later cold boot took 6.7 s, so the limit was kept.
