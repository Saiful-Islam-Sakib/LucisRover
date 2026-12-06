# Performance baseline

Captured 2026-12-07 at commit `5d982ce` before Phase 0 support-tool changes. These are local
debug-build reference points, not performance guarantees or CI thresholds.

## Environment

- Windows 11 Enterprise 10.0.26300, x86_64 GNU target
- Rust/Cargo 1.100.1
- eframe glow renderer
- Fresh app config for each run; the benchmark app runs used an empty index root to avoid
  indexing the PC's real drives while timing the UI

## Measurements

| Workload | Result |
|---|---:|
| New process to main-window handle, 5 runs | median 394 ms; range 378–503 ms |
| App private bytes, 2.2 s after window handle, 5 runs | median 53.9 MiB |
| App working set at the same sample point | median 132.4 MiB |
| `C:\Windows\System32` listing, 4,863 entries, one capture | 44 ms |
| UI listing of 100,000 empty `.txt` files in one directory | 514 ms |
| App private bytes 2.5 s after starting the 100k listing | 107 MiB |
| Index walk of the 100k-file fixture (100,001 records including root) | 190.8 ms |
| Index-cache write (5 MB) / read | 32.2 ms / 70.9 ms |
| `ext:txt` query, 100,000 results | search 11.2 ms; sort 70.2 ms |

The 100k UI listing time is the app's own `Listed in …` status, so it includes enumeration,
metadata collection and its normal ordering. Index timings came from
`cargo run -p lucis-rover-index --example bench -- <fixture-root-with-trailing-slash> ext:txt`;
the initial compile was not included. The fixture had no file contents and one directory level.

Screenshot references and their checksums are outside the repository in the session artifact
`phase0-screenshots/manifest.json`. Re-capture with `scripts/screenshot.ps1`; compare static,
same-machine screens with `scripts/screenshot-diff.ps1`.

## Limits

These are single-machine, mostly warm-filesystem measurements from debug builds. They do not
represent full-drive indexing, cold-cache starts, deep trees, long paths, network shares, other
hardware or release builds. Collect repeated release and cold/warm results across representative
machines before setting regression thresholds in CI.
