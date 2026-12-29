# Building

Windows only. The project builds with Rust's **GNU** target (`x86_64-pc-windows-gnu`), locally and in CI; no Visual Studio / MSVC build tools are needed.

## One-time setup

1. **Rust** via rustup with the GNU host:
   ```powershell
   winget install Rustlang.Rustup   # or download rustup-init.exe
   rustup set default-host x86_64-pc-windows-gnu
   ```
   The repository's `rust-toolchain.toml` pins the Rust version (with clippy, rustfmt and the
   `wasm32-unknown-unknown` target for `scripts\build-plugins.ps1`). rustup installs it the first
   time you run `cargo` in the repository; CI uses the same file. To move to a newer Rust, change
   `channel` there, run the checks in `CONTRIBUTING.md` and fix any new lints in the same PR.
2. **MinGW binutils (dlltool, as, windres).** The `windows` crate's raw-dylib imports need a real `dlltool` and the `as` assembler, and the build scripts use `windres` to embed the application icon. Rust's bundled `dlltool` lacks `as`, so install WinLibs (GCC UCRT build):
   - Download the WinLibs UCRT x86_64 zip (posix threads, without LLVM) from <https://winlibs.com/> or its GitHub releases, and check its SHA-256 against the published value.
   - Extract to `%LOCALAPPDATA%\Programs\winlibs` so that `%LOCALAPPDATA%\Programs\winlibs\mingw64\bin\dlltool.exe` exists.
   - Add `%LOCALAPPDATA%\Programs\winlibs\mingw64\bin` to the user `PATH`.
   - (`winget install BrechtSanders.WinLibs.POSIX.UCRT` also works when winget downloads aren't stalled.)
   - Alternatively, MSYS2's UCRT64 binutils (`mingw-w64-ucrt-x86_64-binutils`, with `ucrt64\bin` on `PATH`) work too; that is what CI installs (`.github/actions/setup`).
3. `.cargo/config.toml` sets `-C link-self-contained=yes` so binaries link Rust's bundled MinGW runtime; the binutils are only used for `dlltool`/`as`/`windres`. Set `WINDRES` if `windres` isn't on `PATH`.

If a shell was opened before PATH changed:

```powershell
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:LOCALAPPDATA\Programs\winlibs\mingw64\bin;$env:Path"
```

## Build, check, run

```powershell
cargo build --workspace --locked          # app and adjacent elevated helper
cargo build --workspace --locked --release
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
.\target\release\LucisRover.exe "C:\some\folder"   # optional start folder
.\target\release\LucisRover.exe --dump-storage $env:TEMP\lucis-rover-storage.json
```

The helper is `lucis-rover-helper.exe` and must remain beside `LucisRover.exe` for elevated storage actions (mount points, WSL disk attach/detach, the NTFS MFT index, drive health and disk management). Its launch prompts for UAC only when an action requires it.

## Environment switches

| Variable | Effect |
|---|---|
| `LUCIS_ROVER_RENDERER=glow` or `wgpu` | Override the saved/automatic renderer for diagnostics or tests |
| `WGPU_BACKEND`, `WGPU_POWER_PREF` | wgpu backend / GPU choice (only when wgpu is used: `LUCIS_ROVER_RENDERER=wgpu`, the DirectX 12 renderer setting, or automatically in Windows Sandbox and RDP sessions; default DX12 + low power) |
| `LUCIS_ROVER_SNAPSHOT=out.bmp` | Capture the window after start (3 s, or after injected keys), write a BMP, exit (smoke tests) |
| `LUCIS_ROVER_SNAPSHOT_DELAY=ms` | Override the snapshot delay |
| `LUCIS_ROVER_SNAPSHOT_EMBED=1` | Draw tool windows inside the main window, so the snapshot shows them (website screenshots) |
| `LUCIS_ROVER_TEST_KEYS=steps` | Inject keys, steps separated by `\|`: `ctrl+shift+p`, `text:abc`, `down`, `enter`, `escape`, `f6` … |
| `LUCIS_ROVER_CONFIG_DIR=dir` | Use another folder for configuration, data and cache, including `session.json`, `journal.json` and the `logs` folder (keeps tests away from the real session, undo history and logs) |
| `LUCIS_ROVER_TEST_SCENE`, `LUCIS_ROVER_TEST_ENTRIES`, `LUCIS_ROVER_TEST_VIEWPORT` | Expected scene, entry count and viewport asserted by the snapshot (set by `scripts\ui-smoke.ps1`) |
| `LUCIS_ROVER_INDEX_ROOTS=dir;dir` | Index only these `;`-separated folders instead of every fixed drive |
| `LUCIS_ROVER_RCLONE=path` | Use this `rclone.exe` instead of the bundled copy or `PATH`; if it isn't a file, rclone counts as not found |
| `LUCIS_ROVER_WINFSP=1` | Treat WinFsp as installed (any other value: not installed), instead of detecting it |
| `LUCIS_ROVER_NO_BROWSER` (any value) | Cloud sign-in passes `--auth-no-open-browser` to `rclone authorize` instead of opening a browser |
| `LUCIS_ROVER_UPDATE_KEY=hex` | Debug builds only: use this root public key for update verification (tests) |
| `LUCIS_ROVER_LAUNCHER_QUIET` (any value) | The launcher logs its messages without showing a message box (tests) |

Build-time variables (read when compiling):

| Variable | Effect |
|---|---|
| `LUCIS_ROVER_UPDATE_REPO=owner/repo` | Default GitHub repository for update checks; the Release workflow sets it to its own repository. Empty when unset |
| `LUCIS_ROVER_BUILD_ID=<commit>` | Build commit shown in **Settings → About** and its diagnostics; otherwise `GITHUB_SHA`, then the local `git` HEAD |
| `WINDRES=path` | `windres` used to embed the icon when it isn't on `PATH` |

## UI smoke test

```powershell
.\scripts\screenshot.ps1 -Folder C:\Windows\System32 -Out $env:TEMP\shot.png [-Release] [-Keys "ctrl+p|text:prog fi|enter"]
```

Prints private/working-set memory and saves a PNG of the rendered frame. It uses the in-app snapshot because `PrintWindow` / `CopyFromScreen` can't capture OpenGL surfaces in this environment.

Compare a new capture with a saved baseline; pixels are considered changed when any RGB
channel differs by more than the tolerance:

```powershell
.\scripts\screenshot-diff.ps1 -Expected .\baseline.png -Actual $env:TEMP\shot.png `
  -ChannelTolerance 8 -MaxChangedPercent 0.1
```

Injected keys skip the Win32 message path. To exercise it (and `keyhook.rs`) with real `WM_KEYDOWN` messages, start the app and run:

```powershell
python scripts\sendkeys.py <pid> down ctrl+c ctrl+v ctrl+z shift+del
```

`scripts\ui-smoke.ps1 -Renderer glow` or `-Renderer wgpu` runs eighteen scenes with fresh
configuration and owned fixture folders. It checks the **initialized** renderer, intended
scene, completed listing count, idle work and stable frames; accepting scripted input alone
is not a successful smoke test. Both panes use the fixture, and environment overrides apply
only to the child app. The default viewport is 1200x760; pass `-Viewport 1024x760` on a
desktop with that width. The narrow About scene always asserts 640x400. Use a distinct `-Out`
directory for each concurrent run.
Archive scenes use an owned ZIP and assert root/folder listing, Back/Forward, close/reopen,
session/workspace restoration, Up to the containing folder, persisted member identity and
unchanged source bytes. They never launch associations or touch the Bin/clipboard.

The hosted Regression workflow uses wgpu at 1024x760 because its desktop is 1024 pixels wide.
Locally run both `-Renderer glow` and `-Renderer wgpu`; run `scripts\perf-gate.ps1` for the
owned 100,000-file index workload. The gate creates and removes only its unique temporary
fixture; it does not scan the host's drives.

## Release and installer checks

`scripts\test-installer.ps1` compiles the Inno Setup script using owned stand-in application
and tool binaries and checks that the actual project/license files retain their exact hashes
inside an update-package fixture. It does not execute the installer or install optional
applications. Release packaging (`scripts\package.ps1`) always needs a release signing key. Without
`-SkipInstaller`, it additionally needs network access and GnuPG to verify/fetch rclone, plus
Inno Setup to compile the installer. With `-SkipInstaller`, neither Inno Setup nor rclone
staging/GnuPG/network access is required. Do not use a production signing key for a disposable
test build.

Packaging also validates its update signing key against the app's committed root/certificate,
checks the exact ZIP contents and writes `SHA256SUMS.txt`. `scripts\test-installer.ps1` covers
asset selection, checksums and refusal of stale versions, mismatched hashes and incomplete
packages without using private keys. Owned Git fixtures also exercise release bumps, same-run
retry and refusal of another run's tag; mocked GitHub calls check exact uploads, downloaded
hashes and published-release immutability without creating a real release.
See [UPDATES.md](UPDATES.md#publishing) for the manual/tag
GitHub Releases workflow, download links and repository-visibility requirements.

The installer can install Lucis Rover without optional applications. When available, setup
preselects only missing Everything, Git and Cloud prerequisites; detected, unknown or
unverifiable installations are left untouched. Uncheck any selected item to skip it. The
installer needs network/WinGet for selected missing external components; the verified rclone
payload is staged into the installer build separately. If an optional installation fails or is
unavailable, Lucis Rover remains installed and reports the partial result; retry later in
Settings > Components. Toggling a feature there changes Lucis Rover's use of the component,
not whether the external application is installed. Uninstalling Lucis Rover does not uninstall
Git, Everything, WinFsp or WSL.

WSL is a Windows feature, not an installer checkbox. Its passive detection is read-only;
installing the WSL runtime is a separate, explicit Settings action that can require UAC,
network access and a Windows restart. The Linux visibility toggle does not install or disable
WSL. Windows Search is an in-box service and is not installed or started by Lucis Rover.

App binaries contain the Apache-2.0 project license and third-party dependency notices, and
the installer/update payload also carries `LICENSE`, `NOTICE` and
`THIRD-PARTY-NOTICES.md` for offline access. If the installer bundles rclone, its matching
upstream MIT text is `tools\rclone-LICENSE.txt`. Optional applications installed separately
remain under their publishers' licenses.

If the older single-shot script ends in `TIMEOUT`, a job may still be running (the app asks
before quitting); a BMP alone does not establish a successful run.

## Opt-in native integration tests

Do not run every ignored test with `--ignored` or `--include-ignored`. Some ignored tests are
**child entrypoints supervised by an ordinary parent test**, not missing coverage. Others
need installed services, owned indexed folders, or explicit permission to change shared state.

| Integration | Prerequisite / permission | Exact app test |
|---|---|---|
| Recycle/restore an owned file | `LUCIS_ROVER_ALLOW_RECYCLE_TESTS=1` | `platform::winops::tests::trash_and_restore_round_trip` |
| Long/special-path recycle/restore | Same Recycle Bin permission | `platform::winops::tests::recycles_and_restores_long_and_special_paths` |
| Recycle/restore through a temporary `subst` letter (removed afterwards) | Same Recycle Bin permission | `platform::winops::tests::recycles_and_restores_through_a_subst_drive` |
| Network share list/map/read/disconnect (platform crate) | `LUCIS_ROVER_NETWORK_TEST_SHARE=\\server\share` holding `lucis-share-probe.txt` with `share probe` | `network::tests::live_share_lists_maps_reads_and_disconnects` |
| Disposable VHDX listing/folder mount/eject/shell mount (platform crate, elevated) | `LUCIS_ROVER_STORAGE_TEST_VHD` = attached VHDX with one lettered NTFS volume holding `lucis-storage-probe.txt` (`storage probe`); the image is detached at the end | `storage::tests::live_disposable_vhd_is_listed_mounted_at_a_folder_and_ejected` |
| Real case-sensitive NTFS folders (ops crate) | `LUCIS_ROVER_ALLOW_CASE_SENSITIVE_TESTS=1`; WSL feature enabled | `names::tests::real_case_sensitive_folder_keeps_differently_cased_entries_distinct`, `exec::tests::case_sensitive_folder_treats_a_differently_cased_sibling_as_a_conflict` |
| WSL ext4 mount/read/remount/write/detach (app crate, elevated; build `lucis-rover-helper` first) | `LUCIS_ROVER_WSL_TEST_VHD` = attached, unlettered VHDX with one ext4 partition holding `lucis-wsl-probe.txt` (`wsl probe`); `LUCIS_ROVER_WSL_TEST_DISTRO` = an installed WSL 2 distro | `services::wsl::mounts::tests::live_ext4_partition_mounts_reads_remounts_writes_and_detaches` |
| Native shell clipboard | `LUCIS_ROVER_ALLOW_CLIPBOARD_TESTS=1`; current clipboard contents will change | `platform::shellmenu::tests::one_menu_covers_items_from_several_folders` |
| Terminate an owned lock holder | `LUCIS_ROVER_ALLOW_LOCK_TESTS=1`; creates and ends a test process | `platform::winops::tests::ends_programs_that_lock_a_file` |
| Everything | Service running; `LUCIS_ROVER_EVERYTHING_TEST_ROOT` is an owned, nonempty indexed folder | `platform::everything::tests::live_everything` |
| Windows Search | Service running; `LUCIS_ROVER_WINDOWS_SEARCH_TEST_ROOT` is an owned, nonempty indexed folder | `platform::winsearch::tests::queries_the_live_index` |
| Scoped content refresh | `LUCIS_ROVER_OWNED_100K` is an owned corpus of exactly 100,000 empty supported files | `services::content_svc::tests::retained_owned_100k_keeps_a_single_watched_body_refresh_scoped` |
| CSV/TSV row-count benchmark (prints timings; writes and then deletes a 256 MiB CSV in `%TEMP%`) | None; run with `--release -- --ignored --nocapture` | `services::preview::table::tests::table_count_speed` |

Child entrypoints, run only by their parent test (never select them yourself):
`services::terminal::tests::owned_native_console_probe` (app crate),
`updates::tests::owned_usage_child` (services crate) and `owned_app_entrypoint`
(launcher crate, `tests/rollback.rs`).

After obtaining permission for that integration, select only its exact test, for example:

```powershell
# Changes the real Recycle Bin, even though only newly created test files are recycled.
$env:LUCIS_ROVER_ALLOW_RECYCLE_TESTS = "1"
try {
    cargo test -p lucis-rover --bin LucisRover `
      platform::winops::tests::trash_and_restore_round_trip -- --exact --ignored
} finally {
    Remove-Item Env:LUCIS_ROVER_ALLOW_RECYCLE_TESTS
}
```

These switches never authorize formatting, ejecting, mounting or partitioning a real disk.
Privileged storage and WSL-mount verification require separately approved disposable media,
captured device identity, and a recovery plan. Do not enable Developer Mode globally or install
services just to turn a skipped integration green.
