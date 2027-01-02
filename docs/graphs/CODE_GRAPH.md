# Codebase knowledge graph

This graph answers **which code owns a responsibility and what calls/depends on what**. Nodes denote current source components; edges are annotated by relationship, not an assertion that every external integration was tested. The [technical reference](../TECHNICAL_GUIDE.md) explains the flows; [architecture](../ARCHITECTURE.md) defines invariants.

## Crates and processes

```mermaid
flowchart LR
    Installer["Inno Setup installer"] -->|"places versioned payload"| Launcher["lucis-rover-launcher"]
    Launcher -->|"selects and starts"| App["lucis-rover: eframe UI"]
    App -->|"owns tasks and preferences"| Services["lucis-rover-services"]
    App -->|"plans and executes"| Ops["lucis-rover-ops"]
    App -->|"queries names"| Index["lucis-rover-index"]
    App -->|"indexes content"| Content["lucis-rover-content"]
    App -->|"loads plugin capabilities"| Plugins["lucis-rover-plugins"]
    App -->|"reads locations and models"| Core["lucis-rover-core"]
    App -->|"safe Windows facade"| Platform["lucis-rover-platform"]
    App -->|"UAC + validated local IPC"| Helper["lucis-rover-helper"]
    Helper -->|"identity and protocol"| Storage["lucis-rover-storage"]
    Helper --> Platform
    Helper --> Index
    Helper --> Launcher
    Launcher --> Services
    Launcher --> Platform
    Services --> Core
    Services --> Ops
    Services --> Platform
    Ops --> Core
    Ops --> Platform
    Index --> Core
    Index --> Platform
    Content --> Core
    Content --> Platform
    Plugins --> Platform
    Platform -->|"Windows only"| Storage
    Platform --> Core
    Storage --> Core
    Release["lucis-rover-release"] -->|"signs update artifacts"| Launcher
```

The diagram is a **responsibility graph**, not a substitute for Cargo's exact transitive dependency graph: for example, the app also imports other library crates, and release signing does not call the launcher executable. Check `Cargo.toml` files for exact compile-time edges. Only the platform crate allows `unsafe`; no library imports the UI binary.

## Internal app graph

```mermaid
flowchart TD
    Entry["main.rs: startup + renderer"] --> Bootstrap["app/bootstrap.rs: restore state"]
    Bootstrap --> Frame["app/frame.rs: event/frame loop"]
    Frame --> Commands["commands.rs + app/dispatch.rs"]
    Frame --> Windows["app/windows.rs + ui/routing.rs: several windows"]
    Windows --> Views
    Frame --> Views["views/: sidebar, list, panes, palette"]
    Frame --> Features["features/: owned feature state/view/controller"]
    Commands --> Admission["app/admission.rs: mutation gate"]
    Features --> Admission
    Features --> Workers["services/: owned background adapters"]
    Workers --> Native["platform/: safe facade"]
    Native --> OS["lucis-rover-platform: Windows APIs"]
    Workers --> Persistence["services/stores/: protected JSON"]
    Frame --> Shutdown["app/shutdown.rs: wait for accepted work"]
    Shutdown --> Persistence
    Views --> Widgets["ui/: theme, widgets, error summaries"]
    Features --> Widgets
```

