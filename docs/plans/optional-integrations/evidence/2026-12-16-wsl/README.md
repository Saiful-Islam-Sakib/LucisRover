# Live WSL checks (2026-12-16)

Host checks were performed on the user's Windows PC with the existing Ubuntu WSL 2
distribution. Before creating fixtures, `~/lucis-test` did not exist. All test files were
confined to that directory and the directory was removed after verification.

## Results

- `wsl -l -v` showed Ubuntu (Running, version 2) and docker-desktop (Stopped, version 2).
- The Lucis Rover Windows build rendered the Linux sidebar, listed both registered distro
  names, opened Ubuntu from that sidebar, and listed 23 entries at `\\wsl.localhost\Ubuntu`.
- The app listed the six-file fixture at
  `\\wsl.localhost\Ubuntu\root\lucis-test\source`. The listing included `.hidden`, both
  `Case.txt` and `case.txt`, a symbolic link, a mode-0640 file, and a name containing spaces.
- Windows PowerShell enumerated the dotfile and case-distinct names through the WSL UNC path.
  Windows reads of ordinary files and the Linux-side read of the symbolic link target passed.
  Windows `Get-Content` could not follow the Linux symbolic link, although it was listed as a
  reparse point; this is recorded as an unresolved compatibility limitation, not an app pass.
- PowerShell file operations against the WSL UNC path passed copy, rename, move and delete
  checks in the owned fixture. Content-verified copies passed in both directions between
  Windows and Linux. Linux `stat` confirmed mode `640`.

The UNC operation checks exercise the Windows filesystem interface to WSL, not Lucis Rover's
own copy/move/rename/delete controls. The first scripted app attempt failed with error 50;
that regression was fixed and the UI controls were retested as recorded below. The app listing
smoke verifies actual rendering and navigation, including opening the Ubuntu root from the
sidebar. The tested WSL view reports that automatic refresh is unavailable and directs the
user to F5.

Ubuntu was already running. It was not stopped to test auto-start, because doing so could
interrupt existing Linux or Docker workloads. The stopped docker-desktop distribution was not
started. No physical disk was attached or mounted; `wsl --mount` still requires an authorized,
disposable disk and elevated access.

## Retained evidence

- [App listing of hidden/case-distinct entries](wsl-listing.png) and
  [smoke report](wsl-listing.report.txt).
- [Expanded distro sidebar](wsl-distro-sidebar-expanded.png) and
  [Ubuntu root opened from the sidebar](wsl-sidebar-open-ubuntu.png).
- [Sidebar-open smoke report](wsl-sidebar-open-ubuntu.report.txt).

## App-level WSL mutation regression (2026-12-16)

The first UI mutation attempt left a `New folder` behind while reporting that its identity
could not be read (`The request is not supported`, Win32 error 50). A direct API probe showed
that WSL's 9P share rejects `GetFileInformationByHandleEx(FileIdInfo)` and GUID-volume final
paths, while legacy `GetFileInformationByHandle` and DOS/UNC final paths work. The platform
now uses the legacy volume serial plus nonzero file index, namespaced by a normalized
canonical volume/share prefix. If the GUID final-path query returns error 50, it retries with
the DOS form. Directory reopening still compares the reopened handle's identity with the
original retained handle before mutation; unsupported/zero identities fail closed.

The rebuilt Windows app (glow, 1200x760) ran the actual UI input scripts against fresh,
owned WSL folders. Each process exited 0; each report says all scripted steps were injected,
the listing was idle and stable, and the renderer/scene/viewport matched. The test binary
SHA-256 was `E2D079ABC516D739DD084FA0A774B7B68FC2D6E59B270AC9DCCE74FE2F4DFDBE`.

| UI operation | UI action and verified result |
|---|---|
| Create + rename | `ctrl+shift+n|text:New folder|enter|f2|text:renamed|enter`; WSL showed exactly `renamed` (directory mode 0755). One entry remained. |
| Copy | `home|down|ctrl+c|ctrl+l|text:<target UNC>|enter|ctrl+v`; source and destination were both 42 bytes with SHA-256 `2E3C5364C126BDE39CA566A906A274D706D8B63D9E0EAA1A2FB77EFA6D75EA55`. Source mode was 0600; destination mode was 0644. |
| Move | `home|down|ctrl+x|ctrl+l|text:<target UNC>|enter|ctrl+v`; the source directory disappeared and its nested payload existed at the destination with SHA-256 `323C6B22380992532C37A7EC43937AACAAB91578897F5B4B369A9B7F42463714` and mode 0600. |
| Permanent delete | `home|shift+delete|enter`; the nested directory disappeared and the target listing was empty. This deliberately tested permanent deletion only on an owned fixture, not Recycle Bin behavior. |

The app's post-operation listings showed the expected selected entries. The disposable fixture
trees were removed after verification; the existing failure captures remain as regression
evidence. The copied file's POSIX mode was not preserved (0600 became 0644); the current copy
path does not promise Linux mode preservation. The WSL app-drop attempt remains unverified.

The original partial-effect creation and error-50 rename are retained as
[create failure](wsl-app-new-folder.png) ([report](wsl-app-new-folder.report.txt)) and
[rename failure](wsl-app-rename.png) ([report](wsl-app-rename.report.txt)). The external-drop
report records an unstable/zero-entry attempt; no drop success is inferred from it.

Captures and machine-readable UI reports:

- [Create and rename](wsl-app-create-rename-after.png) ([report](wsl-app-create-rename-after.report.txt))
- [Copy](wsl-app-copy-after.png) ([report](wsl-app-copy-after.report.txt))
- [Move](wsl-app-move-after.png) ([report](wsl-app-move-after.report.txt))
- [Permanent delete](wsl-app-delete-after.png) ([report](wsl-app-delete-after.report.txt))

The screenshots are local smoke evidence from the existing debug build on this host. They do
not establish release-installer behavior or a stopped-distro launch.
