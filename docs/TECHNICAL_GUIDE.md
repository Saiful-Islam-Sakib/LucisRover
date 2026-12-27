# Technical reference: implemented system

This is the engineering companion to the [feature/business guide](FEATURE_GUIDE.md). It maps the current user-facing surface to source modules, runtime flows and safety boundaries. For normative contracts consult [ARCHITECTURE.md](ARCHITECTURE.md), [ADRs](adr/README.md), [BUILDING.md](BUILDING.md), [PLUGINS.md](PLUGINS.md) and [UPDATES.md](UPDATES.md). For *verified versus pending* behavior consult [PROGRESS.md](PROGRESS.md) and [Goal 05](plans/optional-integrations/05-verification.md). A source path documents where behavior lives, not that a live hardware scenario was exercised.

## Code and process topology

The Cargo workspace (`Cargo.toml`) builds twelve crates. Only `lucis-rover-platform` admits `unsafe`; the app and other crates forbid it. Dependencies point from the app toward feature-neutral services and native adapters, never toward the UI from a library.

| Crate | Technical responsibility |
|---|---|
| [`lucis-rover`](../crates/lucis-rover/src/main.rs) | Windows eframe/egui binary; composed `App` state, views, features, startup and renderer selection. |
| [`lucis-rover-core`](../crates/lucis-rover-core/src/lib.rs) | Lossless path/provider model, panes, tabs, sorting, history, cancellation and named tasks. |
| [`lucis-rover-services`](../crates/lucis-rover-services/src/lib.rs) | Headless state/changed-scope and protected persistence/update infrastructure. |
| [`lucis-rover-ops`](../crates/lucis-rover-ops/src/lib.rs) | File-operation planning/execution, journal, comparison, duplicate and usage algorithms. |
| [`lucis-rover-index`](../crates/lucis-rover-index/src/lib.rs) | MFT/directory-walk name index, queries and cache. |
| [`lucis-rover-content`](../crates/lucis-rover-content/src/lib.rs) | Decoding and Tantivy-backed document/content index. |
| [`lucis-rover-platform`](../crates/lucis-rover-platform/src/lib.rs) | Win32/COM/WinRT and filesystem/shell/storage/network/credential adapters. |
| [`lucis-rover-storage`](../crates/lucis-rover-storage/src/lib.rs) | Storage facts, filesystem detection and helper protocol. |
| [`lucis-rover-plugins`](../crates/lucis-rover-plugins/src/lib.rs) | Plugin manifest/model and Wasm runtime. |
| [`lucis-rover-helper`](../crates/lucis-rover-helper/src/main.rs) | On-demand elevated helper for approved mount/disk/index actions. |
| [`lucis-rover-launcher`](../crates/lucis-rover-launcher/src/main.rs) | Installed-version selection, startup-health checks and rollback. |
| [`lucis-rover-release`](../crates/lucis-rover-release/src/main.rs) | Release key/certificate/package-signing commands. |

Within the app, `app/` owns lifecycle/admission/shutdown; `features/<name>/` owns renderer-free state, a view (only when the feature draws its own) and controller; `services/` owns app-side asynchronous adapters; `views/` composes panes/sidebar; `ui/` supplies theme, reusable widgets and readable failure presentation; `platform/` is the unsafe-free facade over the platform crate. `commands.rs` registers labels, shortcuts, handler and availability once for keyboard, toolbar, menus and palette. `app/overlays.rs` defines dialog priority and keyboard ownership. See [code graph](graphs/CODE_GRAPH.md) for executable relationships.

## Startup, rendering, state and failures

1. Installed `LucisRover.exe` is the **launcher**, which reads `versions.json`, starts `app\<version>\LucisRover.exe`, holds a version-use lease and can mark a version bad if startup never acknowledges. Direct development/portable launches skip the installed layout. See `lucis-rover-launcher/src/main.rs` and `lucis-rover/src/services/update.rs`.
2. `main.rs` performs early update/lifecycle handling, resolves the initial location losslessly, discovers app directories, reads the saved graphics choice before creating eframe, and runs the app. **Automatic** uses glow/OpenGL on ordinary desktops and wgpu/DirectX 12 for `WDAGUtilityAccount`/Remote Desktop sessions. The `LUCIS_ROVER_RENDERER` override wins for test/diagnostic launches; an explicit Settings choice applies on the next launch. This policy is a known-environment selection, **not** a general black-frame detector; a rebuilt Sandbox run is pending.
3. `app/bootstrap.rs` restores session and Settings using `services/stores/config.rs`. Normal writes use revisioned protected stores, bounded reads, explicit conflict/recovery and background publication; invalid/future files are retained. The app persists session, views, workspaces, search and component preferences separately.
4. `core::tasks` gives each worker a name, generation, cancellation and explicit completion/panic result. `LatestQuery` admits newest reads without replacing the state with stale replies. Accepted mutations are owned through completion and included in `app/admission.rs`/`app/shutdown.rs`. Filesystem and external-process work must not block egui rendering.
5. `ui/message.rs` shortens raw diagnostic text for user-facing summaries; `ui/widgets/errors.rs` preserves full detail in a collapsed/selectable/copyable section. It is presentation, not an error suppressor. Fatal UI-thread panics go through `crash.rs`: the panic hook keeps the report in memory, `main` catches the unwinding `run_native`, saves the report and asks to show it (`LUCIS_ROVER_TEST_PANIC=1` triggers one for live checks).

