# Goal 05: release and regression verification

Status: **in progress; remaining live scenarios blocked**. Depends on: 02, 03, 04, 06.
Completion commit: pending.

## Verification status (2026-12-16)

- On `42a9fcb`, hosted Checks and the Regression performance job passed. The UI job failed
  because the runner realized a 1024x760 viewport while the smoke expected 1200x760.
  `scripts/ui-smoke.ps1` now accepts a checked `-Viewport`, and the hosted workflow requests
  1024x760. On `4146b72`, hosted Checks run `49642857751` and Regression run `49642857676`
  both passed. The uploaded wgpu reports confirm all 14 scenes were idle/stable at 1024x760,
  with About-narrow at 640x400.
- Local gates pass: formatting; strict all-target workspace Clippy; locked workspace build;
  locked workspace tests (**1,341 passed, zero failed, 16 ignored**); all 14 UI scenes on both
  glow and wgpu at 1024x760; and the 100,000-entry performance gate (100,001 records in 237 ms,
  37/83 ms cache write/read, query plus sort 80 ms). These are local results, not hosted or
  release-build guarantees.
- After the WSL 9P identity fallback, formatting, strict locked workspace Clippy, locked
  workspace build and tests were rerun on the final code; all 1,341 tests passed, with 16
  intentionally ignored and zero failures. The live WSL operation captures below use that
  rebuilt debug app. Renderer/performance numbers above are the earlier Goal 05 gate.
- `scripts/test-installer.ps1` passes with a compiled stand-in installer. Its source contract
  checks now cover first-visit selection of missing prerequisites, disabled installed/unknown
  components, the combined Cloud choice and silent-install opt-out. The update ZIP fixture
  retains exact project and dependency-notice hashes. This does not execute the installer.
- `BUILDING.md`, `UPDATES.md`, `ARCHITECTURE.md`, `PERF.md` and `PROGRESS.md` document the
  optional-component, delivery and offline-notice behavior. No production package was signed.
  *(superseded 2026-12-25: the Release workflow has since built and signed the update
  packages of v0.1.0, v0.1.1 and v0.1.2; see `docs/PROGRESS.md`. Binaries are still not
  Authenticode-signed.)*
- Imported Sandbox evidence now covers a subset of real installer scenarios; see the
  assessment below. Remaining live scenarios still require a disposable Windows environment.
  No installer or imported script was executed on the shared host.

## Installer and release delivery follow-up (2026-12-17)

The installer now displays the project license and release/support links, makes the Windows
long-path setting explicitly unchecked, and conservatively preserves untracked versions,
downloads and backups on uninstall. Release packaging validates the existing certified key,
uses the committed dependency lockfile, checks the complete update ZIP and writes checksums.
The expanded stand-in installer/asset/release-retry suite passes without executing setup.
The matching release key is configured as the repository's encrypted `RELEASE_KEY` secret;
no root private key was uploaded or signing key rotated.

GitHub Release automation now handles both tag and default-branch version-bump notes, selects
only exact assets and publishes only after draft download/hash verification. Same-run retries
retain their original version tag; foreign tags and published-asset replacement are refused.
The repository remains private. No version release or tag has been created by this follow-up.
*(superseded 2026-12-25: the repository has been public since 2026-12-17, and v0.1.0, v0.1.1
and v0.1.2 were published through the Release workflow; see `docs/PROGRESS.md` "Public
open-source publication", "First public release", "Release v0.1.1" and the git-flow entry's
stable release run `50300262003`)*
A real production build now produces the 33,740,027-byte `LucisRover-0.1.0-setup.exe` and
16,642,259-byte signed update ZIP in `dist`. The installer SHA-256 is
`eb02b34bd78cc1aeb38cce9e762d4b73459ba4667e4040b762794eff89172af6`; ZIP SHA-256 is
`59e3fd0fb4c0d864083cb38be559dfc32a614214eb1ebf2a153d3ae2fb1531c1`.
The rclone v1.76.1 archive passes the pinned GnuPG signature/hash checks and carries the correct
MIT notice. Independent Ed25519 verification confirms the update certificate/package signatures,
and exact ZIP/staged/built executable and legal-file bytes, x64 PE targets and release checksums
match. No installer was executed; installed notice/About readback and live update acceptance
remain separate. No Authenticode certificate or public repository visibility was configured.
*(superseded 2026-12-25: the repository became public on 2026-12-17; Authenticode signing is
still not configured, see `CODE_SIGNING.md`)*

## Imported Sandbox evidence (2026-12-16)

