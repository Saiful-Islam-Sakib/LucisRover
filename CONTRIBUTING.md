# Contributing

Read `docs/ARCHITECTURE.md` and the decision records in `docs/adr/` first. `docs/PROGRESS.md`
is the running log of what is done and what is still open.

## Build and check

Rust toolchain and Windows SDK requirements are in `docs/BUILDING.md`; the Rust version is
pinned in `rust-toolchain.toml` for local builds and CI alike. Before every commit:

```powershell
cargo fmt --all                         # CI checks with: cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

Content- and name-index tests can time out under heavy parallel load; rerun them with
`-- --test-threads=1` before treating a timeout as a failure. For UI changes also run:

```powershell
cargo build -p lucis-rover --locked
./scripts/ui-smoke.ps1                    # scripted scenes with asserted readiness
./scripts/perf-gate.ps1                   # coarse index performance budgets
```

Use `-Renderer wgpu` to exercise the other renderer; the report verifies which renderer
actually initialized. `-Reference <dir>` enables strict image comparisons, but fixture paths,
host diagnostics and DPI must also match (`scripts/screenshot-diff.ps1` does a single comparison).
See `docs/BUILDING.md` before running any ignored native integration test.

**Optional:** `graphify-out/` holds a generated graph of the code: download `graph.html` and open
it in a browser, or read `GRAPH_REPORT.md`. It is a snapshot and can lag behind the code, and some
links are inferred and can be wrong, so check them against the code. To rebuild it, install
[Graphify](https://github.com/Graphify-Labs/graphify) and run `/graphify crates` in your AI
assistant. Its parse cache lands in `crates/graphify-out/`, which is git-ignored and excluded from the
Cargo workspace (`exclude` in the root `Cargo.toml`).

## Rules

- **Dependencies point one way.** Inside the app: features/views → app-side `services/` →
  library crates (`services/` never imports `ui`, `views`, `features` or `app`). Between crates:
  app → launcher → services → ops/index/content/plugins → platform → storage → core (platform
  uses storage only on Windows); the `helper` (index, launcher, platform, storage) and `release`
  (launcher) binaries also sit on top. The exact edges are the crate table in
  `docs/ARCHITECTURE.md`. Nothing imports the app; a feature never imports another feature's view.
- **No `unsafe` outside `lucis-rover-platform`.** Add a safe platform API with a `// SAFETY:`
  comment on each unsafe block, then call it from an unsafe-free facade.
- **Keep paths lossless.** Use `PathBuf`/`OsString`; convert to text only for display. Persist
  paths with `lucis_rover_core::path_serde`. Use `ops::names::same_entry` (not lexical
  comparison) when deciding whether a mutation touches the same file.
- **Background work uses owned named tasks** (`lucis_rover_core::tasks`; `LatestQuery` for
  reads). Never call a bare `thread::spawn` outside tests (`thread::scope`/`spawn_scoped`
  inside an owned task body is fine), never drop a result silently, and make accepted
  mutations visible to `app/shutdown` and `app/admission`.
- **JSON configuration goes through the protected store** in `lucis-rover-services`
  (`persistence`). Never delete or overwrite an unreadable file: move it aside, load the last good
  copy or the defaults, and say so.
- **Start Windows' own programs by full path.** Windows looks in the application's folder
  before System32 for a bare name like `wsl.exe`, so use
  `lucis_rover_platform::system_info::system_tool` (add a `SystemTool` variant for a new one).
  Programs the user installs (`winget`, `git`, Windows Terminal) have no fixed folder and are
  still started by name; the in-app terminal starts `pwsh.exe` from the `PATH` entry it found.
- **UI follows `docs/DESIGN_SYSTEM.md`.** Read it before adding or changing a view. Reusable
  widgets live in `ui/widgets`; keep visual variants as parameters. Colours, text sizes and
  spacing come from `ui/theme`, and a test (`ui/design_rules.rs`) fails on new hard-coded colours
  and font sizes.
- **Bug fixes and refactors are separate commits.** A refactor commit must not change behavior.
- **Tests:** add focused cases that fail without your change; use owned temporary folders and
  clean them up. Don't touch the real Recycle Bin, clipboard, disks or other processes in tests.

## How to add a feature

1. Create `crates/lucis-rover/src/features/<name>/` with:
   - `state.rs`: renderer-free state and logic, with its tests;
   - `view.rs`, only if the feature draws its own view (`box_search` has none): the egui view.
     It receives bounded state and returns a typed outcome enum;
   - `controller.rs`: `impl App` integration (opening, applying outcomes, polling tasks);
   - `mod.rs` declaring them. Larger features may split these into subfolders.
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
9. Update every document the change affects in the same PR: `README.md` highlights,
   `docs/FEATURE_GUIDE.md`, `docs/REQUIREMENTS.md`, `docs/TECHNICAL_GUIDE.md` (code map),
   `docs/ARCHITECTURE.md`, `docs/DESIGN_SYSTEM.md` (new widget, token or UI pattern),
   `docs/PLUGINS.md` and the `website/` pages.

The checksum window is a compact example: `features/checksum/`, `app/state/features.rs`,
`app/overlays.rs` (`Checksums`) and `commands.rs` (`Checksums`).

## How to add a location type