## Feature-to-implementation map

| Surface | Entry points and core mechanism | State, dependencies and restrictions |
|---|---|---|
| Folder navigation, tabs, split pane | `commands.rs`, `app/navigation.rs`, `app/tabs.rs`, `views/pane_view.rs`, `views/filelist/` and `core/{pane,tabs,provider}`. Native listings stream bounded batches. | `PathBuf`/`OsString` and `path_serde` preserve native names; source provider and permissions determine actions. |
| Address, history, quick access | `views/sidebar.rs`, `views/navtree.rs`, `services/{places,tree_children,path_completion}.rs`, `ui/places.rs`. Each asynchronous lookup owns a generation and failure. | Missing WSL shares are optional absence; actual discovery errors remain visible. |
| Views, details and visual controls | `views/filelist/` (Details columns: `geometry.rs` `fit_columns`, `header.rs` column menu, `services/column_facts.rs` background dates/owner/media reads; choice in `Settings::detail_columns`), `views/details.rs`, `views/strip_fit.rs` (which pane toolbar buttons fit, down to an empty left side at the 640-point minimum; the rest move to More), `features/settings/pages/{appearance,views}.rs`, `ui/theme/`. Responsive column fitting clips item painting without rewriting saved widths. | UI zoom and renderer selection are preferences; high-DPI/accessibility acceptance is still open. |
| Shortcuts, palette, terminal | `commands.rs`, `keymap.rs`, `views/palette.rs`, `views/terminal.rs`, `services/terminal.rs`, `app/overlays.rs`. | Keyboard ownership follows overlay priority; external shells run with the user's permissions. |
| Bookmarks, tags, recent, workspaces | `features/{bookmarks,tags,workspaces}/`, `services/stores/`, `app/state/navigation.rs`. Named workspaces persist tab/pane layouts; tags live in app data. | Saved paths may be unavailable later; a virtual tag/workspace is not a filesystem folder. |
| Folder/name search | `features/box_search/`, `features/search/`, `services/index_svc/`, `lucis-rover-index`. Optional MFT first scan goes through validated helper; directory walk remains available. | Index readiness and query sources are explicit; Everything and Windows Search only when detected/enabled. |
| Content/saved search | `lucis-rover-content`, `services/content_svc/`, `features/{search,search_folders}/` and `services/search_scopes.rs`. Background decoding/indexing and request ownership prevent old results replacing new ones. | File types and Windows source availability vary. |
| Duplicate/usage scan | `features/{duplicates,disk_usage}/`, `lucis-rover-ops`. Bounded traversal, progressive hashing and usage aggregation run off the UI thread. | I/O/permissions and symlink policies apply; not a claim about every drive's performance. |
| Previews, Properties, metadata | `features/{preview,properties}/`, `services/{preview,details}.rs`, `platform/` image/shell adapters and content decoders. Selection changes invalidate owned reads. Markdown: `services/preview/markdown{.rs,/images.rs}` + `features/preview/markdown/`. CSV/TSV: `services/preview/table.rs` (64 KiB streaming quote-aware parser, `memchr` fast path, cancellable background count publishing row→offset checkpoints) + `features/preview/table/`. | Unsupported/unreadable content yields explicit failure; shell codecs may depend on Windows. |
| Copy/move/delete, queue and undo | `features/jobs/`, `lucis-rover-ops::{plan,exec,journal}` and `app/{admission,shutdown}.rs`. Dry-run/conflict and free-space checks precede accepted effects; receipts/journal track reversible work. | Delete normally attempts Recycle Bin; unsupported recycling asks before permanent fallback. Permanent deletion is separately confirmed. |
| Rename, links, basket | `features/{rename,basket}/`, `app/dispatch.rs`, `lucis-rover-ops` and platform filesystem link APIs. | Identity-aware mutation uses `ops::names::same_entry`; Windows filesystem/link privileges vary. |
| Compare, diff, checksum | `features/{compare,diff,checksum}/`, `lucis-rover-ops`. Background comparisons/hash verification; editable diff saves have explicit guards. | Never silently mutate during read-only comparison. |
| Archives and compression | `features/archive/`, `services/archive/`, `features/pack/`, `services/zipjob.rs`, `core::provider::{Location,ArchiveLocation}`. Bounded archive catalog streams virtual entries; opening one extracts a temporary copy. | Archive tabs cannot turn member names into native mutation paths. Compression/extraction are separate jobs; catalog is read-only. |
| Storage and health | `features/{storage,disk_management,health}/`, `lucis-rover-storage`, `platform/winstorage.rs`, `lucis-rover-helper`. Helper validates typed requests and disk/volume identity over a one-use local pipe. | Windows system/boot/recovery/app disks and ambiguous Linux targets are protected; disk management (format/partition/initialize) is off until enabled in Storage, requires typing `ERASE` and is rechecked by `lucis-rover-helper/src/diskadmin.rs`. |
| Linux access | `services/wsl/`, `features/storage/`, `lucis-rover-helper` and `core::provider`. Helper attaches a whole separate disk; Linux-side `lsblk` resolves partition; mounted files are exposed via `\\wsl.localhost`. | Requires WSL 2, admin consent and a distro. Read-only default; read-only, read-write and a cold-WSL mount passed live in a VM on a throwaway disk (2026-12-26). Typical same-disk dual boot unsupported. Copies within or between distributions get their sources' permissions afterwards, renamed copies included (`keep_linux_modes` in `features/jobs/controller.rs`, `linux_copy_pairs`/`copy_linux_modes` in `services/wsl.rs`). |
| Network/cloud | `features/network/`, `services/cloud/`, `features/cloud/`, platform network/credential adapters. Windows network shares use OS mappings; cloud uses rclone with WinFsp, mounting each connection at a folder or a drive letter (`Conn::folder`, `mounts/backend.rs` `Target`). | Live account/network/driver scenarios need validation; enabled preference does not uninstall tools or forcibly unmount accepted connections. |
| Plugin actions and Wasm | `features/plugins/`, `lucis-rover-plugins`, `services/plugins.rs`. Manifest discovery is bounded; script actions execute separately; Wasm preview/column modules use resource limits and no imports. | New plugins start disabled; scripts run with user permissions. See [PLUGINS.md](PLUGINS.md) for ABI and budgets. |
| Settings, integrations, About | `features/settings/pages/`, `services/tools/`, `services/stores/settings.rs`, `features/settings/pages/about.rs`. Detection/readiness is separate from app-side enablement and sidebar visibility. | Everything/Git/WinFsp installer actions use WinGet; Cloud also needs rclone; WSL install is explicit; About includes offline notices. |
| Install/update/release | `installer/lucis-rover.iss`, `scripts/package.ps1`, `services/update.rs`, `lucis-rover-services::updates`, launcher, release tool. Verify hash, root-certified release key and package signature before publishing a version; launcher can roll back bad startup. | Release ZIP updates **only Lucis Rover**; external apps remain separately owned. Published releases (v0.1.0–v0.1.2) carry Ed25519-signed update packages; binaries are not Authenticode-signed yet. A genuine A→B in-app update passed in a VM on 2026-12-26; after it the app updates the per-user Apps & features entry (`lucis-rover-launcher/src/uninstall_entry.rs`). |