Source: `C:\source\LucisRover-goal05-evidence.zip`. Its SHA-256 was independently verified:
`B4B1D9DA0BFF96561AD30CCF71AC19E4B251F97A84C3B9704C88A3B980591DA0`.
The original [guest inventory](evidence/2026-12-16-sandbox/05-guest-inventory-2026-12-16.md),
[scenario report](evidence/2026-12-16-sandbox/05-sandbox-installer-scenarios-2026-12-16.md),
logs and screenshots are retained under `evidence\2026-12-16-sandbox` without editing.
Their copied bytes were hash-checked. The archive's `PROGRESS.md` equals the existing
repository progress log and was not substituted for it. The checksum establishes archive
integrity, not authenticity of the reported test results or production payload verification.

The guest reports a local workspace separate from a suspected mapped host folder, which it
left untouched. Its initial inventory had no Rust, Git, Inno Setup or WinGet; Rust/WinLibs/
Inno were subsequently installed in the guest. The release build log ends successfully after
32m27s with serial compilation; the report attributes parallel-build failures to 4 GB RAM.
The source revision and complete payload hashes are not independently established by this export.

| Scenario | Evidence accepted | Limit |
|---|---|---|
| S1: clean silent per-user install | Log records HKCU/per-user setup success and explicit skipping of optional software. | Post-install inventory and exit 0 are reported, not separately exported as machine-readable assertions. |
| S2: repair | Log records successful rerun; report says deleted launcher/helper were restored. | Restoration sizes/readback are reported, not independently captured. |
| S3: installer upgrade | Log records installation of `app\0.1.1` and success; report records side-by-side versions and launcher selection. | 0.1.1 reuses 0.1.0 binaries; not a genuine new app build or signed in-app update. |
| S4: per-user uninstall | Log records successful removal and uninstall-key deletion. | Foreign marker preservation is reported; no external tools existed in that run. |
| S5/S5b: interactive administrative install/uninstall | Logs record installation, explicit missing-WinGet diagnostics for Everything/Git/WinFsp, partial Cloud status, no automatic retry and successful uninstall. | Human selections were not independently observed. Retained rclone files are reported and match source intent; successful vendor installers/UAC/reboot paths remain untested. |
| S6: initial task choices | `s7-tasks-page.png` visibly shows Everything, Git and Cloud checked. | Screenshot is clipped and Cloud text wraps heavily; it does not demonstrate installed-component disabling. |
| S7: manual opt-out | Log records successful app installation with no optional-component diagnostic or rclone file-staging entries; report says all three choices were manually unchecked. | `s7-tasks-unchecked.png` still visibly shows all three checked. Treat opt-out as reported and log-consistent, not screenshot-proven; absence of log entries alone does not establish zero network activity. Individual opt-outs were not exercised. |

After this archive was assessed, the user reported that the installed app's automatic OpenGL
launch presented a black window in Sandbox while an explicit wgpu launch worked. The startup
policy now selects wgpu/DirectX 12 automatically for Windows Sandbox and Remote Desktop and
offers an explicit renderer choice in Settings. This correction has focused local test
coverage but has not yet been rebuilt and retested in the guest, so the installed UI launch
remains an open Goal 05 scenario.

### Packaging deviations: not release evidence

The guest manually staged the installer rather than running the production packaging path.
Its rclone payload was compared with a downloaded checksum but **not** verified against the
pinned GnuPG signer; its README substituted for `rclone-LICENSE.txt`. Neither validates the
production trust or license-notice requirement. Do not distribute that test installer as a
release. Its reported SHA-256 is
`E3F796435AD833D5AB418D601442A05451CC61541A55B169FE3931C1DECC2115`;
the executable itself is not in this export, so that hash cannot be recomputed here.

## Live WSL host checks (2026-12-16)

On the user's Windows PC, `wsl -l -v` showed Ubuntu (Running, WSL 2) and docker-desktop
(Stopped, WSL 2). The app's sidebar displayed both registered distro names; scripted UI smoke
opened Ubuntu from that sidebar and listed 23 entries at `\\wsl.localhost\Ubuntu`. A separate
app listing smoke displayed the owned fixture's hidden file, case-distinct names, symlink,
permission fixture and spaced name. Captures and the complete scope/limitations are in
[live WSL evidence](evidence/2026-12-16-wsl/README.md).

Windows PowerShell could enumerate the fixture over the WSL UNC provider. Content-verified
copy in both directions and copy/rename/move/delete operations against that provider passed;
Linux confirmed the 0640 mode and could read the symlink target. Windows `Get-Content` could
not follow that symlink, despite listing it as a reparse point. These are host filesystem
checks, not proof of app controls. The app-level mutation regression below is separate evidence.
The WSL listing reports manual F5 refresh rather than automatic refresh.

The actual Lucis Rover UI now passes owned-fixture create, rename, copy, move and permanent
delete operations against WSL 9P. A reproduced error 50 was traced to unsupported
`FileIdInfo`/GUID-volume queries. The platform now falls back to legacy handle information,
scopes its identity to the canonical UNC share, and falls back from GUID to DOS final paths
while retaining identity verification. Content hashes matched for copy and move. The WSL
copy target's mode was 0644 while its source was 0600; content-copy success does not establish
POSIX-mode preservation. The exact captures, UI reports, tested binary hash and fixture
cleanup are recorded in the evidence README. An earlier scripted external-drop attempt is
still unverified.

