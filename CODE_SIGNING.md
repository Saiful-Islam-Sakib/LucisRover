# Code signing

Lucis Rover's Windows binaries are **not Authenticode-signed**. The project isn't pursuing a
code-signing certificate for now (the earlier SignPath Foundation application is not being
continued).

Because of that, Windows SmartScreen may say "Windows protected your PC" when you run the
downloaded setup. Choose **More info → Run anyway**, or avoid the prompt with WinGet once the
package is published (see [docs/WINGET.md](docs/WINGET.md)).

## How you can trust a download

- Every release is built by the GitHub Actions [Release workflow](.github/workflows/release.yml)
  from a tagged commit of this repository. Nobody uploads binaries by hand.
- Each release lists SHA-256 checksums in `SHA256SUMS.txt`. Compare the setup's value with
  `Get-FileHash .\LucisRover-<version>-setup.exe -Algorithm SHA256`.
- WinGet checks the installer against the SHA-256 in its manifest before running it.

The installer can include an unmodified, upstream-verified `rclone.exe`, which keeps its upstream
signing status and MIT license notice.

## Team roles

Lucis Rover is maintained by one person.

| Role | Members |
|---|---|
| Committers and reviewers | [Saiful Islam Sakib](https://github.com/Saiful-Islam-Sakib) |
| Approvers | [Saiful Islam Sakib](https://github.com/Saiful-Islam-Sakib) |

Changes from other contributors are accepted only through pull requests reviewed by a
committer. Repository and signing accounts use multi-factor authentication.

## Privacy

See the [privacy policy](PRIVACY.md). Lucis Rover contains no telemetry, analytics or crash
reporting. It contacts network services only for update checks, optional component installs and
update checks, remote Markdown preview images you approve, and locations you choose to open or
configure.

## Separate update signatures

In-app update packages are also verified with Lucis Rover's own Ed25519 signing keys (see
[UPDATES.md](docs/UPDATES.md)). Those signatures protect updates inside the app; they are not
Windows Authenticode signatures.
