# 0003. Two-level Ed25519 update signing with launcher rollback

Status: accepted

## Context
Updates must not be installable by anyone who obtains the CI signing secret, and a leaked
release key must be replaceable without breaking installed copies.

## Decision
Follow The Update Framework pattern: an offline root key (public half built into the app)
certifies online release keys; each package is signed by the current release key. A separate
launcher starts the selected version and falls back to the newest good version when a version
never reports a healthy start. Version metadata uses the protected JSON store; retired versions
are removed only when no running window holds their lifecycle lease.

## Consequences
Key rotation needs the root key offline-to-online once per rotation (`scripts/release-key.ps1`).
See `docs/UPDATES.md`.