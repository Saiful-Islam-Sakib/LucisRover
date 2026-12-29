# Goal 01: one search-index writer across processes

Status: **done** (2026-12-29, verified live; see `docs/PROGRESS.md`). Depends on: none.

Problem: every process opens the Tantivy writer (`lucis-rover-content/src/store.rs`, `writer()`).
A second process (the administrator window, or two versions during an update) fails with
`LockBusy`, and `services/content_svc/worker.rs` shows "Couldn't remove … Failed to acquire
Lockfile" in the status bar. Seen in the rc.1 run and in the quiet-configuration VM run.

1. The process that gets the writer lock writes the index. Any other process opens it read-only:
   searches keep working, writes are skipped.
2. A busy lock is a state, not an error: no status-bar error, at most a quiet note that another
   window keeps the index up to date.
3. The read-only process retries the lock quietly (on its normal index schedule) and takes over
   writing when the other process closes; its reader reloads to see the other process's commits.

Acceptance: unit tests with owned temp folders: a second store on the same folder is read-only
with no error; it takes over after the first closes; searches in the read-only store see the
writer's committed documents. Live (VM): a normal and an administrator window together show no
index error, and content search works in both.

Testing:

- Unit (`lucis-rover-content`, owned temp folders): second store on the same folder opens
  read-only with no error; its searches find documents the writer committed after a reload; it
  takes over writing after the first store closes; a writer crash (dropped without close) leaves
  the lock takeable. Existing store tests still pass (rebuild, corrupt-index, close).
- App (`content_svc`): a busy lock produces no status-bar error and no notice.
- Live (VM): normal + administrator window open on folders being indexed for 2 minutes: no
  index error in either status bar; content search finds a new file's text in both.

**Every goal's commit** also passes: `cargo fmt --all -- --check`, `cargo clippy --workspace
--all-targets --locked -- -D warnings`, `cargo test --workspace --locked`; for UI changes
`scripts\ui-smoke.ps1` on wgpu and glow and `scripts\perf-gate.ps1`. Results go in the goal's
PROGRESS entry, split into verified live, unit-tested only and not run.
