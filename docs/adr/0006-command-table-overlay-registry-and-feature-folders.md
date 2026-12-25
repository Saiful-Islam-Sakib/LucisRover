# 0006. Command table, overlay registry and feature folders

Status: accepted

## Context
Adding a feature used to require edits in about six places (App fields, a global message enum,
a hand-written modal list, a 233-line command match, the frame function), and keys leaked through
dialogs that forgot to register themselves.

## Decision
- Commands are one typed table generating variants, labels, shortcuts, handlers and enabled
  predicates (`commands.rs`).
- Overlays register in one typed table with fixed keyboard priority (`app/overlays.rs`).
- Each feature is a folder with renderer-free `state.rs`, an egui `view.rs` that receives bounded
  state and returns typed outcomes, and a `controller.rs` integrating it with App.
- Cross-feature mutation rules live in `app/admission.rs`; shutdown ownership in `app/shutdown`.

## Consequences
Feature logic is testable without egui; a new feature touches its folder plus registration
lines (see `CONTRIBUTING.md`). Controllers are still App-aware orchestration by design.

Note (2026-12-25): a feature has `view.rs` only when it draws its own view (`box_search` has
none), and larger features split state, views or controllers into subfolders.
