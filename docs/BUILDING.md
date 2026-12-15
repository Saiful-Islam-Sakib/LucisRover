# Building

Windows only. The toolchain uses Rust's **GNU** target because this machine has no Visual Studio / MSVC build tools.

## One-time setup

1. **Rust** via rustup with the GNU host:
   ```powershell
   winget install Rustlang.Rustup   # or download rustup-init.exe
   rustup set default-host x86_64-pc-windows-gnu
   rustup default stable
   rustup component add clippy rustfmt
   ```
2. **MinGW binutils (dlltool + as).** The `windows` crate's raw-dylib imports need a real `dlltool` and the `as` assembler. Rust's bundled `dlltool` lacks `as`, so install WinLibs (GCC UCRT build):
   - Download the WinLibs UCRT x86_64 zip (posix threads, without LLVM) from <https://winlibs.com/> or its GitHub releases, and check its SHA-256 against the published value.
   - Extract to `%LOCALAPPDATA%\Programs\winlibs` so that `%LOCALAPPDATA%\Programs\winlibs\mingw64\bin\dlltool.exe` exists.
   - Add `%LOCALAPPDATA%\Programs\winlibs\mingw64\bin` to the user `PATH`.
   - (`winget install BrechtSanders.WinLibs.POSIX.UCRT` also works when winget downloads aren't stalled.)
3. `.cargo/config.toml` sets `-C link-self-contained=yes` so binaries link Rust's bundled MinGW runtime; WinLibs is only used for `dlltool`/`as`.

If a shell was opened before PATH changed:

```powershell
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:LOCALAPPDATA\Programs\winlibs\mingw64\bin;$env:Path"
```

## Build, check, run

```powershell
cargo build --workspace          # builds the app and its adjacent elevated helper
cargo build --workspace --release
cargo fmt --all; cargo clippy --workspace --all-targets; cargo test --workspace
.\target\release\LucisRover.exe "C:\some\folder"   # optional start folder
.\target\release\LucisRover.exe --dump-storage $env:TEMP\lucis-rover-storage.json
```

The helper is `lucis-rover-helper.exe` and must remain beside `LucisRover.exe` for mount-point actions. Its launch prompts for UAC only when an action requires it.

## Environment switches

| Variable | Effect |
|---|---|
| `LUCIS_ROVER_RENDERER=wgpu` | Use the wgpu renderer instead of OpenGL (glow) |
| `WGPU_BACKEND`, `WGPU_POWER_PREF` | wgpu backend / GPU choice (only with `LUCIS_ROVER_RENDERER=wgpu`; default DX12 + low power) |
| `LUCIS_ROVER_SNAPSHOT=out.bmp` | Capture the window after start (3 s, or after injected keys), write a BMP, exit (smoke tests) |
| `LUCIS_ROVER_SNAPSHOT_DELAY=ms` | Override the snapshot delay |
| `LUCIS_ROVER_TEST_KEYS=steps` | Inject keys, steps separated by `\|`: `ctrl+shift+p`, `text:abc`, `down`, `enter`, `escape`, `f6` … |
| `LUCIS_ROVER_CONFIG_DIR=dir` | Use another folder for `session.json` and `journal.json` (keeps tests away from the real session and undo history) |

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

`scripts\ui-smoke.ps1 -Renderer glow` or `-Renderer wgpu` runs twelve scenes with fresh
configuration and owned fixture folders. It checks the **initialized** renderer, intended
scene, completed listing count, idle work and stable frames; accepting scripted input alone
is not a successful smoke test. Both panes use the fixture, and environment overrides apply
only to the child app. Use a distinct `-Out` directory for each concurrent run.
Archive scenes use an owned ZIP and assert root/folder listing, Back/Forward, close/reopen,
session/workspace restoration, Up to the containing folder, persisted member identity and
unchanged source bytes. They never launch associations or touch the Bin/clipboard.

To browse manually, select an archive and choose **Browse archive in tab** from its context menu
or the command palette. Ctrl+Enter also opens selected archives in background tabs. Existing
double-click and **Browse archive** keep the standalone browser. Tabs are read-only; Enter or
double-click opens a guarded temporary file copy, not an editable archive member.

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
