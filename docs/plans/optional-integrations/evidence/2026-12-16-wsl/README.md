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
own copy/move/rename/delete controls. A scripted attempt to drive those app controls did not
produce a verified result, so app-level mutation support remains unverified. The app smoke
does verify actual rendering and listing, including opening the Ubuntu root from the sidebar.
The tested WSL view reports that automatic refresh is unavailable and directs the user to F5.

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

The screenshots are local smoke evidence from the existing debug build on this host. They do
not establish release-installer behavior or a stopped-distro launch.
