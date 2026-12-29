# v0.3.0 plan: goals, status and prompts

Owner request, 2026-12-29: finish the open items and ship them as v0.3.0. All work goes in one
PR (`feature/v0.3.0` into `dev`); then an RC from the release branch, checked in the VM
`LucisTest`, then the release PR into `master`.

**This file is the resume point.** If a session is lost or cleared, read this file, find the
first goal not marked done in the status table, and run its prompt with `/goal`.

## Status

Update this table in the same commit that finishes a goal.

| Goal | What | Status | Commit | Notes |
|---|---|---|---|---|
| [01](01-index-writer.md) | One search-index writer across processes | done | b55883a | verified live in the VM 2026-12-29 |
| [02](02-list-merge.md) | Lists of named items merge item by item | done | 4171d10 | verified live in the VM 2026-12-29 |
| [03](03-window-routing.md) | Dialogs, notices and Settings open in the right window | done | 5b1a3ad | verified live in the VM 2026-12-29 |
| [04](04-screenshots.md) | Website screenshots without account details | done | 5c09892 | retaken in the VM 2026-12-29, owner reviewed |
| [05](05-housekeeping.md) | Merged local branches, `LEFTOVERS.md` | done | 1b6fb77 | 14 merged branches deleted 2026-12-29, owner approved |
| [06](06-release.md) | PR into `dev`, v0.3.0 RC, VM checks, release | done | e0e39f5 | PR #50, rc.1 checked in the VM 2026-12-30, v0.3.0 released (PR #51, back-merge #53) |

Commits are the hashes on `dev` after PR #50 was rebase-merged (the branch hashes changed).

Status values: `not started`, `in progress`, `done`, `blocked: <reason>`.

## How to run the goals

For each goal, in order:

1. Optional: `/clear` for a fresh context. The prompt below is self-contained.
2. Paste the goal's prompt after `/goal`, for example `/goal <prompt 01>`.
3. Approve the commit Claude proposes at the end (Claude never commits without approval).
4. Run `/compact` before the next goal.

Claude cannot run `/goal`, `/compact` or `/clear` itself; the owner types them.

## Context every goal needs

- **Repo:** `C:\source\LucisRover` (Windows 11, Git Bash and PowerShell 7). Branch
  **`feature/v0.3.0`**, made from `dev` on 2026-12-29; the PR into `dev` is opened in goal 06.
- **Read first:** `CLAUDE.md` (rules, checks, git and release flow), the goal's file here, the
  top of `docs/PROGRESS.md`. `docs/DESIGN_SYSTEM.md` before any UI change.
