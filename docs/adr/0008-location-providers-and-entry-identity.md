# 0008. Lexical location providers and native entry identity

Status: accepted

## Context
Archives, cloud, WSL, network pages and FTP were separate code paths, and lexical
case-insensitive path comparison silently cancelled case-only renames and merged hard links.

## Decision
`core::provider::classify` maps addresses to providers with capabilities, without converting
paths. Lexical keys remain for traversal, caches and grouping; mutation decisions use
`ops::names::same_entry`, where native identity (file ID or dev/inode) can veto a lexical match.
Mounted cloud drives are ordinary volumes; archives and search results stay feature paths.

## Consequences
New remote backends add a provider kind instead of special cases in views. Case sensitivity is a
hint (WSL), not a per-folder fact; junction aliases are not resolved by lexical containment.