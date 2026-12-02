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
cargo build                      # debug
cargo build --release            # optimized, LTO, stripped (~12 MB exe)
cargo fmt; cargo clippy --all-targets; cargo test
.\target\release\myproject.exe "C:\some\folder"   # optional start folder
```

## Environment switches

| Variable | Effect |
|---|---|
| `MYPROJECT_RENDERER=wgpu` | Use the wgpu renderer instead of OpenGL (glow) |
| `WGPU_BACKEND`, `WGPU_POWER_PREF` | wgpu backend / GPU choice (only with `MYPROJECT_RENDERER=wgpu`; default DX12 + low power) |
| `MYPROJECT_SNAPSHOT=out.bmp` | Capture the window 3 s after start, write a BMP, exit (smoke tests) |

## UI smoke test

```powershell
.\scripts\screenshot.ps1 -Folder C:\Windows\System32 -Out $env:TEMP\shot.png [-Release]
```

Prints private/working-set memory and saves a PNG of the rendered frame. It uses the in-app snapshot because `PrintWindow` / `CopyFromScreen` can't capture OpenGL surfaces in this environment.
