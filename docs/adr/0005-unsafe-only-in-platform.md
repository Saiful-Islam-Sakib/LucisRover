# 0005. All `unsafe` code lives in lucis-rover-platform

Status: accepted

## Context
The app crate once held about 240 unsafe sites across a dozen files, with no safety policy.

## Decision
Win32/COM/WinRT code lives only in `lucis-rover-platform`. Every other crate root uses
`#![forbid(unsafe_code)]`; platform requires a `// SAFETY:` comment on every unsafe block
(`clippy::undocumented_unsafe_blocks`). The app reaches native code through unsafe-free facades.

## Consequences
Native behavior is audited and tested in one place. Adding a native call means adding a safe
platform API first.