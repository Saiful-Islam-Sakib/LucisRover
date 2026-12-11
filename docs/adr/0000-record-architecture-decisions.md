# 0000. Record architecture decisions

Status: accepted

## Context
The design has many deliberate trade-offs (renderer, elevation, signing, ownership rules).
Without a record, later changes can undo them by accident.

## Decision
Each significant decision gets a short numbered file in `docs/adr/` with Context, Decision and
Consequences. A superseded record is kept and marked `superseded by NNNN`.

## Consequences
New contributors read the "why" before changing a boundary. ADRs are short; details belong in
`docs/ARCHITECTURE.md` and the code.