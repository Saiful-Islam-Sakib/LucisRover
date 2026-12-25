# Goal 06: About and software information

Status: **complete**; Apache-2.0 copyright and authority are confirmed. The logo shipped
app-wide in `2515717` (executables, window icon, installer, website, README) but is not shown
in Settings > About. Project/support/issue links are still absent from Settings > About.
The logo and project/issues/releases links are added on `feature/about-logo-links`
(`ffbecdd`, 2026-12-25), pending merge into `dev`.
Depends on: 01, 03. Implementation commit: `2fa060f`. Verification: recorded below.

## Approved scope and copy

- Add an **About** page in Settings, not a standalone dialog or additional menu command.
- Keep the existing Updates section and its behavior unchanged. Do not put update
  controls in About or remove them from Updates.
- Product name: **Lucis Rover**.
- Author line: **Developed By Saiful Islam Sakib**.
- User-supplied description, reproduced without editorial changes:

  > Lucis means clear and glowing with light—reflecting our sleek, frosted-glass design and clutter-free layout—while also carrying the initials of creator Saiful Islam Sakib (SIS). Rover stands for fast, effortless exploration, helping you find and organize any file on your Windows PC in an instant.

- Show the running app version, build ID/commit when available and architecture.
- Show version information for **installed or bundled external applications only**:
  rclone, WinFsp, Everything, Git and the WSL runtime. This is not a list of every
  application on the PC. An installed but disabled or stopped component still qualifies;
  absent optional components remain discoverable in Settings > Components, not in this list.
- Include third-party credits and license notices for redistributed dependencies,
  including compiled Rust libraries and bundled tools. These notices are distinct from
  the installed-external-application version list.
- Provide version/diagnostic information that is **previewed before the user copies it**.
- The selected license for Lucis Rover's original code is **Apache-2.0**. This planning
  change does not apply or replace licenses in source files or dependency artifacts.

## Deferred decisions: ask the user before supplying content

| Item | User decision so far | Action before publishing |
|---|---|---|
| App logo | User will supply it later *(superseded 2026-12-25: the logo was designed with the user and shipped in `2515717`, see `assets/brand/`; Settings > About does not display it)* | Ask for the asset; do not generate or substitute branding |
| Copyright | `Copyright 2026 Saiful Islam Sakib`; user confirmed authority to apply Apache-2.0 | Apply to original project code; retain third-party terms |
| Project/support/issues links | Skip for now; ask later | Omit links until approved; do not expose private-repo links as public support *(superseded 2026-12-25: the repository has been public since 2026-12-17, `docs/PROGRESS.md` "Public open-source publication"; the installer links to the repository, issues and releases in `installer/lucis-rover.iss`; Settings > About still has no links)* |

Also ask if implementation reveals a design or behavior decision not covered here.
Questions must use the TUI and include a concrete example. Deferred content must not
be presented as finalized; record its resolution in this file and the tracker.

## Work

All six work items below are implemented. The completion record documents the audit scope,
offline notice generation and final verification; Goal 05 remains the release gate.

1. Add About to the existing Settings navigation, search/filter routing and theme/layout
   conventions. Reuse shared widgets, version metadata and the component service.
   Merely opening About must not install, update or start an optional application.
2. Derive the running version from build metadata rather than manually maintained display
   strings. Capture build ID/commit and target architecture reproducibly; show build
   identity as unavailable when a source archive lacks it rather than inventing a value.
   Keep the app's displayed version consistent with the existing updater.
3. Reuse the capability snapshots from Goal 01 and the owned detection from Goal 03;
   no executable invocation or filesystem probing during rendering. Refresh through
   the existing owner and retain explicit diagnostics. Do not hide a confirmed installed
   component just because its version query failed: show "Version unavailable" with
   the diagnostic. Do not label failed/unknown installation detection as "Not installed."
4. Preview a bounded summary containing app version, available build ID, architecture,
   Windows version and installed component versions. Exclude usernames, local file paths,
   account names, credentials, logs, serial numbers and other machine identifiers.
   Copy only after the user acts on the preview; cancel must not change the clipboard.
   Route copying through the checked platform adapter and report failure explicitly.
