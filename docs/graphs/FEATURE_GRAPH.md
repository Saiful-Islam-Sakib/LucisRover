# Feature knowledge graph

This graph answers **what users can do, which capabilities depend on others, and where the boundary lies**. Solid arrows mean *requires or leads to*; a dependency on an optional product does not mean Lucis Rover installs it automatically. See [feature/business guide](../FEATURE_GUIDE.md) for user workflows and [technical guide](../TECHNICAL_GUIDE.md) for implementation owners.

```mermaid
flowchart LR
    Browse["Local browsing: tabs + panes"] --> Views["Views + Details"]
    Browse --> Windows["Several windows + administrator window"]
    Browse --> Workspaces["Bookmarks + workspaces"]
    Browse --> Actions["File operations"]
    Browse --> Search["Built-in name/content search"]
    Browse --> Inspect["Quick Look + Properties"]
    Actions --> Preview["Plan + conflict review"]
    Actions --> Queue["Transfer queue"]
    Actions --> Undo["Journal / eligible undo"]
    Actions --> Bin["Recycle Bin page: restore / empty"]
    Actions --> Basket["Basket + batch rename"]
    Actions --> Compare["Compare + checksums"]
    Search --> Saved["Saved searches + tags"]
    Search --> Extra["Optional indexed sources"]
    Extra --> Everything["Everything indexer"]
    Extra --> WindowsSearch["Windows Search service"]
    Browse --> Terminal["Terminal tabs: PowerShell, cmd, Git Bash, WSL"]
    Browse --> Archive["Read-only archive tabs"]
    Archive --> Extract["Separate extract/compress jobs"]
    Browse --> Devices["Storage inventory + mount/eject"]
    Devices --> Helper["Validated helper + UAC for privileged work"]
    Devices --> DiskMgmt["Opt-in disk management: format/partition"]
    DiskMgmt --> Helper
    Devices --> Linux["Separate-disk Linux mount"]
    Linux --> WSL["WSL 2 + distro"]
    Browse --> Network["Windows network shares"]
    Browse --> Cloud["Cloud drive mounts"]
    Cloud --> Rclone["rclone"]
    Cloud --> WinFsp["WinFsp driver"]
    Views --> Settings["Settings + renderer + About"]
    Settings --> Plugins["Opt-in plugins"]
    Settings --> Updates["Signed app updates"]
```

## Nodes, entry points and requirements

| Node / group | User entry and effect | Depends on / boundary | Owner in code |
|---|---|---|---|
| Local browsing, tabs, panes | Address bar, folder listing, Back/Forward, Ctrl+T, Ctrl+\\, F6 | Accessible native filesystem | `app/navigation.rs`, `views/pane_view.rs`, `core/provider.rs` |
| Several windows | New window, Open a new window as administrator; each window has its own tabs and panes, and dialogs open in the window that started them | Settings, bookmarks and other saved lists are shared and merge between windows and processes; the administrator window keeps its own session, journal and queue | `app/windows.rs`, `ui/routing.rs`, `services/instance.rs` |
| Views and details | Details/icons/columns, sort/group, right details pane, remembered views | Metadata/Windows shell readers for some fields | `views/filelist/`, `views/details.rs`, `features/settings/pages/views.rs` |
| Bookmarks, tags, workspaces | Save/follow shortcuts, virtual tags, tab/pane layouts | Persisted app state; source paths can disappear | `features/bookmarks/`, `features/tags/`, `features/workspaces/` |
| Search, saved results, duplicates, usage | Folder/content search, saved virtual folders, progressive duplicate and disk usage scan | App index/decoders; permissions and I/O limits | `features/search/`, `features/search_folders/`, `features/duplicates/`, `features/disk_usage/` |
| Optional search sources | Choose/use Windows Search or Everything | In-box Windows Search service or separately installed/running Everything | `services/tools/`, platform search adapters |
| Preview/properties | Space Quick Look, Properties and metadata inspection | Supported formats/OS capabilities | `features/preview/`, `features/properties/` |
| File operations and undo | Plan copy/move/trash/rename/link; review conflicts; queue and undo eligible effects | Native source/destination, explicit confirmation for irreversible fallback | `features/jobs/`, `lucis-rover-ops` |
| Recycle Bin page | Sidebar entry lists the current user's deleted items on every drive; restore, delete permanently or empty after confirmation | Readable `$Recycle.Bin` records; operations run as queued jobs | `features/recycle_bin/`, `lucis-rover-platform/src/fs/recycle/` |
| Basket, compare, checksums | Collect across folders; compare panes/files; hash selection | Readable selected files; mutation only after separate action | `features/basket/`, `features/compare/`, `features/diff/`, `features/checksum/` |
| Archives | Browse supported archive formats read-only; separately extract/compress | Supported archive/codec and safety limits | `features/archive/`, `features/pack/`, `services/archive/` |
| Devices, images, eject, health | Inspect disks; mount supported volumes/images; safe eject | Windows device state and for privileged actions approved UAC/helper | `features/storage/`, `features/health/`, helper |
| Disk management | Format, create/delete/resize partitions, initialize a blank disk | Off until enabled in Storage; never the Windows system disk; typed `ERASE` confirmation; helper rechecks every target | `features/disk_management/`, `lucis-rover-helper/src/diskadmin.rs` |
| Linux distro/partition files | Browse WSL shares; explicitly mount separate Linux disk read-only or enable per-mount write | WSL 2 + distro + admin helper; mounted/system/removable disk exclusions | `services/wsl/`, `features/storage/`, helper |
| Network | UNC shares, mapping and disconnection | Network, Windows credentials and permissions | `features/network/` |
| Cloud | Configure/mount remote drives; app enable switch does not forcibly disconnect existing mount | rclone **and** WinFsp; account/network/driver availability | `features/cloud/`, `services/cloud/` |
| Terminal | Panel with one tab per shell session; + opens the default shell, a menu offers each shell found | The shell installed (PowerShell 7, Git Bash, a WSL distribution); Windows PowerShell and Command Prompt are in-box | `views/terminal.rs`, `services/terminal/` |
| Settings, integrations, About | Tune UI, renderer, search, components and notices | App settings can disable use but do not uninstall external software | `features/settings/`, `services/tools/` |
| Plugins | Opt in to manifest actions and Wasm previews/columns | User trusts action scripts; Wasm bounded and no imports | `features/plugins/`, `lucis-rover-plugins` |
| Updates and rollback | Signed app package verification, install next version, select or revert version | Configured trusted release/root key, launcher and signed package | `services/update.rs`, launcher, release tool |

## Constraint edges (important negative relationships)

| From | Is **not** |
|---|---|
| Archive browsing | Archive-member editing or a native folder with unrestricted mutation |
| Sidebar Linux toggle | WSL installation, disk mount or disablement of Windows features |
| Component enable switch | Uninstalling or replacing externally installed software |
| Update ZIP | Updating Git, Everything, rclone, WinFsp or WSL |
| WSL 2 separate-disk mount | Access to Linux partitions on the Windows system/dual-boot disk |
| Storage dashboard | Permission to format/repartition disks; that needs the separate, opt-in disk management feature and its gates |
| Passing unit/UI tests | Proof of a real cloud account, WSL disk, driver/reboot or signed installer/update scenario |

The [live test checklist](../LIVE_TESTS.md) lists the manual checks each release needs. Update both this graph and the guide whenever a feature's prerequisites, ownership or shipped state change.
