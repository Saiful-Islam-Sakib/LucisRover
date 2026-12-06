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

The real Recycle Bin test is ignored by default: `cargo test -p lucis-rover winops -- --include-ignored`. If the snapshot run ends in `TIMEOUT`, a job was still running (the app asks before quitting); the BMP is still written.
