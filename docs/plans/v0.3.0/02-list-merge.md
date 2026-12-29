# Goal 02: lists of named items merge item by item

Status: **planned**. Depends on: none.

Problem: the three-way merge (`lucis-rover-services/src/persistence/store/merge.rs`) takes a
changed list whole, so two windows adding bookmarks at the same moment keep only the later list.

1. Opt-in per store: bookmarks, tags, workspaces, search folders, saved searches and Linux mounts
   merge their lists item by item, keyed by each item's identity (path or name, per store).
2. An item added on either side is kept; an item removed on either side is removed; an item both
   sides changed takes the later save. Order: this side's order, then the other side's additions.
3. The session (tabs), settings, undo history and transfer queue keep whole-list merging:
   mixing two windows' tabs or queues would be wrong.

Acceptance: unit tests for concurrent add/add, add/remove, edit/edit and reorder on each opted-in
store; whole-list stores unchanged (existing tests pass). Live (VM): bookmarks added in two
windows within one save interval are both kept.

Testing:

- Unit (`persistence/store/merge.rs` and per-store): add/add, add/remove, remove/remove,
  edit/edit (later save wins), reorder on one side, duplicates by identity; one test per opted-in
  store type proving its identity key; whole-list stores (session, settings, journal, queue)
  keep their current behaviour (existing tests unchanged).
- App: two `Configuration` owners on one folder adding different bookmarks before either saves
  both end with both bookmarks shown.
- Live (VM): bookmarks added in a normal and an administrator window within 2 seconds are both
  kept after both windows close and the app restarts.

**Every goal's commit** also passes: `cargo fmt --all -- --check`, `cargo clippy --workspace
--all-targets --locked -- -D warnings`, `cargo test --workspace --locked`; for UI changes
`scripts\ui-smoke.ps1` on wgpu and glow and `scripts\perf-gate.ps1`. Results go in the goal's
PROGRESS entry, split into verified live, unit-tested only and not run.
