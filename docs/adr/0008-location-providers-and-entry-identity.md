# 0008. Lexical location providers and native entry identity

Status: accepted

## Context
Archives, cloud, WSL, network pages and FTP were separate code paths, and lexical
case-insensitive path comparison silently cancelled case-only renames and merged hard links.

## Decision
`core::provider::classify` maps addresses to providers with capabilities, without converting
paths. Lexical keys remain for traversal, caches and grouping; mutation decisions use
`ops::names::same_entry`, where native identity (file ID or dev/inode) can veto a lexical match.
Mounted cloud drives are ordinary volumes; search results stay feature paths.

The archive follow-up adds `Location::{Filesystem, Archive}` and a fallible, cancellable streaming
`LocationProvider::list` interface shared by native enumeration and cached archive catalogs.
Archive locations keep the native container separate from validated, case-sensitive member names;
they never yield an OS mutation path. Native batching is unchanged. Read-only archive tabs keep
an empty native Pane; accepted Open work stays globally owned, not in the disposable tab.
Session/workspace fields are additive, with native fallback folders for older readers.

## Consequences
New remote backends add a provider kind instead of special cases in views. Case sensitivity is a
hint (WSL), not a per-folder fact; junction aliases are not resolved by lexical containment.
The interface currently covers listings, not universal provider reads or mutations. Archives use
the existing guarded temporary-copy Open service. Remote backends and writable archives remain
separate work.