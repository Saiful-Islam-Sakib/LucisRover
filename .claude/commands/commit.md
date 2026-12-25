---
description: Propose a Gitmoji commit and run it only after approval
argument-hint: "[optional hint about scope or intent]"
allowed-tools: Read, Bash(git status:*), Bash(git diff:*), Bash(git log:*)
---

Create a git commit for the current changes. Optional hint from the user: $ARGUMENTS

1. Run `git status` and `git diff` (also `git diff --staged`). Read untracked files that may
   belong in the commit. If there is nothing to commit, say so and stop.
2. Read `.claude/gitmojis.json` and the "Git Commits" section of `CLAUDE.md`.
3. Choose the files that belong to one logical change. If the changes are unrelated, propose
   separate commits. Never include secrets, credentials or signing keys; warn the user if any
   appear in the changes.
4. Pick the emoji from `.claude/gitmojis.json` whose description best matches the intent, and
   write the message according to `CLAUDE.md`.
5. Show the user the exact list of files to be staged (noting any already staged) and the exact,
   complete commit message. Ask for approval, then **stop and wait**. Do not run `git add` or
   `git commit` yet. The hint above does not count as approval.
6. Only after explicit approval, stage exactly those files by path and run `git commit` with
   exactly that message. If the user asks for changes, show the revised proposal and ask again.
7. If the `commit-msg` hook rejects the message, show its error, propose a corrected message and
   ask again. Never use `--no-verify`.
8. Report the resulting commit hash and subject. Do not push.
