# Code signing policy

Lucis Rover has applied to the SignPath Foundation program for free Windows code signing.
After approval, Windows release binaries will be signed as follows:

**Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by
[SignPath Foundation](https://signpath.org).**

> **Current status:** the application is pending. Published binaries do not yet carry a
> SignPath Foundation Authenticode signature, so Windows may show an unknown-publisher or
> SmartScreen warning. This page will be updated when signing is active.

## What is signed

Only binaries built from this repository's source code by the GitHub Actions
[Release workflow](.github/workflows/release.yml) are eligible for signing:

- `LucisRover-<version>-setup.exe` (installer)
- `LucisRover.exe` (launcher and application)
- `lucis-rover-helper.exe` (storage helper)

The installer can include an unmodified, upstream-verified `rclone.exe`. Lucis Rover does not
sign it with this project's certificate; it keeps its upstream signing status and MIT license
notice.

Every release is built in CI from a tagged commit, and each signing request will be manually
approved before signing.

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