Ubuntu was already running, so no shutdown was issued to test starting a stopped distro.
The stopped docker-desktop distro was not started to avoid interfering with Docker. No
physical disk was attached or mounted. Thus stopped-distro auto-start and Linux partition
mounting remain open acceptance work.
App-level WSL basic file mutations have since passed as described above.
*(2026-12-26: in the Hyper-V VM `LucisTest`, a read-only mount of an ext4 partition on a
separate virtual disk passed (live check 2.3), mount changes now wait up to 3 minutes for a
stopped distribution, and copies within one distribution keep their permissions (600/755/700/640
kept, against 644/644/755/644 before). The offline, already-equipped, accepted-install, About
and Recycle Bin scenarios also passed there; see PROGRESS. Cloud accounts remain.)*

### Host-side prerequisites and explicit exclusions

The user excluded clean/partially-equipped installation testing and the Sandbox black-window
regression. *(superseded 2026-12-25: the owner now requires the rebuilt-Sandbox black-window/wgpu
retest for Goal 05.)* On this host the per-user app install is absent and no installer was executed.
*(Re-checked 2026-12-25: still not installed; no install folder or uninstall entry.)*
Subsequent discovery found per-user Inno Setup, Git's GnuPG and the existing certified release
key; key preflight and production packaging now pass as recorded above.
An installed-component About check still requires an installed app. No cloud account
or approved disposable physical disk was supplied; no shared-host network interruption,
running-WSL termination, disk attachment/mount or Recycle Bin mutation was attempted.

### Remaining acceptance work

*(2026-12-26: clean per-user install with every preselected option unticked, signed in-app
update 0.1.1 → 0.1.2, repair with the 0.1.2 setup and uninstall passed in a Hyper-V VM with the
published installers; see PROGRESS. The items below are otherwise unchanged.)*

- Use a published production payload (v0.1.0, v0.1.1 and v0.1.2 have been released) and correct
  upstream license text in the remaining installed scenarios; retain build/source identity,
  payload hashes and installed notice readback.
- Capture each independent opt-out with visible unchecked state plus process/network and
  installed-file evidence. Replace the contradictory all-unchecked screenshot.
- Exercise already-equipped and partially-equipped states, disabled install choices and
  preservation of external applications across uninstall.
- Exercise a successful explicitly accepted optional install, Settings re-detection/enablement,
  failure recovery and applicable UAC/restart behavior. Missing WinGet is covered only as a
  failure path, not a successful install or network-offline test.
- Exercise an actual offline scenario (adapter disabling was declined in the guest), genuine
  signed in-app update, and Settings > About against installed component versions, offline
  notices and preview-before-copy diagnostics.
- Live cloud accounts and Recycle Bin behavior remain unexercised by the imported Sandbox
  archive; keep their existing prerequisites and explicit permission gates. Live WSL listing
  and app-level basic mutations are recorded above; WSL partition mounting still requires
  approved disposable media and elevated access.

Goal 05 is not complete. These imported observations supplement, rather than replace, the
previous workspace/renderer/hosted gates.

## Planned scope and acceptance

1. Verify install/repair/update/uninstall on disposable Windows environments for
   clean, already-equipped, partially-equipped and offline machines. Inspect the
   compiled installer tasks, checkboxes, component detection and actual artifacts.
   Uncheck each preselected option and confirm no install/download occurs.
2. Test accepted user-triggered installs with consent and isolated state: progress,
   admin prompts, failed/partial installs, restart needs, re-detection and feature
   enablement. Check that external applications and drivers stay owned by their
   original installers and aren't removed when Lucis Rover is uninstalled.
3. Run focused unit/integration suites, full locked workspace tests, strict Clippy,
   fmt, both renderer UI smoke, perf regression and hosted Checks/Regression.
   Record which real external installs, WSL mounts, cloud accounts and Bin operations
   were actually exercised; do not replace evidence with mocked results.
4. Update `docs\BUILDING.md`, `docs\UPDATES.md`, `docs\ARCHITECTURE.md`,
   `docs\PROGRESS.md` and applicable release/license notices with the exact delivery
   matrix and offline limitation. Include how to opt out, install later, disable
   without uninstalling, and resolve unsupported Windows capabilities.
5. Verify Settings > About against the running build and the actual installed component
   inventory. Check offline license notices in the installer/update/portable artifacts,
   resolved copyright/branding decisions, safe preview-before-copy behavior and unchanged
   Updates placement/actions. Do not claim licensing review complete from Cargo metadata alone.

Acceptance: all gates and recorded disposable setup scenarios pass; no default path
 silently installs unselected tools, mutates OS features from a visibility toggle,
 or silently converts ordinary Delete into permanent deletion.