- **Rules that matter most** (all in `CLAUDE.md`): ask before every `git commit`, push, PR,
  merge and release step; Gitmoji subjects from `.claude/gitmojis.json`; bug fixes and
  refactors in separate commits; no `unsafe` outside `lucis-rover-platform`; owned named tasks,
  never a bare `thread::spawn`; tests use owned temp folders only. Never touch
  `.lucis-rover.zip` or `%USERPROFILE%\.lucis-rover\`. `.claude/skills/` and `LEFTOVERS.md`
  are never committed.
- **Checks before each commit:** `cargo fmt --all`, `cargo clippy --workspace --all-targets
  --locked -- -D warnings`, `cargo test --workspace --locked`; for UI changes also
  `cargo build -p lucis-rover --locked`, `./scripts/ui-smoke.ps1 -Renderer wgpu -Viewport
  1024x760`, the same with `-Renderer glow`, and `./scripts/perf-gate.ps1`. A release build
  (`cargo build -p lucis-rover --release --locked`) takes about 15 minutes.
- **VM `LucisTest`** (Hyper-V, kept permanently): user `tester` has no password; PowerShell
  Direct with `New-Object PSCredential('tester',(New-Object SecureString))`. Drive the desktop
  with `%LOCALAPPDATA%\LucisTestVM\uia.ps1 -Name <n> -Process LucisRover -Action
  <none|click:Name|point:x,y|keys:...> -SettleMs <ms>`; screenshots land in
  `%LOCALAPPDATA%\LucisTestVM\out\<n>.png`. Start apps through an interactive scheduled task
  (copy `LucisRun`'s principal and settings). Back up `%APPDATA%\LucisRover` in the VM first
  and restore it after. UAC prompts in the VM need the owner to click Yes in VM Connect. A
  non-elevated script can't click inside an elevated window; read it from screenshots.
  The app's window title is empty to UI Automation, so `keys:` may hit another window.
- **Finishing a goal:** set its row above to `done` with the commit, append a dated entry to
  `docs/PROGRESS.md` (verified live / unit-tested only / not run), update every affected doc
  (`CLAUDE.md` working agreement list), propose the commit, then remind the owner to `/compact`.

## Prompts

### Prompt 01: search index

```text
Work on Goal 01 of the v0.3.0 plan in C:\source\LucisRover, branch feature/v0.3.0 (check it out
if needed; it must not be dev or master). Read CLAUDE.md, docs/plans/v0.3.0/README.md (context
and status) and docs/plans/v0.3.0/01-index-writer.md, then the top of docs/PROGRESS.md.
Set Goal 01 to "in progress" in the README status table. Implement the goal: only one process
writes the Tantivy content index (crates/lucis-rover-content/src/store.rs, writer()); others
open it read-only with no error, reload to see commits, and take over when the writer closes;
services/content_svc must show no status-bar error for a busy lock. Write every test listed
under "Testing" in the goal file, run all checks from the README, then do the live VM check
described there (back up and restore the VM's %APPDATA%\LucisRover; an administrator window
needs the owner to approve UAC, so ask first). Finish as the README says: status row done,
PROGRESS entry, docs, then show the files and the proposed Gitmoji commit message and wait for
my approval. After the commit, remind me to run /compact.
```

### Prompt 02: list merging

```text
Work on Goal 02 of the v0.3.0 plan in C:\source\LucisRover, branch feature/v0.3.0. Read
CLAUDE.md, docs/plans/v0.3.0/README.md and docs/plans/v0.3.0/02-list-merge.md, then the top
of docs/PROGRESS.md. Set Goal 02 to "in progress". Implement item-by-item list merging as an
opt-in in the protected store (crates/lucis-rover-services/src/persistence/store/merge.rs and
store.rs, used through crates/lucis-rover/src/services/stores/config.rs and
app/bootstrap.rs) for bookmarks, tags, workspaces, search folders, saved searches and Linux
mounts, each keyed by its item identity; session, settings, journal and queue keep whole-list
merging. Write every test under "Testing" in the goal file, run all checks, do the live VM
check (two windows adding bookmarks within 2 seconds; the administrator window needs my UAC
approval, so ask first). Finish as the README says and wait for my commit approval, then
remind me to run /compact.
```

### Prompt 03: window routing

```text
Work on Goal 03 of the v0.3.0 plan in C:\source\LucisRover, branch feature/v0.3.0. Read
CLAUDE.md, docs/DESIGN_SYSTEM.md, docs/plans/v0.3.0/README.md and
docs/plans/v0.3.0/03-window-routing.md, then the top of docs/PROGRESS.md. Set Goal 03 to
"in progress". First read how windows, overlays, dialogs, notices and Settings pick their window
today (app/overlays.rs, the multi-window code from PR #42, ui/widgets/windows.rs) and tell me
the approach and size before changing code. Then implement it so dialogs, confirmations and
Settings open in the window where the action started and background-work notices go to the
window that started the work. Write the unit tests and the new ui-smoke scene
"window-routing" listed in the goal file, run all checks including ui-smoke on wgpu and glow
and the perf gate, then the VM check. Update FEATURE_GUIDE and DESIGN_SYSTEM if behaviour or
patterns change. Finish as the README says and wait for my commit approval, then remind me to
run /compact.
```

### Prompt 04: screenshots

```text
Work on Goal 04 of the v0.3.0 plan in C:\source\LucisRover, branch feature/v0.3.0. Read
CLAUDE.md, docs/plans/v0.3.0/README.md and docs/plans/v0.3.0/04-screenshots.md. Set Goal 04 to
"in progress". Retake website/assets/screenshots/terminal.jpg, properties.jpg and storage.jpg
in the VM LucisTest (account tester, dark theme, the same fixture folder as the other
screenshots; see scripts/website-screenshots.ps1 and the LucisWeb scheduled task). Back up and
restore the VM's %APPDATA%\LucisRover. Show me each image and check it for any owner user name,
PC name, email or personal or cloud file names before replacing anything; keep the old image if
in doubt. Do the checks under "Testing". Finish as the README says and wait for my commit
approval, then remind me to run /compact.
```

### Prompt 05: housekeeping

```text
Work on Goal 05 of the v0.3.0 plan in C:\source\LucisRover, branch feature/v0.3.0. Read
CLAUDE.md, docs/plans/v0.3.0/README.md and docs/plans/v0.3.0/05-housekeeping.md. Set Goal 05 to
"in progress". Run git fetch, list the local branches, and for each branch named in the goal
check it is merged into origin/dev (git branch --merged origin/dev, or gh pr list --state
merged --head <branch>). Show me the list of branches you will delete and any that are not
merged, and wait for my approval before deleting. Then refresh LEFTOVERS.md (git-ignored, never
commit it), prune worktrees, and do the checks under "Testing". Finish as the README says
(this goal's commit only changes the plan files and PROGRESS) and wait for my commit approval,
then remind me to run /compact.
```

### Prompt 06: PR and release

```text
Work on Goal 06 of the v0.3.0 plan in C:\source\LucisRover, branch feature/v0.3.0. Read
CLAUDE.md (Branches and releases), docs/plans/v0.3.0/README.md and
docs/plans/v0.3.0/06-release.md, then the top of docs/PROGRESS.md and docs/UPDATES.md. Check
goals 01 to 05 are "done" in the README; stop and tell me if not. Set Goal 06 to "in progress".
Ask me before each of these, one at a time: push and open the PR feature/v0.3.0 into dev (body
summarises goals 01-05 and their verification; merge after CI is green); run the Start release
workflow with 0.3.0; run the Release workflow on release/0.3.0. Then run every VM check in the
goal file on the RC (back up and restore the VM's %APPDATA%\LucisRover; UAC prompts need me).
A failed check stops the release: propose a fix on release/0.3.0 and a new RC. When all pass,
record the results in docs/PROGRESS.md on the release branch (ask before committing), ask me
before merging the release PR into master, then watch "After merge to master" tag v0.3.0 and
merge the back-merge PR into dev after CI (ask first). Confirm /releases/latest returns v0.3.0.
Mark Goal 06 done in the README on dev through the back-merge or a follow-up PR, and remind me
to run /compact.
```