## Location, safety and ownership contracts

`core::provider::classify` separates local filesystem, WSL, shares, FTP and app pages (the `Archive` provider comes only from a typed `Location::Archive`); provider capabilities describe implemented operations, **not** live permissions. `Location` distinguishes native addresses from `ArchiveLocation` (native container + validated case-sensitive member). The shared `LocationProvider::list` is a bounded, cancellable **listing** interface, not a universal read/write API. Archive tab panes have no native current/selection. Mounted cloud drives are ordinary Windows volumes or folder mount points; remote protocol support is not implied by provider names. Read [ARCHITECTURE.md#location-providers](ARCHITECTURE.md#location-providers).

The unelevated app accepts a privileged action only through an on-demand helper with versioned allow-listed IPC, a one-use pipe, process identity checks and validated paths/partition IDs. Privileged and externally consequential tests are gated; mock/stand-in coverage is not evidence that a physical disk, WSL mount, cloud account or installer driver path is safe on a particular machine. See [REQUIREMENTS.md](REQUIREMENTS.md) and [Goal 05](plans/optional-integrations/05-verification.md).

## Build, test and extend

Follow [BUILDING.md](BUILDING.md) for Rust GNU/MinGW prerequisites on this Windows workspace; installed users do not need a compiler. Minimum targeted tests precede full gates:

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build --workspace --locked
.\scripts\ui-smoke.ps1 -Renderer glow
.\scripts\ui-smoke.ps1 -Renderer wgpu -Viewport 1024x760
.\scripts\perf-gate.ps1
```

`scripts/test-installer.ps1` checks installer source/stand-in compilation; it does **not** execute real setup. `.github/workflows/ci.yml` and `regression.yml` supply hosted gates; `release.yml` is a separate signing/publishing path. Do not run ignored native tests, destructive storage commands, guest installer scripts or `scripts/release-key.ps1` on a shared machine without the specific prerequisites and authorization. The key script can push/alter release configuration; use disposable keys and guest-local sources for test signing.

To add a feature: put renderer-independent state, an egui view returning a typed outcome (only if the feature draws its own view) and an App controller under `features/<name>/`; register commands and overlay/keyboard ownership, add any accepted task to admission/shutdown, persist via the protected store, then add focused tests and a UI smoke scene. See [CONTRIBUTING.md](../CONTRIBUTING.md). To add a provider: preserve native names and typed virtual locations, extend core capabilities/listing without pretending archive/cloud/remote mutation is universally implemented, then record an ADR.
