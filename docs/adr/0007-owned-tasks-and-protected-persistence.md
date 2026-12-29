# 0007. Owned named tasks and protected persistence

Status: accepted

## Context
Raw `thread::spawn` workers had no names, panic reporting, cancellation or exit ownership, and
corrupt settings files silently fell back to defaults that were then saved over the user's data.

## Decision
All background work uses `core::tasks` (named, cancellable, generation-checked, actual-exit
polling); read requests use `LatestQuery`. Accepted mutations survive their UI and are awaited
on normal close. JSON stores use the typed revisioned store in `lucis-rover-services`: corrupt,
unsupported or competing inputs block with an explicit recovery choice and are never overwritten.

## Consequences
More code per worker, but no lost results, no silent data loss and an honest close. Arbitrary
external writers and power loss are not guaranteed against.

Note (2026-12-29): the explicit recovery choice is gone (owner). Competing saves merge, damaged
or unreadable files are moved aside and the last good copy or defaults load with a notice; a
newer version's file is still never overwritten. See `docs/ARCHITECTURE.md` › Persistence.

Note (2026-12-25): `thread::scope` / `spawn_scoped` inside an owned task body (for example the
index rebuild and folder readers) is allowed; only a bare `thread::spawn` outside tests is banned.
