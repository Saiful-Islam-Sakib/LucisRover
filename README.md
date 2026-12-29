<p align="center">
  <img src="assets/brand/lucis-rover.svg" alt="Lucis Rover logo" width="96" height="96">
</p>

<h1 align="center">Lucis Rover</h1>

<p align="center">
  An open-source file and storage manager for Windows, licensed under Apache-2.0.
  Browse with tabs or two panes, inspect files, plan and undo operations, search across folders,
  and manage supported storage and integrations from one app.
</p>

<p align="center">
  <strong>Developer:</strong> <a href="https://github.com/Saiful-Islam-Sakib">Saiful Islam Sakib</a>
</p>

<p align="center">
  <a href="https://www.rust-lang.org/"><img alt="Rust" src="https://img.shields.io/badge/Rust-language-000000?logo=rust&logoColor=white"></a>
  <a href="https://www.egui.rs/"><img alt="egui" src="https://img.shields.io/badge/egui-GUI-5B4BDB"></a>
  <a href="https://www.microsoft.com/windows"><img alt="Windows" src="https://img.shields.io/badge/Windows-platform-0078D4?logo=windows&logoColor=white"></a>
  <a href="https://webassembly.org/"><img alt="WebAssembly plugins" src="https://img.shields.io/badge/WebAssembly-plugins-654FF0?logo=webassembly&logoColor=white"></a>
  <a href="https://github.com/features/actions"><img alt="GitHub Actions" src="https://img.shields.io/badge/GitHub_Actions-CI%2FCD-2088FF?logo=githubactions&logoColor=white"></a>
</p>

<p align="center">
  <a href="docs/FEATURE_GUIDE.md">Features</a> ·
  <a href="docs/TECHNICAL_GUIDE.md">Technical guide</a> ·
  <a href="docs/BUILDING.md">Build guide</a> ·
  <a href="docs/ARCHITECTURE.md">Architecture</a> ·
  <a href="docs/UPDATES.md">Updates</a> ·
  <a href="docs/PLUGINS.md">Plugins</a> ·
  <a href="https://saiful-islam-sakib.github.io/LucisRover/">Website</a>
</p>

<p align="center">
  Lucis Rover is a standalone application, <strong>not</strong> an Explorer shell replacement.
  Its name and interface are original; it is not affiliated with File Pilot or Microsoft.
</p>

> **Project status:** Active development. The code and automated UI gates pass, but the [release/integration verification gate](docs/plans/optional-integrations/05-verification.md) is **not complete**. The Sandbox installer evidence is partial; do not treat it as a production-certified release.

## ✨ Explore, organize, and inspect

| Area | What you can do |
|---|---|
| 📂 **Navigate** | Several windows (like Explorer), tabs, two panes, breadcrumbs, address completion, folder history, bookmarks, recent locations, workspaces, terminal, and keyboard command palette. |
| 🔎 **Find** | Folder filter, recursive and content search, saved searches, optional Everything/Windows Search, duplicates, and disk usage. |
| 🧰 **Work safely** | Preview transfers and conflicts, queue copy/move/delete, use Recycle Bin where supported, undo eligible work, compare files/folders, rename in bulk, calculate checksums, and collect files in a basket. |
| 🗜️ **Open archives** | Browse supported archive formats in a window or read-only tab; extract or create archives separately. Archive members are not editable in place. |
| 🖼️ **Inspect** | Quick Look (including rendered Markdown and paged CSV/TSV tables for files of any size), details/properties, metadata and previews, folder sizes, Git status when available. |
| 💽 **Manage storage** | Inventory disks/volumes, mount supported images/volumes, safe eject, inspect health, explicitly mount supported Linux partitions through WSL 2, and (once enabled) format, partition or initialize non-system disks. |
| 🌐 **Connect** | Network computer discovery (the Network page finds computers and lists their shared folders); Windows network shares and mapped drives; optional rclone + WinFsp cloud-drive mounts; WSL distribution browsing when configured. |
| 🎛️ **Personalize** | Appearance, renderer, files and folders, views, behavior, search, startup, shortcuts, component enablement, plugins, updates, and About/notices. |

Read the [feature and business guide](docs/FEATURE_GUIDE.md) for user workflows, prerequisites, limitations, and the distinction between implemented code and verified hardware behavior.

## 🚀 Getting started

