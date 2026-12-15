# Goal 06: About and software information

Status: **planned**; branding decisions listed below remain deferred.
Depends on: 01, 03. Commit: pending. Verification: pending.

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
| App logo | User will supply it later | Ask for the asset; do not generate or substitute branding |
| Copyright | Decide later | Ask for the owner, starting year and displayed text |
| Project/support/issues links | Skip for now; ask later | Omit links until approved; do not expose private-repo links as public support |

Also ask if implementation reveals a design or behavior decision not covered here.
Questions must use the TUI and include a concrete example. Deferred content must not
be presented as finalized; record its resolution in this file and the tracker.

## Work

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
