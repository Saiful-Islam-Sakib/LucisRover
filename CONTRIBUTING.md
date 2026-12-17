# Contributing

Read `docs/ARCHITECTURE.md` and the decision records in `docs/adr/` first. `docs/PROGRESS.md`
is the running log of what is done and what is still open.

## Build and check

Rust toolchain and Windows SDK requirements are in `docs/BUILDING.md`. Before every commit:

```powershell
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Content- and name-index tests can time out under heavy parallel load; rerun them with
`-- --test-threads=1` before treating a timeout as a failure. For UI changes also run:

```powershell
cargo build -p lucis-rover
./scripts/ui-smoke.ps1                    # scripted scenes with asserted readiness
./scripts/perf-gate.ps1                   # coarse index performance budgets
```

Use `-Renderer wgpu` to exercise the other renderer; the report verifies which renderer
actually initialized. `-Reference <dir>` enables strict image comparisons, but fixture paths,
host diagnostics and DPI must also match (`scripts/screenshot-diff.ps1` does a single comparison).
See `docs/BUILDING.md` before running any ignored native integration test.

## Rules

- **Dependencies point one way:** app → services/features → ops/index/content/storage →
  platform/core. Nothing imports the app; a feature never imports another feature's view.
- **No `unsafe` outside `lucis-rover-platform`.** Add a safe platform API with a `// SAFETY:`
  comment on each unsafe block, then call it from an unsafe-free facade.
- **Keep paths lossless.** Use `PathBuf`/`OsString`; convert to text only for display. Persist
  paths with `lucis_rover_core::path_serde`. Use `ops::names::same_entry` (not lexical
  comparison) when deciding whether a mutation touches the same file.
- **Background work uses owned named tasks** (`lucis_rover_core::tasks`; `LatestQuery` for
  reads). Never `thread::spawn` directly, never drop a result silently, and make accepted
  mutations visible to `app/shutdown` and `app/admission`.
- **JSON configuration goes through the protected store** in `lucis-rover-services`
  (`persistence`). Never overwrite an unreadable file with defaults.
- **Reusable widgets live in `ui/widgets`.** Keep visual variants as parameters.
- **Bug fixes and refactors are separate commits.** A refactor commit must not change behavior.
- **Tests:** add focused cases that fail without your change; use owned temporary folders and
  clean them up. Don't touch the real Recycle Bin, clipboard, disks or other processes in tests.

## How to add a feature

1. Create `crates/lucis-rover/src/features/<name>/` with:
   - `state.rs`: renderer-free state and logic, with its tests;
   - `view.rs`: the egui view. It receives bounded state and returns a typed outcome enum;
   - `controller.rs`: `impl App` integration (opening, applying outcomes, polling tasks);
   - `mod.rs` declaring them.
2. Register the module in `features/mod.rs`.
3. Add the state field to `app/state/features.rs` (and its initial value in `app/bootstrap.rs`).
4. If it is a dialog or window, add one line to the table in `app/overlays.rs`; that also gives
   it keyboard ownership.
5. If it has a command, add one line to the table in `commands.rs` with its label, shortcuts,
   handler and enabled predicate, and the `dispatch_<name>` handler in `app/dispatch.rs`.
6. If it runs accepted mutations, report them to `app/admission.rs` and `app/shutdown`.
7. If it persists settings, add the field to `settings` or its own protected store.
8. Add a `docs/PROGRESS.md` entry and, if the feature is user-visible, a smoke scene in
   `scripts/ui-smoke.ps1`.

The checksum window is a compact example: `features/checksum/`, `app/state/features.rs`,
`app/overlays.rs` (`Checksums`) and `commands.rs` (`Checksums`).

## How to add a location type

Add a `Provider` kind and its capabilities in `crates/lucis-rover-core/src/provider.rs`, route
listing through `LocationProvider`, and record the decision in `docs/adr/` (see ADR 0008).
Keep virtual locations typed: never encode members as fake `PathBuf` addresses or populate a
native Pane with virtual mutation targets. Preserve bounded streaming/backpressure, cancellation,
explicit diagnostics and accepted-work lifetime. The archive backend is a read-only example;
the interface does not yet abstract every provider's metadata/read/mutation operation.

## Branches and pull requests

Don't push to `master` directly. Work on a branch (`feat/…`, `fix/…`, `ci/…`, `docs/…`), open a
pull request against `master`, and merge once **Checks** and **Regression** pass (and the
**Website** check, for site changes). Pull requests run the checks through the `pull_request`
trigger; pushes run them only on `master`, so each change is checked once per stage. The
website deploys only from `master`.

## Commits

Write an imperative subject (`fix(ops): …`, `feat(core): …`). Include in the body what was
verified and what was not exercised (hardware, administrator rights, real WSL, network).