5. Apply the approved Apache-2.0 license to the original project at implementation time
   after confirming copyright details and authority to license the code. Review actual
   release-target dependencies, assets, bundled files and optional distributions. Preserve
   their own license terms and required notices; do not relabel third-party code as ours.
   Dependency metadata includes MPL-2.0 and alternative license expressions, so a metadata
   scan alone is not a finished redistribution audit.
6. Package the required license/credit material so it remains accessible offline in the
   installed app, update packages and supported portable layouts. Leave absent deferred
   links/logo out instead of shipping broken URLs or fabricated assets.

## Acceptance and evidence

- Settings navigation/filter tests reach About, with no change to the Updates page or
  its actions, startup checks, restart, rollback and error handling.
- App version/build/architecture are accurate for release, development and missing-commit
  builds. Test the metadata behavior, not a hard-coded version constant.
- Installed/bundled, disabled, stopped, absent and version-query-failed component cases
  render the correct inventory; component versions are not SDK versions or guessed values.
- Preview/cancel/copy tests cover exact bounded output, omitted sensitive fields and
  clipboard failures. Use injected clipboard effects unless a real mutation is approved.
- Native UI smoke covers About on both renderers, including a narrow layout and long
  supplied description. The notices remain readable offline.
- Record approved branding, licensing review, implementation commits and exact verification
  here; update the tracker. Final release verification remains Goal 05.

## Completion record (2026-12-16)

- Added searchable Settings > About without moving or changing Updates. The page shows the
  approved product description/author, app version, available build ID, target architecture,
  Windows version, and installed/bundled optional-component versions from the existing
  detection snapshot. Unknown/failed detection is not presented as absence. Diagnostic copy
  remains preview-before-copy, bounded and excludes local paths, account names and raw errors.
- Applied the user-approved `Copyright 2026 Saiful Islam Sakib` and Apache-2.0 to original
  project code. Added the official Apache-2.0 `LICENSE` and project `NOTICE`.
- Audited the Windows x64 MSVC Cargo graphs for the app, helper and launcher using
  cargo-about 0.9.3 with `--offline --locked --fail`. The merged
  `THIRD-PARTY-NOTICES.md` is 708,715 bytes and contains 127 exact-text/SPDX groups with
  package/version attribution. Every package in the three `cargo tree --edges normal`
  release graphs was present in its report; reports may additionally include build-only
  dependencies. Reviewed the nonstandard MPL-2.0, Ubuntu-font-1.0 and bzip2-1.0.6 entries;
  their attributed packages and full license texts are included. The report generator is
  `scripts/generate-third-party-notices.ps1`; it requires cargo-about only when maintainers
  regenerate notices, not to build or run Lucis Rover.
- The verified optional rclone payload keeps its upstream MIT text at
  `tools\rclone-LICENSE.txt`; separately installed optional applications are not redistributed
  by Lucis Rover and retain their publishers' notices.
- `scripts/package.ps1` stages `LICENSE`, `NOTICE` and `THIRD-PARTY-NOTICES.md` alongside the
  app, so the portable layout, installer source and update ZIP use the same offline materials.
  `scripts/test-installer.ps1` verified exact SHA-256 contents in a test update ZIP and
  successfully compiled the installer with owned stand-in application/tool binaries.
- Verification: `cargo test -p lucis-rover --bin LucisRover about` passed four tests;
  `cargo clippy -p lucis-rover --all-targets -- -D warnings`,
  `cargo build -p lucis-rover`, `cargo fmt --all -- --check` and `git diff --check`
  passed. `pwsh -NoLogo -NoProfile -File scripts\test-installer.ps1` passed. The
  `about` and 640x400 `about-narrow` scenes passed on both actual glow and wgpu renderers.
- Not claimed: a production signed release, a real installer execution, or a full Goal 05
  regression gate. Logo and support/project links remain deferred as approved.
  *(superseded 2026-12-25: the logo shipped in `2515717` outside Settings > About; About still
  shows neither the logo nor project/support links, see
  `crates/lucis-rover/src/features/settings/pages/about.rs`)*
