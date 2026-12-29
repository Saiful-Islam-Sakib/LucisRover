# Goal 06: PR, v0.3.0 RC and release

Status: **in progress** (2026-12-29). Depends on: 01–05.

1. Open the one PR `feature/v0.3.0` into `dev`; merge after CI and the owner's approval.
2. Run **Start release** with `0.3.0` (creates `release/0.3.0` and the release PR into `master`),
   then **Release** on that branch to publish `v0.3.0-rc.N`.
3. Check the RC in the VM `LucisTest`:
   - in-app update from 0.2.0 keeps every setting, bookmark, tag, workspace and the undo history
     (first release whose store reads older files);
   - silent upgrade and the launcher's DirectX 12 restart keep the RC (nothing marked bad);
   - an administrator window uses `session-admin.json` and, after an undoable action,
     `journal-admin.json`; a normal window and it show no index error (goal 01);
   - bookmarks added in two windows are both kept (goal 02); dialogs open in the right window
     (goal 03);
   - tool windows (Storage, Drive health, Properties, Quick Look, Archive, Checksums, Compare,
     Disk usage) open, move and reopen where left;
   - the interactive uninstall asks about rclone and the WinGet packages, and keeps `%APPDATA%`.
4. Merge the release PR into `master` with the owner's approval; **After merge to master** tags
   `v0.3.0` and opens the back-merge PR into `dev`, merged after CI.

Acceptance: `/releases/latest` returns v0.3.0; every check above recorded in `docs/PROGRESS.md`
as verified live, unit-tested only or not run.

Testing:

- PR into `dev`: every CI check green (build, checks, ui-smoke, perf) before merging.
- Release workflow: `scripts/test-installer.ps1` passes inside **Release**; the RC's assets and
  checksums are published.
- VM: each item in step 3 run and recorded with its result; a failure stops the release and
  becomes a fix on `release/0.3.0` (bug fix PR), then a new RC.
- After release: `/releases/latest` returns v0.3.0; the back-merge PR's CI is green.

**Every goal's commit** also passes: `cargo fmt --all -- --check`, `cargo clippy --workspace
--all-targets --locked -- -D warnings`, `cargo test --workspace --locked`; for UI changes
`scripts\ui-smoke.ps1` on wgpu and glow and `scripts\perf-gate.ps1`. Results go in the goal's
PROGRESS entry, split into verified live, unit-tested only and not run.
