# Goal 03: dialogs, notices and Settings open in the right window (multi-window gap 2)

Status: **done** (2026-12-29). Depends on: none.

Problem: with several windows, dialogs, toasts and Settings show in the window used last
(`LEFTOVERS.md`, "gap 2", owner: later; now scheduled).

1. A dialog, confirmation or Settings opened by an action shows in the window where the action
   started (menu, shortcut, drag, context menu).
2. A notice from background work goes to the window that started that work; work with no
   window (start-up, updates) uses the window last used, as today.
3. Closing that window moves its open dialog to another window instead of losing it.

Acceptance: renderer-free tests for the routing (`state.rs`); a smoke scene with two windows
opening Settings from the second; live (VM): a delete confirmation and Settings opened from
window B appear in B. Read the routing code first and re-estimate before starting.

Testing:

- Unit (renderer-free `state.rs`): routing picks the window that started the action; background
  work notices go to the starting window; a closed window's dialog moves to another window;
  no-window work uses the last-used window.
- Smoke: new scene `window-routing` (two windows, Settings opened from the second) added to the
  `ValidateSet` and default list in `scripts/ui-smoke.ps1`; all existing scenes still pass.
- Live (VM): Settings, a delete confirmation and a copy-conflict dialog opened from window B
  appear in B; a toast from a copy started in B appears in B.

**Every goal's commit** also passes: `cargo fmt --all -- --check`, `cargo clippy --workspace
--all-targets --locked -- -D warnings`, `cargo test --workspace --locked`; for UI changes
`scripts\ui-smoke.ps1` on wgpu and glow and `scripts\perf-gate.ps1`. Results go in the goal's
PROGRESS entry, split into verified live, unit-tested only and not run.
