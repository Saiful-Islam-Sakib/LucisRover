# Goal 04: website screenshots without account details

Status: **done** (2026-12-29). Depends on: 03 (retake after any view change).

`website/assets/screenshots/terminal.jpg`, `properties.jpg` and `storage.jpg` were kept from
2026-12-17 because a retake would show the owner's account or PC name.

1. Retake them in the VM (account `tester`, PC `LucisTest`) with the dark theme and the same
   fixture folder as the other screenshots (`scripts\website-screenshots.ps1` scenes).
2. Review every image: no owner user name, PC name, personal files or cloud file names.

Acceptance: the three images match the others in theme and size; reviewed before commit.

Testing:

- `scripts\website-screenshots.ps1` run end to end in the VM without errors.
- Each new image compared with its neighbours (size, dark theme, test folder) and with the old
  image (same view); every website page that shows them opened locally to check layout.
- Privacy review of every pixel of the three images: no owner user name, PC name, email or
  personal or cloud file names.

**Every goal's commit** also passes: `cargo fmt --all -- --check`, `cargo clippy --workspace
--all-targets --locked -- -D warnings`, `cargo test --workspace --locked`; for UI changes
`scripts\ui-smoke.ps1` on wgpu and glow and `scripts\perf-gate.ps1`. Results go in the goal's
PROGRESS entry, split into verified live, unit-tested only and not run.