| Edge | Mechanism / evidence | Invariant |
|---|---|---|
| Launcher → app | [`lucis-rover-launcher/src/main.rs`](../../crates/lucis-rover-launcher/src/main.rs) reads selected version, starts app and monitors startup health. | A failed new version can fall back; existing installed state is not silently discarded. |
| App startup → renderer | [`lucis-rover/src/main.rs`](../../crates/lucis-rover/src/main.rs) chooses glow or wgpu before `eframe::run_native`. | Environment override precedes saved choice; settings apply next launch. |
| Commands → feature controller | [`commands.rs`](../../crates/lucis-rover/src/commands.rs), [`app/dispatch.rs`](../../crates/lucis-rover/src/app/dispatch.rs). | Shared command registry feeds keyboard, palette, toolbar and menus. |
| Features → services → platform | [`features/`](../../crates/lucis-rover/src/features), [`services/`](../../crates/lucis-rover/src/services), [`platform/`](../../crates/lucis-rover/src/platform). | Views do not perform blocking native I/O; platform owns unsafe Windows calls. |
| Read request → latest result | [`core/tasks.rs`](../../crates/lucis-rover-core/src/tasks.rs). | Generation/cancellation prevent obsolete output from overwriting current state. |
| Accepted mutation → admission/shutdown | [`app/admission.rs`](../../crates/lucis-rover/src/app/admission.rs), [`app/shutdown.rs`](../../crates/lucis-rover/src/app/shutdown.rs). | Close waits for actual owned effects and explicit recovery instead of dropping uncertain outcomes. |
| Filesystem path → provider → listing | [`core/provider.rs`](../../crates/lucis-rover-core/src/provider.rs), [`features/archive/`](../../crates/lucis-rover/src/features/archive). | Virtual archive members never become fake native mutation targets. |
| Preferences/session → protected store | [`app/bootstrap.rs`](../../crates/lucis-rover/src/app/bootstrap.rs), [`services/stores/config.rs`](../../crates/lucis-rover/src/services/stores/config.rs), [`app/persistence.rs`](../../crates/lucis-rover/src/app/persistence.rs), [`persistence/store/merge.rs`](../../crates/lucis-rover-services/src/persistence/store/merge.rs). | Every window and process shares the files: saves merge other processes' changes (named lists item by item). Damaged or unreadable files are moved aside and the last good copy or defaults load; a newer version's file is never saved over. |
| Main window → extra windows | [`app/windows.rs`](../../crates/lucis-rover/src/app/windows.rs), [`ui/routing.rs`](../../crates/lucis-rover/src/ui/routing.rs), [`services/instance.rs`](../../crates/lucis-rover/src/services/instance.rs). | Each window has its own tabs and panes; dialogs, Settings and toasts draw in the window that started them. The administrator window keeps its own session, journal and queue files. |
| Content search → index | [`lucis-rover-content`](../../crates/lucis-rover-content/src/lib.rs), [`services/content_svc/`](../../crates/lucis-rover/src/services/content_svc). | One process writes the content index; the others read it and retry for the writer role. |
| App → privileged helper | [`lucis-rover-helper`](../../crates/lucis-rover-helper/src/main.rs), [`lucis-rover-storage`](../../crates/lucis-rover-storage/src/lib.rs). | Narrow typed, validated request with UAC; UI itself does not elevate for privileged work (sole exception: the user command "Open a new window as administrator", `Cmd::RunAsAdmin`; see ADR 0004). |
| Signed update → app → launcher | [`services/update.rs`](../../crates/lucis-rover/src/services/update.rs), [`UPDATES.md`](../UPDATES.md). | Trusted hash/signature and version state must precede launch; external tools are excluded. |

## Lookup index

| If you are changing… | Start here; then follow these edges |
|---|---|
| A window, or where a dialog opens | `app/windows.rs` → `ui/routing.rs` → `app/frame.rs` |
| A command, shortcut, keyboard priority | `commands.rs` → `app/dispatch.rs` → `app/overlays.rs` / `keymap.rs` |
| A tab, sidebar, address, archive listing | `app/navigation.rs` → `views/` → `core/provider.rs` → `services/` |
| File mutation, conflicts or undo | `features/jobs/` → `lucis-rover-ops/` → `app/admission.rs` / `app/shutdown.rs` |
| A background service or error | `core/tasks.rs` → owning `services/` module → `ui/message.rs` / `ui/widgets/errors.rs` |
| A Windows API or privileged disk action | `platform/` facade → `lucis-rover-platform/` → helper/storage protocol |
| Settings or persistence | `features/settings/pages/` → `services/stores/settings.rs` → `services/stores/config.rs` |
| Build, install or release | `scripts/package.ps1` → `installer/lucis-rover.iss` → launcher → update services |

**Maintenance:** when an edge changes, update its row and the affected Mermaid path. This graph documents **ownership and dependencies**; the [feature graph](FEATURE_GRAPH.md) documents user capabilities and prerequisites. Neither substitutes for the [live test checklist](../LIVE_TESTS.md).