Add a `Provider` kind and its capabilities in `crates/lucis-rover-core/src/provider.rs`, route
listing through `LocationProvider`, and record the decision in `docs/adr/` (see ADR 0008).
Keep virtual locations typed: never encode members as fake `PathBuf` addresses or populate a
native Pane with virtual mutation targets. Preserve bounded streaming/backpressure, cancellation,
explicit diagnostics and accepted-work lifetime. The archive backend is a read-only example;
the interface does not yet abstract every provider's metadata/read/mutation operation.

## Branches and releases

The project follows git-flow. Nobody pushes to `master`, `dev` or `release/*` directly: every
change arrives through a pull request whose **Checks** and **Regression** pass (plus the
**Website** check for site changes). Repository rulesets enforce this; only the repository
admin can bypass them, for emergencies. A pull request that changes only `docs/`, `graphify-out/`
or Markdown files in the repository root skips the jobs, and GitHub counts them as passed;
`THIRD-PARTY-NOTICES.md` is compiled into the app, so changing it runs everything.

```
feature/*  --PR-->  dev  --Start release-->  release/x.y.z  --PR-->  master  --tag vX.Y.Z--> Release
                     ^                       (version bump,                |
                     |                        RC pre-releases)             |
                     +------------- automatic back-merge PR <--------------+
hotfix/x.y.z (from master) -- RC pre-release -- PR --> master -- tag -- back-merge PR --> dev
```

| Branch | Created from | Merged into | Purpose |
|---|---|---|---|
| `dev` | (long-lived) | `release/*` | Default branch; all development is integrated here. |
| `feature/<name>` | `dev` | `dev` | One feature, fix or chore each. |
| `release/x.y.z` | `dev` | `master` | Stabilizes one release; testers test its RCs. Deleted after merging. |
| `hotfix/x.y.z` | `master` | `master` | Urgent fix for the published release. Deleted after merging. |
| `master` | (long-lived) | `dev` (back-merge) | Published releases only; every merge is tagged `vX.Y.Z`. |

**Merge method:** squash or rebase is fine for `feature/*` pull requests into `dev`. Between the
long-lived branches (`release/*` or `hotfix/*` into `master`, and the back-merge into `dev`)
always use **Create a merge commit**; squashing there breaks the shared history and makes
every later back-merge conflict.

### Day to day

git-flow-next (`git flow`) starts branches from the right base with the right prefix; the
shared configuration is committed in `.gitflow`. Finish branches through pull requests, not
`git flow ... finish` (protection blocks the local merges it makes).

```powershell
git flow init --shared          # once per clone: loads .gitflow into .git/config
git flow feature start my-change
# ...commit...
git push -u origin feature/my-change
gh pr create --base dev
```

Without git-flow: `git switch dev; git pull; git switch -c feature/my-change`.

### Releasing

1. **Start:** Actions > **Start release** > Run workflow (from `dev`; patch / minor / major or an
   exact version). It creates `release/x.y.z` from `dev`, bumps the version in its first commit
   and opens the pull request into `master`.
2. **Test:** optionally add `docs/release-notes/vX.Y.Z.md` on the branch. Actions > **Release**
   > Run workflow on `release/x.y.z` builds a release candidate `vX.Y.Z-rc.N` and publishes it
   as a GitHub **pre-release** for testers (in-app updates never offer pre-releases). Fix
   problems on the release branch, through pull requests into it, and build another RC.
3. **Ship:** merge the pull request into `master` with a merge commit. **After merge to master**
   tags `vX.Y.Z`, which starts **Release** (publishes the latest release), and opens the
   back-merge pull request from `master` into `dev`; merge that with a merge commit too.

### Hotfixes

```powershell
git flow hotfix start 0.1.3                 # hotfix/0.1.3 from master
scripts\set-version.ps1 -Version 0.1.3      # first commit: the version bump
git commit -am "Start hotfix v0.1.3"
# ...fix and commit...
git push -u origin hotfix/0.1.3
gh pr create --base master --title "Hotfix v0.1.3"
```

Build an RC for testers with Actions > **Release** > Run workflow on `hotfix/0.1.3`, then merge
into `master` with a merge commit; tagging and the back-merge into `dev` happen automatically.

### Automation token

Tags and pull requests created with a workflow's built-in token don't start other workflows, so
**Start release** and **After merge to master** use the repository secret `FLOW_TOKEN`: a
fine-grained personal access token limited to this repository with **Contents** and **Pull
requests** read/write. Create it under GitHub > Settings > Developer settings > Fine-grained
tokens, then `gh secret set FLOW_TOKEN`. Renew it before it expires; without it those two
workflows stop with an explanatory error and you can tag or open the back-merge by hand.

## Commits

Use the [Gitmoji](https://gitmoji.dev) structure `<emoji> [optional-scope]: <imperative summary>`,
for example `✨ Add login flow` or `🐛 auth: Fix token expiry`. Pick the emoji from
`.claude/gitmojis.json`, use the Unicode emoji (not a `:shortcode:`) and keep the subject under 72
characters. The tracked hook checks this; enable it once per clone with
`git config core.hooksPath .githooks`. Merge, revert and fixup commits are exempt. Commits made
before 2026-12-25 use the older `fix(ops): …` style.

Include in the body what was verified and what was not exercised (hardware, administrator rights,
real WSL, network).
