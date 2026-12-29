# Performance baseline

Captured 2026-12-07 at commit `0b446cd` before Phase 0 support-tool changes. These are local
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
| `ext:txt` query, 100,000 results | search 11.2 ms; query plus sort 70.2 ms |

The 100k listing time is the app's own `Listed in …` status. It covers background enumeration
and metadata collection, plus waiting for the UI consumer when the pipeline is bounded. It
does not measure end-to-end UI rendering or ordering latency. Index timings came from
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

## Owned listing pipeline check

Captured during the Phase 3 primary-listing migration, using the same debug build settings,
isolated configuration and an explicitly created directory containing exactly 100,000 empty
`file-000000.txt` through `file-099999.txt` entries:

| Pipeline | Reported listing time | Private bytes at 2.5 s | Working set at 2.5 s |
|---|---:|---:|---:|
| Before migration (`be9e524` binary) | 573 ms | 100 MiB | 176 MiB |
| Owned task, final 16-batch queue, run 1 | 485 ms | 100 MiB | 173 MiB |
| Owned task, final 16-batch queue, run 2 | 463 ms | 100 MiB | 172 MiB |

Memory values are rounded by `scripts/screenshot.ps1`. This is a small local paired check,
not a statistical performance claim, release benchmark or CI threshold. Both final captures
show the complete 100,000-entry listing. The initial two-batch queue experiment reported
1363/836 ms because the producer waited for the consumer; it was rejected in favor of a
larger bounded pipeline that retains overlap for the reference workload.

The historical owned fixture was `target\refactor-listing-perf-9bc05773`; creation used
create-new files, and enumeration verified every entry was an ordinary zero-byte file. It
is no longer present at the archive follow-up checkpoint. Current checks create fresh,
uniquely named temporary corpora and clean only those exact fixture trees, never the broad
`target` directory. Earlier screenshots/configurations are in `files\refactor-listing-tasks`.

## Supervised index-reader check

The Phase 3 nested-reader change reuses that retained, verified 100,000-empty-file corpus.
One local debug run reports:

| Workload | Result |
|---|---:|
| Folder index, including its root record | 100,001 records in 158.9 ms |
| Index-cache write / read | 29.2 ms / 56.4 ms |
| `ext:txt` query | 100,000 results in 14.4 ms |
| Query plus name sort, cumulative | 94.9 ms |

The example's `+sort` output is cumulative since query start, not isolated sort time.
The earlier table now labels that value accordingly. The file count and zero-byte sizes
were checked before this run. The separate temporary cache directory was created
exclusively and removed afterwards; no fixed-drive discovery/default scan was used.
The corpus was retained at that checkpoint. This single warm-filesystem sample is not a
paired statistical comparison, improvement claim, end-to-end UI measurement or CI threshold.
Evidence: session `refactor-index-workers/walk-verification.json`, shell 2617.

## Regression gates

- `scripts/perf-gate.ps1` builds an owned 100,000-file fixture, runs the index benchmark and
  fails when walk (5 s), cache write/read (1.5 s each) or `ext:txt` query + sort (2 s) exceed
  their budget, or when the item/result counts are wrong. Budgets are roughly 10-25x the local
  debug baseline, so only order-of-magnitude regressions fail on slower CI runners.
  Local debug check when the gate was added: walk 276.7 ms, cache 39.5/79.2 ms, query + sort 82.9 ms.
- `scripts/ui-smoke.ps1` runs eighteen scripted scenes by default (main, command palette,
  Settings, About, narrow About, dual pane, dual pane at the 640x400 minimum, Go to folder, Markdown Quick Look, CSV table and raw
  table views, and seven archive listing/navigation/restoration scenarios) against owned fixtures and fresh configuration per scene. It asserts a zero
  exit code, that every scripted step parsed and was injected, that listing and icon work
  finished, that the resulting scene and entry count are correct, that the requested renderer
  actually initialized, and that two consecutive frames were identical. Both panes use owned
  fixture data; child environment overrides never modify the caller. Fixture/cache directories
  are unique per invocation rather than deleting a previous run's directory.
  Archive checks also retain session evidence and assert the exact member, native fallback on
  leaving, unchanged ZIP bytes and no adjacent extraction output. Rows are virtualized and
  catalogs retain their existing entry/child limits; these are correctness checks, not archive
  latency or decompression-memory budgets.
- `-Reference <dir>` adds strict pixel comparison, not portable golden-image coverage.
  Unique fixture paths, host WSL diagnostics, native icons, DPI and theme can change pixels
  between runs. Settings readiness is asserted in app state; its separate native viewport is
  not part of the root-window screenshot.
- **Evidence correction:** the original smoke script had no declared `Renderer` parameter,
  so earlier runs with `-Renderer wgpu` did not prove that wgpu was used. Current reports obtain
  the renderer from eframe's actual creation context rather than the environment or CLI request.
- Both run in `.github/workflows/regression.yml` (wgpu renderer for the UI smoke) on every
  pull request and push to master and dev, and the Release workflow runs it too: a release
  publishes only if Regression passes.
  The hosted run on `42a9fcb` exposed a UI
  viewport mismatch: the runner realized 1024x760 while the harness expected 1200x760.
  Commit `4146b72` requests the measured 1024x760 viewport; hosted Checks `49642857751` and
  Regression `49642857676` passed. The uploaded reports confirm all fourteen scenes are idle
  and stable (superseded 2026-12-25: the default list now has seventeen scenes), with the narrow About scene at 640x400. The harness waits for in-flight work and
  two completed frames between steps because the runner's software renderer can make a single
  frame slower than the step gap.

## Typed-provider follow-up check

The archive integration's final binary renders a fresh 100,000-file native folder through
`FilesystemProvider`, with the actual entry count, glow renderer, idle/stable captures, zero
exit and unchanged empty files asserted. Private/working-set samples at 2.5 seconds are
107.9/185.5 MiB. The historical corpus above was not reused.

The unchanged isolated index gate also passes: walk 279.1 ms, cache write/read 40.3/98.1 ms,
and cumulative query-plus-sort 90.8 ms, with 100,001 records and 100,000 query results.
These are single local debug observations, not paired comparisons or performance guarantees.
The separate 512-entry archive probe checks virtualized End/F5 selection and bounded footers
in a normal tab and the standalone window; it is not an archive performance budget.
