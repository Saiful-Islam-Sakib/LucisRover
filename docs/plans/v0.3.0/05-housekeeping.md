# Goal 05: housekeeping

Status: **planned**. Depends on: none.

1. Delete the local branches already merged into `origin/dev` (feature/address-star-overlap,
   cloud-cancel, cloud-folder-mounts, cloud-sidebar, cloud-ux, columns-terminal, leftovers,
   live-checks, no-hangs, reliability-and-windows, test-findings, ui-refresh, vm-findings, and
   local release/0.2.0), each after `git branch --merged origin/dev` or a merged-PR check.
2. Refresh `LEFTOVERS.md` (git-ignored, never committed): drop the WinGet steps, record what
   v0.3.0 closes and what stays open.
3. Prune any worktrees.

Acceptance: `git branch` lists only `dev`, `master` and the active branch; nothing unmerged deleted.

Testing:

- Before deleting: each branch appears in `git branch --merged origin/dev` (or its PR shows
  merged); any that doesn't is listed for the owner instead of deleted.
- After: `git branch` and `git worktree list` show only the expected entries; `LEFTOVERS.md`
  still git-ignored (`git check-ignore LEFTOVERS.md`).

**Every goal's commit** also passes: `cargo fmt --all -- --check`, `cargo clippy --workspace
--all-targets --locked -- -D warnings`, `cargo test --workspace --locked`; for UI changes
`scripts\ui-smoke.ps1` on wgpu and glow and `scripts\perf-gate.ps1`. Results go in the goal's
PROGRESS entry, split into verified live, unit-tested only and not run.