1. **WinGet (recommended, coming soon):** once the package is published, `winget install SaifulIslamSakib.LucisRover` installs it and checks the installer's SHA-256. The installer isn't code-signed, so Windows may still say "Windows protected your PC" during a WinGet install too: choose **More info → Run anyway**. Until then, use the setup download below. ([Publishing status](docs/WINGET.md).)
   **Setup download:** get the installer from the **[website](https://saiful-islam-sakib.github.io/LucisRover/)** or **[GitHub Releases](https://github.com/Saiful-Islam-Sakib/LucisRover/releases/latest)**: get `LucisRover-<version>-setup.exe` from **Assets**. Each published version includes release notes and `SHA256SUMS.txt`; the `lucis-rover-<version>.zip` is for the in-app updater, not first-time installation. The setup isn't code-signed, so if SmartScreen says "Windows protected your PC", choose **More info → Run anyway**. Published releases are publicly downloadable. Until the release gate closes, use a disposable Windows environment for installer testing. The [installer and update layout](docs/UPDATES.md) explains what is installed and what stays externally owned.
2. For a local **development** build, follow [Windows build prerequisites](docs/BUILDING.md), then run:

   ```powershell
   cargo build --workspace --locked
   .\target\debug\LucisRover.exe
   ```

3. Optional integrations can be selected in interactive setup or installed later under **Settings → Components**. Missing Everything, Git, rclone, WinFsp, or WSL do not prevent ordinary local browsing. Silent setup does not install optional software.

**Graphics:** Automatic mode normally favors lower-memory OpenGL and uses DirectX 12 in Windows Sandbox/Remote Desktop. Change it in **Settings → Appearance → Graphics renderer** (restart required). `LUCIS_ROVER_RENDERER=glow` or `wgpu` overrides the setting for diagnostics.

**Platform:** Windows 11 first; Windows 10 22H2 best effort. Minimum GPU/driver compatibility remains to be established by the release gate. Rust, MinGW and Inno Setup are *build* tools, not end-user runtime prerequisites.

## 🧩 How it works

```mermaid
flowchart LR
    U["You: tabs, commands, settings"] --> A["Unelevated Rust UI"]
    A --> S["Owned background services"]
    S --> F["Windows files and optional integrations"]
    A -- "Validated, on-demand UAC request" --> H["Elevated storage helper"]
    H --> D["Approved mount / disk operations"]
```

The UI never elevates itself for privileged work; that goes to the elevated helper. The one exception is the explicit **Open a new window as administrator** command, which relaunches the UI elevated. Mutations and background reads have explicit ownership and failure states. Linux partition access requires WSL 2 and a supported separate disk; **a Linux partition on the Windows system disk is not supported by this backend**. Disk management (format, create/delete/resize partitions, initialize blank disks) stays off until you enable it in the Storage window, never offers the disk Windows runs from, and requires typing `ERASE` before anything is erased.

## 📚 Documentation

| Guide | Purpose |
|---|---|
| [Features and business behavior](docs/FEATURE_GUIDE.md) | Every feature group, use case, prerequisites, boundaries |
| [Technical guide](docs/TECHNICAL_GUIDE.md) | Code organization, mechanisms, extension and testing paths |
| [Feature knowledge graph](docs/graphs/FEATURE_GRAPH.md) | User capabilities, dependencies and restrictions |
| [Codebase knowledge graph](docs/graphs/CODE_GRAPH.md) | Crates, processes, control and data flows |
| [Architecture](docs/ARCHITECTURE.md) · [ADRs](docs/adr/README.md) | Contracts and design decisions |
| [Design system](docs/DESIGN_SYSTEM.md) | Which colours, spacing, widgets and windows new UI uses |
| [Build](docs/BUILDING.md) · [Plugins](docs/PLUGINS.md) · [Updates](docs/UPDATES.md) | Contributor and operator instructions |
| [Progress](docs/PROGRESS.md) · [Goal 05](docs/plans/optional-integrations/05-verification.md) | Current evidence and remaining work |

## 🧪 Validate and contribute

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

See [CONTRIBUTING.md](CONTRIBUTING.md) before changing code; do not run ignored native integration tests or touch real disks without their documented prerequisites and explicit authorization. Please report issues through this repository's [Issues](https://github.com/Saiful-Islam-Sakib/LucisRover/issues), with Windows version, renderer, reproduction steps and redacted diagnostics.

## 🔏 Code signing

Release binaries are not Authenticode-signed, so Windows SmartScreen may warn when you run the downloaded setup (choose **More info → Run anyway**). The same prompt can appear when WinGet runs the setup. Each release is built in CI from a tagged commit and lists SHA-256 checksums. See [code signing](CODE_SIGNING.md) and the [privacy policy](PRIVACY.md).

**License:** [Apache-2.0](LICENSE). Offline [third-party notices](THIRD-PARTY-NOTICES.md) are included with packaged app/update payloads; separately installed components retain their publishers' licenses.
