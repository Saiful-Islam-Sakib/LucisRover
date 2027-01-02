# Progress log

Read this first when resuming. Specs: [REQUIREMENTS.md](REQUIREMENTS.md), design: [ARCHITECTURE.md](ARCHITECTURE.md), toolchain: [BUILDING.md](BUILDING.md).

## Working agreement

- The agent is now Claude Code (most of this log was written by GitHub Copilot CLI). Its onboarding file is the root [`CLAUDE.md`](../CLAUDE.md); read it before this log.
- Built milestone by milestone (see the list in ARCHITECTURE.md). **Update this log at the end of every milestone and propose a commit**, so each commit is a safe point to stop or resume. Commits are made only after the owner approves the files and the exact Gitmoji message (see `CLAUDE.md`).
- Decisions already made (don't re-ask): Windows only; Linux partitions are read and written through WSL 2, read-only by default and read-write as an explicit choice per mount. Disk management (format, create/delete/resize partition, initialize disk) has **shipped** behind the off-by-default Storage "Disk management" setting; it never offers the Windows system disk, requires typing `ERASE`, and runs through the elevated helper (`crates/lucis-rover/src/features/disk_management/`, `crates/lucis-rover-helper/src/diskadmin.rs`).
- **Keep all documents current with every change** (user request, 2026-12-19): each feature/fix PR updates, where relevant, `README.md`, `docs/FEATURE_GUIDE.md`, `docs/REQUIREMENTS.md`, `docs/TECHNICAL_GUIDE.md`, `docs/ARCHITECTURE.md`, `docs/PLUGINS.md`, `website/` pages and this log.
- Ask the user before any push, PR creation or merge.

## Status

**Search refresh follow-ups (2027-01-02, `fix/search-refresh-followups`):**
- **Refreshed results re-sorted every row.** `Pane::show_results` on a results page already shown (ungrouped, no filter text, one entry per path) now keeps unchanged rows in place and merges only new and changed ones, keeping the selection and cursor. Release timing with 3 of the rows changed, best of 5 on a busy host: 20,000 results 208 ms full rebuild vs 54 ms; 50,000 results 562 ms vs 150 ms. A test checks it always matches a full rebuild.
- **The in-place update ignored the result limit.** It now gets the search box limit and searches again when the list would go past it (the new test fails without the check).
- **Verified on the host**: fmt, clippy, 1,536 tests, ui-smoke 31/31 on wgpu and glow, perf gate; an app snapshot with a scoped index showed a file created in a subfolder during an open search appear with no notice.
- **Not verified**: the snapshot cannot tell an in-place update from a quiet full search (unit tests cover it); the replace is still about 23 ms at 20,000 results on a quiet host, above one frame; the VM recording of the fade with animation effects on and off is still to do.
- **The folder watcher searched again over index results.** The tab's folder watcher no longer searches again over results from the index (`BoxSearch::folder_changed`). A change in the searched folder, or one level below it, made it throw the search away and run it again, with the busy state shown at once, right after the in-place update. Checked in the VM on a release build with 20,000 results, animations off and on: after a subfolder rename and a file rename, the search box, status bar and list stayed unchanged. The renamed rows were below the visible part of the list; the in-place update itself was confirmed with temporary logging in the VM.
- Correction: the first VM recording for #65 ran with animation effects off (the remote session reports them on, the desktop session off). The "one-frame hold" put down to the re-sort was most likely just the missing animation.


**Checks of the unverified items and two fixes (2027-01-02, same branch, PR #65):**
- **Verified**: Search in files with Open results in: New tab, started from the right pane, opens and then reuses a tab on that side (host snapshots). Windows Search with no limit returned all 3,000 indexed test files and with a limit of 1,000 exactly 1,000 plus "limit reached" (VM `LucisTest`, release build).
- **Fix: streamed results froze the window on long lists.** Each Search in files batch re-sorted the whole list: at 50,000 results a 1,000-item batch took 227 ms (200,000 results: 860 ms). `Pane::append_results` now sorts only the new batch and binary-searches each row's place (grouped views still rebuild): 8 ms at 50,000, 51 ms worst at 200,000 with 5,000-item batches (release, timed with a throwaway test).
- **Fix: the in-place update fell back for most real changes.** Recorded in the VM: renaming a file inside a subfolder ran the whole search again, because Windows also reports the folder whose contents changed. A changed folder inside the search now drops the results under it and lists its matches again from the index, up to 20,000 items (more searches again in the background).
- **Seen in the VM, not fixed**: after a subfolder rename, the busy state appeared about 500 ms later and the window held one frame for about 150 ms, most likely the 20,000-result search box list re-sorting on the window's thread (not confirmed with an instrumented build). Not run: the recording with Windows animation effects off, and a VM re-recording after the fixes.


**One branch for review (2027-01-02, `feature/search-and-dialog-polish`):** the owner asked for one pull request instead of three. The branch starts from `feature/search-results-in-list` (which already holds `fix/dialog-wording-and-bar-spacing`, issue #59) and replays the four `fix/search-refresh-flicker` commits on top.
- Overlaps resolved: both sides added a box search test at the end of the file and a smoke scene (all kept: `search-files`, `restore-defaults`, `search-star`); the feature guide's search row keeps both descriptions. `Pane::all_entries` was added identically on both sides. The in-place update already respects the new result-limit setting, since it needs the shown count to equal the total.
- **Verified**: fmt, clippy `-D warnings`, `cargo test --workspace` 1,534 passed, ui-smoke 31/31 on wgpu and glow, perf gate. In the VM `LucisTest` (release build of this branch): Search in files opens its results page with no star and no in-box search icon, and the search box's star saves a search and fills. `website/assets/screenshots/search.jpg` retaken there.
- **Not verified**: a Windows Search query with no limit on a real index, very large result counts, the New tab option in the second pane, the fade during a background refresh frame by frame.

**Search box star (2027-01-02, same branch):** the owner checked the flicker fix live in the VM (it works) and asked for a better Save search control and one Search inside files button.
- The search box no longer has its own Search inside files icon (the toolbar button and Ctrl+Shift+F remain; in a narrow window, where the toolbar hides, the shortcut and the palette reach it). The × shows only with text.
- Save search moved from the status bar link to a star in the search box (owner's choice, option C): outline while the results can be saved, filled in the accent colour with "Saved as …" once saved (`SearchFolders::star`, also for a tab opened from a saved search). Clicking the outline star opens the existing name dialog.
- **Verified**: clippy, unit test for the star's states, new smoke scene `search-star`; the app's own snapshots of the empty box, a typed search, the hover, the dialog and the saved star.

**Search refresh flicker (2027-01-02, `fix/search-refresh-flicker`):** the owner saw the search box and status bar flicker every few seconds with a search left open.
- Cause: top-bar results from the file-name index searched again whenever the index's change counter moved, that is after any file change on any indexed drive, and each re-run swapped the magnifier for a spinner and the status for "Searching…". `should_refresh_using` now sends name searches through `relevant_changes`, as content searches already did, so only changes inside the searched folder count.
- In place: `BoxSearch::patch` takes the changed paths since the shown results and adds, updates or removes those rows (`Index::matches` decides as `Index::search` does; `Pane::all_entries`). It searches again, quietly, when a folder changed, the folder itself or one above it changed, the results were cut off at the limit, the search has tags or `content:` words, the history says too much changed, or the results came from a scan. A re-run that finds the same results leaves the list alone (`Entry` is now `PartialEq`).
- Quiet UI: `busy_after` shows a search the user started at once and a background refresh only after 300 ms; `ui/widgets` `busy_fade` fades it over 150 ms (held still when Windows' animations are off). The search box keeps its magnifier and fades a ring in before the clear button, in space kept free; the status bar keeps the last "Found in" line, dimmed, with "Searching…" to its left. DESIGN_SYSTEM and FEATURE_GUIDE describe it.
- **Verified**: fmt, clippy `-D warnings`, `cargo test --workspace` 1,515 passed (new: changes elsewhere don't refresh and inside do, which fails without the fix; rows added, removed and renamed in place with fallbacks for a folder and cut-off results; the busy delay), ui-smoke 28/28 on wgpu, perf gate. Live on the host (debug build, index limited to an owned temp folder with `LUCIS_ROVER_INDEX_ROOTS`): after files were written elsewhere and then a new match inside, the app's own snapshot showed the new row added, the magnifier and no busy state.
- **Not verified live**: the frames during a refresh (a host screen capture is not usable in snapshot mode), the fade itself, and a search on a busy drive over time. No smoke scene catches the busy state, since fixture searches end within a frame.

**Follow-up to the owner observations (2027-01-02):**
- Graphify's parse cache in `crates/graphify-out/` broke every cargo command, because the `crates/*` workspace glob took it for a crate. The root `Cargo.toml` now lists it under `exclude`; the `.gitignore` comment and CONTRIBUTING say so. **Verified**: with the real cache present, `cargo metadata` fails on the old line and passes on the new one, and `cargo check --workspace --locked` passes.
- **Verified live in the VM `LucisTest`** (release build of `dev` at `e98d1a9`), the three dialogs PR #63 restyled but had not run: the error dialog (deleting a file another process held open named Windows PowerShell and its PID), the close-programs dialog (End programs stopped the holder and the delete then finished, with Undo), and the force-disconnect dialog (Z: mapped through the app to a share on the VM, a file held open from the app's terminal; Disconnect anyway removed the mapping, confirmed in `Win32_MappedLogicalDisk` and `HKCU\Network`).
- `storage.jpg` and `properties.jpg` were retaken in the VM with `scripts/website-screenshots.ps1 -Scenes storage,properties` from that build, so they show the new sidebar and only VM details (Msft Virtual Disk, `C:\Rover\…` alias, the VM's volume serial). Display for the capture: tester's `LogPixels` 144 with `Win8DpiScaling` 1 and `Set-VMVideo` Single 1920x1200 (needs the VM off), then put back (values removed, `Win8DpiScaling` 0, `Default`); the VM is running at 1024x768, 100%. The test share, scheduled tasks and `C:\Rover` were removed.
- Fixed afterwards (2027-01-02): the delete confirmation now says "restore it" for one item, and a message bar with no actions or details no longer draws an empty row under its text (the extra space in the force-disconnect warning). A unit test measures the bar height. Search in files: the first field's heading "Look in" is now "Folder path", and its placeholder "Folder path" is now the example "e.g. C:\Projects", like the File name row (issue #61, owner chose this wording). Issue #58 (no visible way to refill a cleared folder): an empty folder field now means the current folder (Home on This PC and other pages), shown in the placeholder as "<path>  (current folder)", so there is nothing to refill and no "Choose a folder" error in normal use. The Home-icon button keeps its action but shows the sync icon (`glyph::SYNC`, owner's choice), greyed out while the field is empty or already holds that folder. Form errors now point at their field: `SearchRequest::new` returns a typed `RequestError`, the form keeps the field and message (`Invalid`), and the field gets a danger border with the message under it (`field_flagged`, `field_error`); any edit hides it, and date or size errors open Filters. The separate warning glyph beside the error bar was removed, the bar no longer runs past the panel's right edge, and the message bar's icon is now centred on its first line of text (it sat 2 points high because the semibold lead is taller than body text). Verified: unit tests for the fallback, each error's field, the edit hiding it, and the icon centring; debug-build captures of the cleared folder (searched R:\Demo\Projects) and of the "name, text or filter" error. Checked live in the LucisTest VM on 2027-01-02 (debug build, scripted scenes): the one-item delete prompt says "restore it" (with "Confirm before deleting" on; it is off by default), a regex error, a reversed date range, a date that isn't a date, a reversed size range (each flags its fields with the message under them), and "C:\Users\tester  (Home folder)" as the placeholder on This PC. A regex error now shows only the regex crate's one-line reason ("Invalid regular expression: unclosed group") instead of its multi-line pattern-and-caret text; unit-tested. The custom date range's From and To fields are now date pickers (`date_field`, a new widget: a month calendar, nothing typed; owner's choice of an own widget over egui_extras, calendar only). A saved search with typed text still gets the "should look like 2024-12-31" message. Checked live in the LucisTest VM on 2027-01-02 (debug build, scripted scenes): the calendar opens on the current month with today ringed and Monday first, previous month works, a day picked in each field shows with a clear button, a reversed range flags both fields, Today plus Search filters the results, and the clear button empties the field; unit test for the grid's first day. Not checked: keyboard use inside the calendar (not built), the light theme and the Fluent icon set. Dialogs (owner asked for a better-looking Recycle Bin prompt; chose the full layout from a mockup, with the frame fix for all dialogs): every `egui::Modal` now comes from `widgets::modal`, an opaque `chrome` fill (the glass window fill matched the panels behind it), a 20-point margin and a darker backdrop. The delete prompt has an icon tile and an item card (real icon, name, folder, size; five rows, then "and N more" and the total when every size is known) instead of the repeated name and a bullet list; `ConfirmDelete` carries the selection's listing entries so the dialog never reads the disk. Permanent deletes open with Cancel focused and no longer confirm on Enter alone (they did before, even with Cancel focused); a unit test presses Enter on each variant. Checked in the VM: one item, nine items with a folder (no total), three pictures (145 KB in total), permanent delete in dark and light, and Batch rename on the new frame. Keyboard focus ring (owner approved, 2027-01-02): `primary_button`, `danger_button` and `ghost_button` draw a 2-point accent ring 2 points outside the button while it has keyboard focus (egui focuses buttons only from the keyboard or code, never a click); a unit test checks that only the focused button has one. Checked in the VM: the ring is on Cancel when a permanent delete opens and on Delete permanently after Tab. A second Tab moves the focus out of both buttons (egui's focus order), so a third Tab is needed to get back. Search in files (owner's wording, 2027-01-02): the "Containing text" heading is now "Find text", with an info icon (`heading_with_tip`) whose tooltip lists the files it reads (Office, OpenDocument, PDF, RTF, HTML and any plain-text file) and what it skips (old .doc/.xls/.ppt, binary files, text over 8 MB, RTF and HTML over 16 MB, other documents over 64 MB). The header's info icon was removed: it was the only other place for this and wrongly said only UTF-8 text up to 8 MB is read. Checked in a debug-build capture on the host (tooltip on hover); the website search screenshot was retaken and its description updated. Not checked: keyboard access to the tooltip (hover only, like the old icon). Milestone 4 of 4, safer Restore defaults (2027-01-02, same branch): the Settings footer link is now a ghost button with the UNDO icon, and it asks first: "Restore all settings to their defaults?" with the text the owner approved; Cancel has the focus, so Enter keeps the settings. Column widths are kept as before. Fixed on the way: while filtering Settings with the content index on, the Search page stopped after "Skip these folders", hiding the Everything, Search in files and Result limits rows. Unit tests: every setting resets but the column widths (each field changed through the saved form), and filtering reaches the later Search sections (fails without the fix). New smoke scene `restore-defaults` (opens the dialog only). Checked on the host (debug build): the dialog and its focused Cancel, Enter cancelling (a Search in files limit of 5 stayed), and confirming (the settings came back to their defaults). All 1,530 tests, all 30 smoke scenes and the perf gate pass. This completes the Search in files plan. Search in files, milestone 3 of 4 (2027-01-02, same branch): Settings › Search › Search in files › "Open results in" chooses Current tab (default) or New tab (`files_search_new_tab`). In New tab mode a search reuses the tab on that side still showing Search in files results, else opens a new tab at the searched folder; either becomes active. No unit test: the choice is on `App`, which has no test harness. Checked on the host (debug build, sample drive): the first search opened a third tab, a second search replaced the results in that same tab, and the setting row shows Current tab by default. All tests, all 29 smoke scenes pass. Search in files, milestone 2 of 4 (2027-01-02, same branch): results stream into the file list and both result limits are settings. The results page opens as soon as the search starts and fills in every 250 ms (`Pane::append_results`); Stop keeps what was found. Settings › Search › Result limits (`box_search_limit` 20,000, `files_search_limit` 1,000; 0 = no limit, with the note "0 means no limit. Large searches use more memory.") replace the fixed caps: the search box, the Search in files walk and its Windows Search reader use them. The Windows Search row cap (was 2,000) is now twice the result limit, and 0 drops the SQL `TOP` and reads the rowset to its end. When the limit is reached, the panel's ⓘ notes say where to change it. Unit tests: the walk limit and streamed hits, the Windows Search limit, rows and SQL, a zero row cap reading to the end, batches while running, and appending to the results page. Checked on the host (debug build): the Settings rows and note, and a text search over this repository caught while running (34 results listed, Searching… and Stop in the panel); all 29 smoke scenes and the perf gate pass. Not checked: a Windows Search query with no limit on a real index, and very large result counts (each batch re-sorts the whole list). Search in files results page, milestone 1 of 4 (owner's plan, 2027-01-02; branch `feature/search-results-in-list`): results no longer show in the panel's small list. The search worker also builds full list entries, and when it finishes the tab that started it goes to the searched folder (Back returns) and shows them as a results page titled "Search in files: <text>" (`Pane::show_results`), with sorting, multi-select, file operations, context menu, preview and drag. `BoxSearch::files` marks the page so the search box leaves it alone (`hold_files`): it stays while the box is empty and the tab is in that folder, typing in the box replaces it, and opening another folder or Esc with nothing selected ends it. A file operation rechecks only the changed hits (a deleted hit leaves; a renamed one leaves too, as its new name wasn't searched). Hovering a hit shows the matching line for plain-text searches (not regex). The panel keeps the form and shows "N results in the file list" (just "N results" once no tab shows them). The engine no longer builds matching lines, sizes or folder flags the list reads itself. In narrow lists, results now drop the date before the Folder column (also for the search box's results). Unit tests: the found entries and page name, `hold_files`, the narrow columns. Checked on the host (debug build, scripted scenes on the sample drive): a name search (10 hits, two in a subfolder), a text search with the hover line, and Esc; new smoke scene `search-files`; all 29 smoke scenes and the perf gate pass. Not done yet: streaming and the limits (milestone 2), the new-tab setting (3), Restore defaults (4). Not checked live: the force-disconnect message bar (it needs a cloud mount that refuses to disconnect; a unit test measures the bar).

**Owner observations (2027-01-01, `feature/owner-observations`):** seven items from the owner, one commit each plus a fix commit.
- Accent colours: 16 presets ordered by hue, drawn as 14 px dots on their own line under the setting (`settings/widgets.rs`, `ui/widgets/rows.rs` `setting_row_below`).
- Dialogs follow `docs/DESIGN_SYSTEM.md`: shared `danger_button`, `dialog_buttons` and `Theme::on_fill`; muted explanations, message bars for warnings, buttons right-aligned with Cancel at the far right. Covers delete, copy review, conflict, programs, error, quit, network, cloud, diff, pack, search folders, rename, compare, plugins, workspaces, tags and duplicates.
- Terminal: one tab per session (`views/terminal.rs` `Terms`), + for the default shell and a menu of the shells found (`services/terminal/shells.rs`: PowerShell 7, Windows PowerShell, Command Prompt via `SystemTool::Cmd`, Git Bash, each WSL distribution); a Default shell setting on the Files page; follow-folder per shell. The quit dialog counts every session.
- Sidebar: a chevron at the top (Ctrl+Shift+B, `Cmd::ToggleSidebar`) collapses it to a 56 px icon rail, remembered in `settings.sidebar_collapsed`; a clear button on the RECENT heading and Remove from Recent per item.
- Recycle Bin page (`features/recycle_bin/`, `Provider::RecycleBinPage`): reads the current user's `$I`/`$R` records on every fixed drive (`lucis-rover-platform/src/fs/recycle/list.rs`), restores, deletes permanently or empties through the normal job queue, lists again after each operation and when reopened.
- Live-test fixes (commit 5): sidebar rows clip below the toggle; one tooltip per rail row; Recycle Bin wording for one item; terminal tabs clip after the icon and reveal the active tab whole; quit dialog wording for several shells.
- Docs: README, REQUIREMENTS, FEATURE_GUIDE, TECHNICAL_GUIDE, ARCHITECTURE, DESIGN_SYSTEM, LIVE_TESTS (1.2, 1.2a), `docs/graphs/FEATURE_GRAPH.md`, `website/features.html`; `graphify-out/` rebuilt on this branch (13,175 nodes, 478 communities).
- **Verified**: fmt, clippy `-D warnings`, `cargo test --workspace` (889 passed in the app crate), ui-smoke 28/28 on wgpu and glow (new scenes `sidebar-recent`, `sidebar-rail`, `recycle-bin`; none deletes or restores), perf gate. Live in the VM `LucisTest` (release build): every item above, including PowerShell, Windows PowerShell, cmd, Git Bash and Ubuntu tabs, follow-folder on a path with a space, quit ending all shells, Restore / Delete permanently / Empty checked on disk, the delete, copy-review and conflict dialogs (Keep both), and the collapsed sidebar after a restart. The quit-dialog wording change after the VM run was checked by fmt, clippy and the shutdown tests only.
- **Not verified live**: the error, close-programs and force-disconnect dialogs; Enter does not confirm Empty or Delete permanently (left as is). Website screenshots were not retaken.
- Incidents while testing: an early smoke scene sent the empty fixture folder `sub` from a temporary folder to the owner's real Recycle Bin (scene reverted, item left for the owner); a test injected Ctrl+Shift+` and opened 12 tabs in the owner's Windows Terminal (closed by process id).

**Several windows in one copy, like Explorer (2026-12-28):**
- The owner closed the app, started it, then started it again from Start and got a tab, where Explorer opens a second window. That was the design (default New tab), so the owner asked for Explorer's behaviour.
- One copy now shows several windows. Opening Lucis Rover again opens another window by default (Settings › Startup › "Opening Lucis Rover again": New window / New tab, New window first); **New window** (Ctrl+N, new command) and "Open folders in: A new window" open one in the same copy instead of starting a process. Each window has its own tabs, panes and split; settings, bookmarks, undo, transfers and recent folders are shared, and dialogs and toasts show in the window last used.
- `app/windows.rs`: each extra window is an eframe immediate viewport whose `WindowNav` is swapped into `App.navigation` while it draws, so every view and command runs unchanged. Closing the main window while others are open hands its place, tabs, position and size to the next window; closing an extra window drops it. Tab ids now come from one global counter. Listing caches and folder sizes see every window. Shell dialogs and drags use the drawing window as owner (`keyhook::current_window`), and `WindowInput::install_secondary` subclasses extra windows for Ctrl+C/X/V and Shift+Delete. Backdrop changes reach every window.
- The hand-over protocol lost its "open separately" answer: the open window always takes the launch and decides window or tab itself. `Request::Window` (spawning a copy) is gone; `--new-window` remains for the restart and DirectX fallback.
- Not restored across restarts: the session saves the last window closed, as Explorer reopens nothing.
- Verified live on the host (debug build, temporary config): a second launch exited and the first process showed two windows; closing the first window kept the app with the second in place; closing the extra then the last window ended the app. Window captures showed both windows themed alike; a new window's very first frame was drawn before sizing, so new windows now repaint for their first 30 frames.
- Verified live in the VM `LucisTest` (release build): starting on `a` and launching again on `b` gave one process with two windows; Ctrl+N in `b` opened a third; Ctrl+C on a file in `a` and Ctrl+V in `b` (an extra window) copied it; Shift+Delete in an extra window asked "Permanently delete" in that window (cancelled, file kept); closing the first window kept the others; closing the rest ended the app; the next start restored the last window's tab.
- Fixed after the first VM run: (a) extra windows now get the pointer and Ctrl/Shift tracking while files from another app hover over them, through an egui plugin (`ExternalDrag` in `app/windows.rs`), because eframe calls `raw_input_hook` only for the main window; (b) a drop now acts on the Ctrl/Shift state shown while hovering, not the state a frame after the drop (`drag_keys` in `views/dragdrop.rs`, with a test). A quick Ctrl release used to turn the copy the hint showed into a move, in the main window too; (c) restart, the final close, Close when done and the restore after a failed transfer now target the main window (`send_viewport_cmd_to(ROOT)`), since a command sent while an extra window draws went to that window; a restart no longer hands the main window over instead of restarting.
- Verified in the VM after those fixes: a Ctrl drag from Explorer onto a subfolder row of an extra window highlighted the row, showed "Copy", and copied into that subfolder even with Ctrl released at once; with the main window minimized, an extra window still navigated (Alt+Up).
- Known gaps: (1) extra windows have no accessibility tree: eframe 0.38 calls `init_accesskit` only for the root viewport (149 controls in the main window, 0 in an extra one), as with the existing tool windows. (2) Dialogs, toasts and Settings are app-wide and follow the window last used: a delete question moved windows after focus changed; it still acts only on the files it lists. (3) *(fixed 2026-12-29, see below)* Only the last window closed is restored. (4) *(fixed 2026-12-28, see below)*. (5) Every window is drawn in the main window's frame (eframe immediate viewports), so any repaint redraws all open windows and one slow frame stalls them all. (6) *(fixed 2026-12-29)* With "Opening Lucis Rover again: New tab", the tab goes to the main window, not the window last used. (7) *(fixed 2026-12-29)* Extra windows' positions and sizes aren't remembered. Gap (2) is left for later (owner, 2026-12-29). *(gap 2 fixed 2026-12-29 in v0.3.0 Goal 03, see above)*
- Window memory (2026-12-29, `feature/window-memory`): the session now saves every file-manager window, not only the main one: each extra window's tabs, dual-pane layout, place and maximized state (`session::WindowState`, `Session::windows`), and the main window's place (`Session::place`, `maximized`). With "Restore previous tabs" on, they reopen where they were; a place that no longer lands on a connected monitor is dropped (`ui/widgets::on_screen`, shared with tool windows). The main window's place is restored even with that setting off. A launch handed over with "Opening Lucis Rover again: New tab" opens its tab in the window used last and brings that window forward (`open_tab_in_last_used`). Older session files load unchanged (new fields default).
- Docs-only pull requests skip CI, and a generated code graph (2027-01-01). PR #56 (`be6e815`): a new `changes` job in `ci.yml` and `regression.yml` uses `.github/actions/docs-only`, and `checks`, `ui-smoke` and `perf` are skipped when a pull request changes only `docs/`, `graphify-out/` or Markdown files in the repository root. Job-level skips count as passed for the required checks; a `paths` filter on the workflow would leave them waiting forever. `THIRD-PARTY-NOTICES.md` still runs everything (it is compiled into Settings > About), and so do pushes to `dev` and `master`, releases and a failed `changes` job. PR #55 (`8ea39ac`) also added `graphify-out/`, a Graphify graph of `crates/` built at `2a81670`: a snapshot to rebuild now and then with `/graphify crates --update`, not a source of truth (some links are inferred). Its cache and the two files holding local paths are git-ignored. **Verified**: the detection script in 11 local cases and on shallow merge checkouts, including #55's real merge; on GitHub, #56 itself ran all three jobs and they passed. On GitHub, #57 (docs only) skipped all three jobs and stayed mergeable. No Rust code changed, so the cargo checks were not run locally.
- Docs cleanup (2027-01-01): deleted the finished plans `docs/plans/optional-integrations/` (goals 01 to 06, with the 2026-12-16 Sandbox and WSL evidence) and `docs/plans/v0.3.0/` (all six goals done, v0.3.0 released); both stay in git history (last at `2a81670`). Links to them in `README.md`, `docs/FEATURE_GUIDE.md`, `docs/TECHNICAL_GUIDE.md`, the graphs and `.gitattributes` now point to `docs/LIVE_TESTS.md`, which gained section 5 (install, update, repair, uninstall and OneDrive checks from Goal 05, run in a VM on the release candidate). The README status no longer says the verification gate is incomplete. `docs/graphs/CODE_GRAPH.md` gained the several-windows, shared-persistence-merge and single-content-index-writer edges; `docs/graphs/FEATURE_GRAPH.md` gained the several-windows node, fixes `views/details.rs` and drops "live proof pending" for Linux mounts. **Verified**: every relative link in the changed files resolves, and no tracked file outside `docs/archive/` links to `docs/plans/`. No code changed, so the cargo checks, ui-smoke and the perf gate were not run.
- v0.3.0 Goal 06 (2026-12-30): PR and release candidate. PR #50 (`feature/v0.3.0`, goals 01 to 05) passed every CI check (build, checks, ui-smoke, perf) and was rebase-merged into `dev` on 2026-12-29 (the goal commits are now `b55883a`, `4171d10`, `5b1a3ad`, `5c09892`, `1b6fb77`, `797114c`). **Start release** with `0.3.0` made `release/0.3.0` (`25976a3`) and the release PR #51 into `master`; **Release** on that branch passed Checks and Regression, built, signed, passed `scripts/test-installer.ps1` and published `v0.3.0-rc.1` as a pre-release with the setup, update ZIP, `update.json` and `SHA256SUMS.txt` (all three hashes checked after download). **Verified live** in the VM `LucisTest` on rc.1 (VM checkpoint taken and `%APPDATA%`/`%LOCALAPPDATA%\LucisRover` backed up first, restored after): (1) in-app update from the installed 0.2.0, with two bookmarks (one in a group, with a note and shortcut), a two-tab workspace and a file tagged Red and Blue seeded in 0.2.0's format and read by 0.2.0 first, and its 17-entry undo history: Settings > Updates (source set to a folder holding the RC's `update.json` and ZIP) offered 0.3.0-rc.1, Install staged it (`current` 0.3.0-rc.1, 0.2.0 kept, `config-backup` written), Restart now ran the RC; bookmarks, tags, workspaces, undo history, mounts, searches, search folders and queue were identical to the 0.2.0 files and all 93 settings unchanged; the sidebar showed the workspace, both bookmarks and the tags. (2) Silent upgrade (`/VERYSILENT`) over it: exit 0, uninstall entry "Lucis Rover 0.3.0-rc.1"; the next start through the launcher ran the RC, OpenGL failed and it restarted with DirectX 12; `versions.json` kept `current` 0.3.0-rc.1 with nothing marked bad. (3) Administrator window from "Open a new window as administrator" (owner approved UAC): it wrote `session-admin.json`, and after a new folder `journal-admin.json` (2 entries) and `queue-admin.json`, while `journal.json` stayed byte-identical; Settings > Search showed "48,753 documents indexed; another Lucis Rover window keeps them up to date" in the admin window and the writer status in the normal one, no index or lock error in either status bar or the log. (4) Ctrl+D in the admin window and then the normal window 1.5 s apart: `bookmarks.json` kept both. (5) A second window (Ctrl+N) beside the first: Settings and Shift+Delete's "Permanently delete" opened in it and stayed there after the first window took focus (cancelled, file kept). (6) Storage, Drive health, Properties, Quick Look, Browse archive, Checksums, Compare files and Disk usage each opened, were moved, closed and reopened at the moved place; all eight places were in `session.json` after closing the app, and Checksums and Browse archive reopened there after a restart. (7) Interactive uninstall (owner approved its UAC): it asked about the bundled rclone (kept), removed the program and the uninstall entry, and kept `%APPDATA%\LucisRover` (37 files, all bookmarks); it did not ask about WinGet packages because this VM's install has no `optional-installs.ini` (nothing recorded as installed by setup). After reinstalling the RC silently and adding that record for Everything (already installed), a second interactive uninstall asked about rclone and then "Everything was installed together with Lucis Rover. Remove Everything too?" (both kept). Observed once, not reproduced: the RC process exited without a log line or crash report while the owner connected VM Connect (the console session became the enhanced session and the desktop went from 1024x768 to 1920x1080); two repeats of the steps before it (second window with dialogs, then closed) kept the process running. Setup's own writing of `optional-installs.ini` when it installs a package was not run on the RC (verified for 0.2.0 on 2026-12-26). Release: the owner approved merging PR #51 into `master` (`da1c55d`); **After merge to master** tagged `v0.3.0` and opened back-merge PR #53, merged into `dev` after green CI (`12a56d3`); **Release** on the tag passed and `/releases/latest` returns v0.3.0 (not a pre-release) with the setup, update ZIP, `update.json` and `SHA256SUMS.txt`.
- v0.3.0 Goal 05 (2026-12-29): housekeeping. After `git fetch --prune` (which also dropped the stale `origin/feature/quiet-config`), all 14 local branches named in the goal appeared in `git branch --merged origin/dev` with their upstreams gone, and the owner approved deleting them: feature/address-star-overlap, cloud-cancel, cloud-folder-mounts, cloud-sidebar, cloud-ux, columns-terminal, leftovers, live-checks, no-hangs, reliability-and-windows, test-findings, ui-refresh, vm-findings and local release/0.2.0, each with `git branch -d`. None was unmerged. `LEFTOVERS.md` (local, git-ignored) refreshed: WinGet step dropped, goals 01 to 05 recorded as closed, Goal 06 and the eframe limits as open. **Verified**: `git branch` lists only `dev`, `master` and `feature/v0.3.0`; `git worktree prune` left only the main worktree; `git check-ignore LEFTOVERS.md` matches `.git/info/exclude`. fmt, workspace clippy and workspace tests (1495 passed, 0 failed) pass. Not run: ui-smoke and the perf gate (no app code changed). Local `master` is still behind `origin/master` (left as is).
- v0.3.0 Goal 04 (2026-12-29): website screenshots without account details. `terminal.jpg`, `properties.jpg` and `storage.jpg` (kept from 2026-12-17) were retaken in the VM `LucisTest` (account `tester`) with `scripts/website-screenshots.ps1` and the current release build, dark theme, the usual sample folder. Script changes: base settings now set `theme = 'Dark'` so captures don't follow the PC's theme (`light`/`contrast` still set their own); it loads `System.IO.Compression` so it runs under Windows PowerShell 5.1; the `terminal` scene no longer starts a nested `pwsh -NoProfile` (pwsh isn't on every PC, and the nested shell never showed its prompt in the VM) but replaces the prompt and clears the screen in the terminal's own shell before `Get-ChildItem -Name`; the header notes the images need a display at 150% scaling. VM display: the 1800x1140 capture needs a 1920x1200 desktop at 150%. The enhanced-session VM Connect window fixes the session at its own size, so with the owner's VM Connect closed the console was set to 1920x1200 (`Set-VMVideo -ResolutionType Single`) and 150% (per-monitor `DpiValue` 2 plus the live scale override), then put back (`Default`, 100%, registry values removed); the VM was left off. Capturing at 100% with `ui_scale` 150 was rejected: snapshot mode checks `LUCIS_ROVER_TEST_VIEWPORT` in points, and Windows clamps a window taller than the screen (1800x1080 observed). **Verified live**: the whole script (28 scenes) ran end to end in the VM without errors (fixture and Recycle Bin guards passed), every image 1800x1140, storage 1800x1050; the three new images were compared with the old ones and with `checksums.jpg` (same embedded tool-window style, dark theme, test folder) and reviewed for privacy: no owner user name, PC name, email or personal or cloud file names (storage shows Msft Virtual Disk, Ubuntu and the alias `C:\Rover\target\website-…\drive`; properties shows no owner); the owner approved the replacement. `index.html` and `features.html` rendered locally (headless Edge) with all four placements laid out correctly. fmt, workspace clippy and workspace tests (1495 passed, 0 failed) pass. Not run: ui-smoke and the perf gate (no app code changed); the other 25 VM images were not used (they differ only by VM details such as drive labels).
- v0.3.0 Goal 03 (2026-12-29): dialogs, notices and Settings open in the right window (multi-window gap 2). Before, every shared overlay and the finished-operation toast drew in the window used last, so a delete question moved windows when focus changed and a copy's toast showed wherever focus was. New renderer-free `ui/routing.rs` (`Routing`, `Window`): a dialog, confirmation, the command palette, the bookmark editor or Settings opened during a window's frame is pinned to that window until every one of them closes (`App::dialogs_open`, `app/overlays.rs`); one opened by background work goes to the window that started it; anything with no window goes to the window used last, as before. Each job records the window that created it (`Job::window`, set in `add_job`), so its review, conflict and error questions and its toast (`Toast::window`) show there. A closed window's dialogs, jobs and toast move to the window used last; when the main window hands over to the next window, what was pinned to that window moves to the main one. Found in the VM: Ctrl+C/X/V and Shift+Delete were kept in one global queue that the window focused at the next frame took, so a paste in window B followed by a quick switch pasted in window A. `lucis-rover-platform` `window_input` now records them per window handle (`take_keys(window)`, `discard_keys`), and each window takes only its own. Known limit: one ops dialog shows at a time, so a copy's question waits behind a dialog already open in another window. Status-bar notices now show only in the window that raised them: the window drawing when an action raised it, or the job's window while its results are handled (`Routing::working_for`, `App::draws_notice`); notices from work no window started (start-up, updates, indexing) show in the window used last. Tests: 6 routing tests (a notice raised while handling a window's job goes to that window, action window kept when focus moves, an action in a window not used last, background work to its starting window, no-window work to the window used last, a closed window's dialog moves, hand-over), a per-window key test in the platform crate, and a harness test for the new smoke step `window` (later input goes to the newest extra window). New smoke scene `window-routing` (`ctrl+n|window|ctrl+comma`, report field `dialogs=window`; `settings` and `reopen` now assert `dialogs=main`). fmt, workspace clippy, workspace tests (873 in the app), ui-smoke wgpu and glow (25/25 each) and the perf gate pass. **Verified live** in the VM `LucisTest` with a release build (separate config folder; `%APPDATA%`/`%LOCALAPPDATA%\LucisRover` backed up and restored): window A on `routeA`, a second launch opened window B on `routeB` in the same process, side by side; driven by an interactive scheduled task, each with window A brought to the front right after the action in B: Settings (Ctrl+,) opened in B and stayed there; Shift+Delete's "Permanently delete" opened in B (cancelled, file kept); a copy into a folder holding the same name asked its question in B (cancelled, file unchanged); a copy started in B pasted into B's folder and its toast "Copied y.txt to subB" showed in B. With the final build (notice routing added), the same run passed again, and Ctrl+C in B showed "Copied x.txt — paste with Ctrl+V" only in B's status bar (also after A took focus), then Ctrl+C in A only in A's. The first runs, before the key fix, pasted into A. Not run live: closing a window with a dialog open (unit-tested only).
- v0.3.0 Goal 02 (2026-12-29): lists of named items merge item by item. Before, the three-way merge took a changed list whole, so two windows adding bookmarks before either saved kept only the later window's list. Now `persistence/store/merge.rs` merges a list named in an `ItemKeys` table like an object keyed by item identity (added on either side kept, removed on one side where the other left it untouched removed, both changed: field by field, the same field takes the later save; order: this side's, then the other side's additions; an item repeated on one side keeps its first entry; an item without its key fields leaves the list taken whole). Opt-in per store with `JsonStore::merging_items` / `Configuration::merging_items` (`app/bootstrap.rs`), and `merge_values` takes the same table, so a window's own unsaved changes on top of a reload merge the same way: bookmarks (`items` by `path`), tag definitions (`defs` by `name`; tagged files were already keyed by path), workspaces (`list` by `name`), search folders (by `name`), saved searches (the whole item, as saving the same search again replaces it) and Linux mounts (disk number, serial, device id and partition number). Keys compare exactly, as the stores' own duplicate checks do. The session, settings, undo history and queue keep whole-list merging. Tests: 9 merge tests (add/add, add/remove, remove/remove, edit/edit, reorder on one side, duplicates by identity, whole-item and compound keys, lists not opted in), a two-store file test, and 7 app tests where two `Configuration` owners on one folder change it before either saves (one per opted-in store proving its key, including the bookmark case and a rename on both sides, and one store not opted in still taking the list whole). fmt, workspace clippy and workspace tests (867 in the app) pass; no UI change, so ui-smoke and the perf gate weren't run. **Verified live** in the VM `LucisTest` with a release build (config backed up and restored): an administrator window (owner approved UAC) and a normal window each pressed Ctrl+D on a different folder, driven by an elevated scheduled task, 2.0 s apart and again 0.38 s apart; `bookmarks.json` kept all four, and after both windows closed and the app restarted, the sidebar listed all four. Found while testing: Ctrl+D on a folder already bookmarked opens Edit bookmark (by design), it doesn't remove it. Not run live: tags, workspaces, searches and Linux mounts in two windows at once (unit-tested only).
- v0.3.0 Goal 01 (2026-12-29): one content-index writer across processes. Before, every process opened the Tantivy writer lazily, so a second process (the administrator window, or two versions during an update) failed with `LockBusy` and showed "Couldn't remove … Failed to acquire Lockfile". Now `lucis-rover-content` `Store::acquire` takes the writer lock or, while another process holds it, returns `Access::ReadOnly { changed }` after reloading the searches; on taking over it re-reads the state file when another process committed meanwhile. `content_svc` calls it each round: read-only it sets the new phase `Elsewhere` (Settings > Search: "another Lucis Rover window keeps them up to date"; search treats it as incomplete and also walks folders), republishes live content queries when the index changed, and retries every 2 s; no notice, no status-bar error. Tests: store (read-only second store sees commits, takes over with the committed state, a writer dropped without closing leaves the lock takeable) and service (busy lock: `Elsewhere`, no notices, commits become searchable, takeover reaches Ready). fmt, workspace clippy, workspace tests (860 in the app, 22 in content), ui-smoke wgpu and glow and the perf gate pass. **Verified live** in the VM `LucisTest` with a release build (settings and index cache backed up and restored): the administrator window started first (owner approved UAC) and wrote the index; a normal window started next showed "48,658 documents indexed; another Lucis Rover window keeps them up to date" and no error during more than 2 minutes together; `content:zebracorn` found the file in the normal window, and a new file's `content:quokkaline` was found in both windows (the owner typed it in the admin window); after the admin process was stopped, the normal window took over writing within 20 s (count rose to 48,675, writer status; its only note was the usual access-denied system folders of a non-elevated name index).
- Quiet configuration, CI fix (2026-12-29): PR #49's ui-smoke failed on every archive scene. The CI runner is elevated, so the app read `session-admin.json` while the script wrote `session.json`. The same would have hit anyone whose app always runs elevated (UAC off, or the owner's host, which elevates silently): after the upgrade it would have started with new, empty tab, undo and transfer files. Now only a process started by "Open a new window as administrator" uses the admin files: the relaunch passes `--admin-window` (`services/instance.rs`, `platform::desktop::relaunch_elevated` takes a leading argument), and the app checks that flag and elevation together. New platform test for the argument order.
- Quiet configuration, milestone 4 of 4 (2026-12-29): docs and live check. CLAUDE.md's rule is now "never delete or overwrite an unreadable file: move it aside, load the last good copy or defaults, say so; never save over a newer version's file" (owner decision); CONTRIBUTING, ARCHITECTURE › Persistence, TECHNICAL_GUIDE, FEATURE_GUIDE (windows and copies), DESIGN_SYSTEM (window list), ADR 0007 (dated note) and `website/features.html` / `technology.html` updated. **Verified live** in the VM `LucisTest` with a release build of this branch (config backed up first and restored after): (1) normal start with old recovery leftovers in the folder: no window, `.bak` copies written; (2) `bookmarks.json` written from outside while running: the sidebar showed the new bookmark within seconds, and a bookmark then added in the app kept both; (3) `settings.json` cut in half: no window, the damaged file kept as `settings.json.damaged-<random>.json`, settings loaded from `.bak` (dark theme kept), the notice logged; (4) "Open as administrator" (owner approved UAC): the admin window ran as its own process with its own `session-admin.json`, showed the shared bookmarks, and picked up a bookmark removed in the normal window. Fixed from the live run: the notice named the file twice; the 28 MB undo history got a `.bak` doubling every save on the UI thread, so the good copy is now kept only for files up to 1 MiB. **Not run live:** two windows changing different settings within the same 2 seconds (the VM's key-sending can't target the app's untitled window; unit tests cover it), journal-admin/queue-admin files (created on the admin window's first undoable action or queued transfer), two app versions at once. Seen, not new: two processes still contend for the content-index lock (the admin window's status bar showed "Failed to acquire index lock"), as in the rc.1 run.
- Quiet configuration, milestone 3 of 4 (2026-12-29): the Configuration recovery window is gone (`app/persistence/view.rs`, `App::configuration_dialog` and its overlay row removed). Owner decision: the admin window keeps its own undo history and transfer queue (`journal-admin.json`, `queue-admin.json`), Linux mounts stay shared. Every store is now shared (`Configuration::load` always merges; the strict mode, review, preserve and dismiss paths are removed). A failed save keeps its changes, is reported once as a notice and is tried again with the next save, instead of stopping until a manual retry. Closing: a failure in a scheduled file (settings, session and the like) no longer stops it (`Persistence::abandon_failed`); a failure in undo history, unfinished transfers or Linux mounts still pauses closing (`explicit_failed`), and the close dialog's "Close without saving" button is gone. Found while adapting tests: a save that finds valid JSON this version can't read (a newer version's file) now keeps it aside as `.damaged-` instead of merging over it. Tests that asserted the strict behaviour were rewritten for the new one (newer-version file never saved over, failed save retries, unreadable files kept aside, last good copy loaded). fmt, workspace clippy, workspace tests (859 in the app) and ui-smoke (wgpu and glow, all scenes) pass. Docs and the live VM run are milestone 4.
- Quiet configuration, milestone 2 of 4 (2026-12-29): the app uses it. Settings, bookmarks, tags, workspaces, search folders, saved searches and the session load with `Configuration::load_shared` (`services/stores/config.rs`); undo history, the transfer queue and Linux mounts stay strict. A shared save that merged another process's changes hands the result back (`take_reloaded`), with edits captured while it ran and the window's changes since its last capture kept on top (`merge_values`); `refresh` loads another process's save on the 2-second tick when nothing is unsaved, after capturing, so an unsaved change is merged rather than replaced (`app/persistence.rs` `refresh_configuration` / `adopt_configuration`). The session is merged but not adopted: it describes the window's own tabs. A busy file lock leaves the change for the next tick instead of failing; a damaged shared file is a notice, not a block; a leftover `*.recovery.json` is renamed `*.recovery.json.kept-<random>.json` at load. An elevated window uses `session-admin.json` (`app/bootstrap.rs`). 2 store tests and 4 wrapper tests added; fmt, workspace clippy and workspace tests pass (861 in the app). No UI change yet, so ui-smoke wasn't run; the recovery window still exists (milestone 3).
- Quiet configuration, milestone 1 of 4 (2026-12-29, `feature/quiet-config`): goal, remove the Configuration recovery window (owner; plan kept outside the repo). Owner decisions: a damaged file is moved aside and the last good copy or defaults loaded, with a notice (the CLAUDE.md rule changes in milestone 4); "Open a new window as administrator" stays, with its own session file. Store layer: `JsonStore` gains an opt-in merging mode (`merging`, `open_recovering`). A save after another process changed the file merges the JSON three ways (`store/merge.rs`: a value only one side changed takes that side, objects key by key, the same value changed by both takes this save) instead of failing; `refresh` loads another process's change when nothing is unsaved; `take_reloaded` tells the owner to apply the value. A damaged file at load is renamed `<name>.damaged-<random>.json` and `<name>.bak` (rewritten after each good load and save) or the defaults are loaded and saved back; a file damaged by another writer is kept aside the same way when saving. Strict mode (cloud metadata, update trust) is unchanged. 10 new unit tests; all 38 persistence tests pass. Not wired into the app yet (milestone 2).
- WinGet publishing dropped (owner, 2026-12-29): it doesn't remove the SmartScreen prompt, which was its main point here. Deleted `packaging/winget/`, `scripts/winget-manifest.ps1` and `docs/WINGET.md`; the README, download and code-signing pages and `CODE_SIGNING.md` offer only the setup download with its checksum and the "More info → Run anyway" note. Code signing stays off. The app's own WinGet use for optional components (setup tasks, Settings › Components, uninstall's package removal) is unchanged.
- v0.2.0 released (2026-12-29): `v0.2.0-rc.2` (with PR #45) passed in the VM `LucisTest`: silent upgrade over 0.1.2, Start-menu launch where OpenGL fails (DirectX 12 restart, launcher kept rc.2, one process), a second launch opening a window in the running process, both windows restored at their places after a restart, silent uninstall (removed the program, the whole `app` folder and the uninstall entry; kept `%APPDATA%\LucisRover` and, as a silent uninstall does, the bundled `rclone.exe`). PR #43 merged, `v0.2.0` tagged and published as latest, back-merge PR #46 merged. Signed in-app update from the real v0.1.2: Check for updates offered 0.2.0, Install staged it (`current` 0.2.0, 0.1.2 kept), and the next start through 0.1.2's launcher ran 0.2.0 (OpenGL failed, DirectX 12 restart, nothing marked bad); the uninstall entry became "Lucis Rover 0.2.0". 0.1.2's **Restart now** was cancelled by its "Cloud drives are still active" close (a OneDrive mount left by rc.2 that 0.1.2 didn't start); closing and starting again works, and 0.2.0 no longer asks. WinGet: `scripts/winget-manifest.ps1 -Version 0.2.0` validated; `winget install --manifest` in the VM verified the hash and installed silently, but **SmartScreen showed "Windows protected your PC"** first (WinGet marks downloaded installers as from the internet). Docs corrected (README, download and code-signing pages, `CODE_SIGNING.md`, `docs/WINGET.md`). Code signing stays off (owner). Not submitted to winget-pkgs (owner). Not checked: tool windows and the interactive uninstall questions in 0.2.0.
- Release v0.2.0 (2026-12-29): the first Release run stopped at `scripts/test-installer.ps1`, whose checks predated the uninstall that removes `{app}\app` (`5229728`, kept by the owner) and the cloud-drive stop in the silent-uninstall block (`9592470`); PR #44 updated them and `docs/UPDATES.md`. `v0.2.0-rc.1` then published, and a silent upgrade from 0.1.2 in the VM `LucisTest` set `current` to 0.2.0-rc.1 and the uninstall entry to 0.2.0-rc.1, kept 0.1.2 and installed no optional software. **Found, release blocker:** started through the launcher where OpenGL fails (the VM's console), the app restarts itself with DirectX 12 and the first process exited at once; the launcher took that early exit as a failed start, marked 0.2.0-rc.1 bad and opened 0.1.2 while the restarted copy kept running (two versions, index lock and `session.json` conflicts). Fixed: the first process now waits until the restarted copy has drawn (or exited, or 45 s, the launcher's own watch) before exiting (`services::update::wait_for_restarted`, unit tests). Checked in the VM with that build as 0.2.0-rc.1 and its start marker removed: the launcher kept 0.2.0-rc.1, one process, nothing marked bad.
- Website screenshots refreshed (2026-12-29): 25 of 28 recaptured from the current build. Tool windows (Storage, Properties, Quick Look, Checksums, Disk usage) open as their own OS windows since PR #40, which the one-frame capture missed; `LUCIS_ROVER_SNAPSHOT_EMBED=1` (set by `scripts/website-screenshots.ps1`) now draws them inside the main window, where they skip the wallpaper that covered it. The details pane's text preview drew line breaks as boxes (laid out as one line); it now draws one row per line. Kept from 2026-12-17: `terminal.jpg`, `properties.jpg` and `storage.jpg`, because on this PC the terminal loads the owner's PowerShell profile (its prompt shows the user and PC names), Properties shows the file owner's account, and Storage lists a personal drive alias. Making those three scenes account-neutral (a terminal without the profile, no owner, no unrelated aliases) is open. *(done 2026-12-29 in v0.3.0 Goal 04, see above)*
- Follow-up (2026-12-28, uncommitted on `feature/single-instance`): dragging items between the app's windows. An item drag now remembers its window (`ItemDrag::window`); only that window ends it, since it holds the mouse until the drop (before, the main window cancelled any drag started in an extra window on the next frame). The window under the pointer gets the pointer and Ctrl/Shift through the same input hook as external drags, draws the target and badge, and reports the target (`Windows::foreign_drop`) for the source window to drop on. Windows takes the drag (`DoDragDrop`) only after the pointer has stayed outside every app window for 150 ms, so crossing the desktop between two windows doesn't block the UI. A drop uses the Ctrl/Shift the badge last showed (`ItemDrag::keys`): a Ctrl drag released together with Ctrl used to move instead of copy, in one window too. Repaints during these drags go to the main window, which draws all of them. Verified in the VM with real mouse input (`drag:` now sends absolute `mouse_event` moves; `SetCursorPos` never started an egui drag): main → extra copy with Ctrl, extra → main move, a drag across the 10 px gap between windows, and "Can't drop here" over the source folder.
- Also fixed: the DirectX 12 restart after OpenGL fails (`relaunch_with_wgpu`) passed `--new-window`, which skips the hand-over, so two launches at once in a Hyper-V or RDP session gave two copies (seen in the VM, with Configuration recovery after both wrote `session.json`). The failed start has already closed its pipe, so the retry is now an ordinary launch; the same double launch now ends as one copy (VM).
- Settings layout (2026-12-28): rows and option cards keep their earlier look, but text no longer runs under controls or into the next card. `setting_row` measures its control (it reserved a fixed 200 px, so descriptions ran under sliders and the wallpaper swatches) and gives the text the rest: the title in one line, the description in two at most, longer text ending in "…" with the whole text on hover (`ui/widgets::trimmed`). Option cards (`cards`, "When to update") keep their 64 px height with a one-line description trimmed the same way. New `ui/widgets::slider` (thin accent track, round thumb, value beside it, arrow/Page/Home/End keys, with a test) replaces egui's `Slider` in Settings, at the owner's request; an attempt to wrap card text and move wide controls below the text was dropped (owner preferred the earlier layout). Accent color and Folder color are picked from colour circles (`color_choice`) instead of drop-downs, each circle in the colour it gives with the current scheme. Labels cut short with egui's `truncate()` no longer show egui's small tooltip on top of the app's own (`show_tooltip_when_elided(false)`), so each shows one tooltip. Verified in the VM. "Restore previous tabs" (Settings › Startup, on by default, shipped in 0.1.2) was checked: turned off, a restart opened one tab at the startup folder.
- Checks: clippy `-D warnings`; tests (app 852, new `a_second_window_has_its_own_tabs_and_shares_recent_folders` and `a_drop_uses_the_keys_shown_while_hovering_even_if_released_just_before`); ui-smoke wgpu and glow 24/24 with the new `window` scene (Ctrl+N).

**"New window" setting decided by the open window (2026-12-28):**
- The owner set Settings › Startup › "Opening Lucis Rover again" to New window and the next launches still opened tabs (log: "Handed the launch to the open window" at 16:42:24 and 16:42:34). Cause: the launching copy read the choice from `settings.json`, and the open window writes settings only while it repaints. A change made just before switching to the Start menu could stay unsaved, so the launch still read New tab.
- Now every launch asks the open window, which answers from its live setting: 1 = took it (new tab), 2 = open your own window. A failed hand-over still tries to become the main window, as before. The test covers the new answer, and a declined launch is never delivered.
- The VM ran a debug build, which shows a console window (the app hides it only in release builds, `main.rs:1`) and is 1.1 GB against 38 MB for release, which made starts slow there. The OpenGL → DirectX 12 restart in the VM costs about 0.15 s per start; not changed.
- Checks: clippy `-D warnings`; tests (app 850); ui-smoke wgpu 23/23 and glow 23/23.

**WinGet prepared; SignPath dropped (2026-12-28):** *(superseded 2026-12-29: WinGet publishing dropped, files deleted.)*
- Owner decision: no code signing for now; SignPath is dropped. Releases stay unsigned, and WinGet becomes the recommended install once published. The owner submits the first version later.
- `packaging/winget/` holds manifest templates (schema 1.9, `SaifulIslamSakib.LucisRover`, Inno Setup, per-user, Apps & features product code `{6F1C2B9E-…}_is1`). `scripts/winget-manifest.ps1 -Version x.y.z` fills them from a published release's `SHA256SUMS.txt` into `dist\winget\<version>` and runs `winget validate`; checked against v0.1.2 ("Manifest validation succeeded"). Nothing was submitted.
- `docs/WINGET.md` has the first-submission and later-version steps. `CODE_SIGNING.md`, the README, `website/code-signing.html`, `website/download.html` and the footer links no longer mention SignPath; the README and download page say WinGet is coming and explain the SmartScreen prompt.
- Not checked: that a WinGet install shows no SmartScreen prompt (needs the published package; step 3 of `docs/WINGET.md`). *(superseded 2026-12-29: it does show the prompt, see the v0.2.0 entry.)*
- "Restore previous tabs" (Settings › Startup, on by default) already controls whether tabs come back; no change.

**Configuration recovery no longer traps the window (2026-12-28):**
- The owner couldn't close the Configuration recovery dialog or the app while `session.json` had been changed by another window. The dialog had no close button, and closing waited for a save that can't succeed without Review recovery.
- The dialog now has a close button; it stays hidden until the problem changes, and comes back when closing pauses on it.
- The close screen offers **Close without saving** when only files the window saves on its own schedule failed (settings, session, bookmarks, tags, workspaces, saved searches and search folders). It drops this window's unsaved changes to them and leaves the files on disk exactly as they are. Undo history, unfinished transfers, Linux mounts and cloud connections never qualify, so they still can't be lost this way.
- Tests: `closing_without_saving_leaves_a_newer_file_alone_and_stops_writing` (store) and `closing_without_saving_is_offered_only_for_files_saved_on_schedule` (owners).
- Live in `LucisTest`: changed `session.json` behind the window, the dialog appeared and closed with its button, Alt+F4 offered Close without saving, the app exited, the changed file was untouched, and the next start was clean.

**Single instance hand-over race; the app is called Lucis Rover (2026-12-28):**
- The owner saw two windows and Configuration recovery for `session.json` in `LucisTest`. The log showed a launch failing with "No process is on the other end of the pipe (os error 233)" twice, then opening its own window. Cause: the window wrote its one-byte answer and disconnected at once, and disconnecting discards unread data, so a launch that hadn't read the answer yet saw a failure (the window had taken the folder). The window now waits for the launch to hang up (within the 2-second limit) before disconnecting. A test with a client that reads the answer 300 ms late fails without the fix.
- The two windows then both wrote `session.json`, which is what Configuration recovery reported; with one copy that can't happen.
- The app's name is **Lucis Rover** (owner): window titles, the launcher's messages, the installer's Start menu and desktop shortcuts and the Apps & features entry. Setup removes shortcuts named "Lucis Rover File Manager" and stops reusing that Start menu group; the launcher renames an Apps & features entry that still shows the old name on the next in-app update.
- Checks: fmt, clippy `-D warnings`; tests; ui-smoke; perf gate.

**Single instance, part 1 (2026-12-28):**
The owner wants both one window (later launches open a tab) and several windows in one process, switchable in Settings. Part 1 makes one copy per user and session and adds the switch; several windows inside one copy is part 2.
- Opening Lucis Rover again hands its folder (or nothing) to the running window over a local pipe; the window opens it in a new tab, un-minimizes and comes forward (the new launch allows that with `AllowSetForegroundWindow`). The pipe reuses `lucis-rover-platform::pipe::Server` (first-instance, local only, cancellable), now with `disconnect` so one server serves launch after launch.
- The pipe name holds the app version, session, user SID and elevation: an updated version opens its own window instead of joining the old one (the launcher would take that quick exit for a failed start), and normal and administrator windows never meet.
- `--new-window` (Open in new window, restart, the DirectX fallback restart) always opens a separate window. Settings › Startup › **Opening Lucis Rover again**: New tab (default) / New window (today's behaviour). Smoke scene `reopen` shows the row.
- The window stops taking launches once closing is certain, so a launch during the close screen opens its own window; cancelling the close takes them again.
- Checks: fmt, clippy `-D warnings`; tests (a pipe round trip with a malformed client, lossless non-Unicode paths, older settings default to a tab); ui-smoke wgpu and glow; perf gate.
- Live in `LucisTest` (debug build, launches from a second scheduled task in the same session): a launch with a folder added a `many` tab to the open window and exited, one process left; a launch without a folder added a tab at the start folder; with New window, a second window opened (two processes). The DirectX fallback restart ran through `--new-window` and the restarted copy took the pipe. Not tested live: bringing a minimized window back, an administrator window, an update arriving while a window is open.

**Tool window glass and Storage row actions (2026-12-28):**
From the owner's annotated screenshot of the Storage window (items 1 and 2; item 3, space for network and cloud drive letters, was declined).
- The tool window's content panel looked solid: it used `paint_glass_sheet`, the opaque backing meant for the Settings sheet. It now uses `glass_panel`, the same translucent panel as the main window's panes, and the content is clipped to the panel so nothing draws past its edge.
- Storage's partition, Linux mount, disk management, disc and drive-letter rows wrapped their text buttons (Open over Add mount point…), which widened the table past the panel. Their actions are now icon-only buttons on one line (`row_action` in `features/storage/view.rs`), named and explained by their tooltips; a disabled mount action's tooltip says why. Header actions (Rescan, Health…, Eject disk, New partition…) keep their labels.
- Owner follow-up: partitions were hard to tell apart (every NTFS partition the same blue, every system partition the same grey), and the narrower actions column left the table short of the bar. Each partition now has its own colour from `ui/theme/segment.rs`, in the bar and its table swatch (free space stays grey); a test checks neighbours differ and white labels keep 4.5:1. The actions column takes the rest of the row, so the table is as wide as the bar. The actions column has an "Actions" header like the others.
- Checks: fmt, clippy `-D warnings`; tests; ui-smoke 1024x760 wgpu and glow; perf gate.
- Live in `LucisTest` (debug build): Storage at the owner's saved 820 px width showed the translucent panel and the C: row's Open and Add mount point as icons on one line, inside the panel; then the four partitions in four colours and the table as wide as the bar. Linux mount and disk management rows weren't shown live (no Linux partition; Disk management off).

**Tool windows in the app's look, placements kept (2026-12-28):**
The owner found the separate windows' native title bars out of keeping with the app.
- `ui/widgets/windows.rs` `tool_window`: the native frame is off; the window draws the app's title bar (app icon, title, drag to move, double-click to maximize, the main window's minimize/maximize/close from `chrome::caption_buttons`) and resizes from its edges (`chrome::edge_resize`). In the glass look the title bar sits on the wallpaper and the content on a glass sheet (`paint_glass_sheet`), as in the main window; the classic look keeps a solid fill. Rounded corners and the drop shadow come from `lucis_rover_platform::appearance::style_window_titled`, which finds this thread's window by its title.
- Placements (outer position, inner size) are remembered per window and saved in `session.json` (`tool_windows`); a saved place is used only if `appearance::on_a_monitor` finds it on a connected monitor, else the window opens centred over the app. Older session files load without it (test `tool_window_places_round_trip_and_older_files_load`).
- Checks: fmt, clippy `-D warnings`; `cargo test --workspace --locked --no-fail-fast` all passed; ui-smoke 1024x760 wgpu and glow; perf gate within budget.
- Live in `LucisTest` (debug build): Storage opened with the app's title bar, the wallpaper behind it and a glass sheet under its content; its place was written to `session.json` (268, 178, 820×560); after moving that entry to (900, 420) and restarting, Storage reopened there. Dragging and edge-resizing by mouse, minimize/maximize, other tool windows, and the rounded corners (the VM's display draws square corners for the main window too) weren't checked live.

**Icons on every button (2026-12-28):**
The owner asked for more icons than text on buttons (clear, start, stop, close…).
- `ui/widgets/buttons.rs` `icon_text(glyph, label)`: an ordinary egui `Button` with a painted Fluent glyph before the label (as context menus' `mi` does), so `.small()`, `.fill()`, `.shortcut_text()` and `add_enabled` keep working and UI Automation names it by the label alone; the label never wraps. New glyphs: Save, Stop, Clear, Previous, Next, Zoom in, Folder open, Unlock, Lock, Connect, Power, Resize, Remove.
- About 160 text buttons across 40 files now use it, each label mapped to one glyph (Cancel/Close → ✕, Retry/Rescan/Rebuild → refresh, Clear… → clear, Open/Show folder → open, Stop, Start/Resume/Keep running → play, Save, Discard/Forget → delete, and so on); `ghost_button`s that had no icon got one. Icon-only with tooltips: the transfer bar's Pause/Resume and queue order (▲/▼ were Unicode text), the table preview's First/Previous/Next/Last page, and Keyboard shortcuts' add (+). "⏏ Eject", "▶ Run queue" and "⏸ Hold queue" lost their Unicode symbols for glyphs. The "More" menu's folded commands now carry menu icons.
- Checks: fmt, clippy `-D warnings`; `cargo test --workspace --locked --no-fail-fast` all passed (one run hung in the launcher's `rollback` test binary for 20 minutes; it passed alone in 3 s and on the rerun, so it looks intermittent); ui-smoke 1024x760 wgpu and glow; perf gate within budget.
- Live in `LucisTest` (debug build): Storage showed Rescan, Health…, Open, Add mount point… and Open target with icons on one line; Settings › Search showed Rebuild with its icon, and UI Automation named it "Rebuild" (no glyph code point in any of 75 button names). Other dialogs were only compiled and linted.

**List crash, refresh jitter, Activity without indexing (2026-12-28):**
From the owner's report of a crash in `LucisTest` and a jittering list while copying.
- Crash (`crash-20261228-025952.txt`, debug build): `index out of bounds: the len is 256 but the index is 2824` in `Pane::cursor_pos` (`pane.rs:554`). While a folder streams in, a re-selected item gets the cursor as its batch arrives, but the position map is rebuilt only every 150 ms, so the cursor pointed past it. `cursor_pos` and the Shift+click anchor now treat an index past the map as "not shown yet". Test: `cursor_on_an_entry_newer_than_the_view_is_not_a_crash`.
- Jitter: every folder change (at most every 400 ms during a copy) re-listed the folder in place: the state went to Loading (tab spinner, "Loading… n" in the status bar), the list emptied on the first batch and refilled in 150 ms steps, so rows flickered. A refresh of the shown folder now collects the new listing aside (`staged`) and swaps it in when complete; state, selection and scroll stay as they were, and `Pane::is_listing` covers both kinds of listing. Navigating to a folder still shows Loading. Test: `refresh_keeps_the_shown_list_until_the_new_one_is_complete`; test helpers that waited for Loading now wait for `is_listing`.
- Activity no longer lists search indexing (owner): `WorkStatus::activity_labels` leaves out the Background kind; the close prompt still names it.
- Checks: fmt, clippy `-D warnings`; `cargo test --workspace --locked` all passed; ui-smoke 1024x760 wgpu and glow; perf gate within budget.
- Live in `LucisTest` (debug build), 20,000 × 4 KB copy into the open folder: the tab kept its folder icon, the status bar showed "Listed in … ms" and the count rose without the rows blanking; the transfer bar and Activity row matched. No new crash report.

**Activity back as a panel (2026-12-28):**
The owner found the separate Activity window out of keeping with the app's look and asked for the earlier panel, adjusted so no scrollbar appears for overflow. Activity is again the in-app panel under its toolbar button; its list now uses the room below the button down to the window's bottom (it was capped at 420 px), and each transfer's title wraps on its own line with its status and Pause/Cancel below, so nothing clips. The other tool windows stay separate windows.
- Checks: fmt, clippy `-D warnings`; tests; ui-smoke `activity` scene shows the panel again.
- Live in `LucisTest` (debug build): the panel showed "Indexing file contents" with progress and the wrapped "Copied 6 items to dst" row, with no scrollbar. A running transfer row wasn't seen live: the 24 GB same-disk copy finished in seconds.

**Design system documented (2026-12-28):**
The owner asked for a design system that future UI work follows. The app already had one in code, so this writes it down and guards it instead of adding a second.
- `docs/DESIGN_SYSTEM.md`: which colours, text sizes, spacing, widgets and window kinds to use, and a checklist. `CLAUDE.md` and `CONTRIBUTING.md` require reading it before UI work.
- `ui/theme/space.rs`: spacing scale 4/6/8/12/16. The workspace dialog and Checksums use it with unchanged values; other views move over when they are next changed.
- `ui/design_rules.rs`: a test that fails when hard-coded colours or font sizes in `app/`, `features/` or `views/` change from the per-file baseline (28 files).
- Checks: fmt, clippy `-D warnings` clean; `cargo test --workspace --locked` all passed (app 844). ui-smoke and the perf gate were not run locally (no visual change intended); CI runs them on the PR.
- Not done: a shared button for destructive actions, and restyling older views.

**Tool windows as real OS windows, icon pass (2026-12-28):**
Step 3 of the owner's observations of 2026-12-27 (Activity was an in-app panel fixed under its button, with a scrollbar and clipped text, covering controls).
- `ui/widgets/windows.rs` `tool_window`: an egui immediate viewport with a native title bar in the app's light or dark theme, opened centred over the app (Activity under its button) and kept in place while the app runs; Escape (when not typing) or the close button closes it. egui shows it inside the main window where a backend can't open a second one (tests).
- Converted: Activity, Storage, Drive health, Properties, Quick Look, Archive browser, Checksums, Compare files, Disk usage. Settings (its own glass sheet), confirmations and small dialogs stay in the main window. Converted windows no longer block the main window's keyboard (`app/overlays.rs`), their main-window Escape handlers are gone, and Compare files reads F7/F8/Ctrl+S/Ctrl+Z from its own window.
- Icons: every icon-only button already had a tooltip (egui's 0.5 s delay, shown while the pointer is still), which UI Automation reports as its name. Text labels with Unicode symbols ("⟳ Rescan", "⟳ Refresh", "✕") now use the app's glyphs; the Undo notice's close button gained a "Dismiss" tooltip. Text buttons stay text.
- Checks: fmt, clippy `-D warnings` clean; `cargo test --workspace --locked` all passed (app 842); ui-smoke 1024x760 on wgpu and glow; perf gate within budget. The smoke screenshots capture the main window only, so the `activity` scene doesn't show the Activity window itself.
- Live in `LucisTest` (debug build): Activity opened as its own window under the button with a dark title bar and closed with Escape; Storage opened centred as its own window and closed with Escape; Properties opened as "Apps — Properties" and closed with Escape; the app kept responding. Drive health, Quick Look, Archive browser, Checksums, Compare files and Disk usage were only unit-tested and linted; moving windows to a second monitor wasn't tried (the VM has one).

**Reliability: undo limits, cloud drives stay connected, log files (2026-12-28):**
From the owner's observations of 2026-12-27; one PR (`feature/reliability-and-windows`), one commit per step.
- Undo history limits (`ops/journal.rs` `Limits`): Settings › Behavior › Undo history sets operations (10–1000, default 200), size (1–48 MB, default 32) and age (days, default 30, 0 = never). Lowering a limit trims and saves at once; the newest entry is always kept.
- Cloud drives stay connected after closing (owner decision; setting "Keep cloud drives connected after closing", on by default). Closing releases each started rclone from the app's kill-on-close job (`Job::release`, `RunningProcess::release`) and keeps `{pid, created, port, rc password, root}` in Credential Manager (`LucisRover/cloud-drive/<id>`); the next start takes the same process back by PID and creation time, and the record is deleted when it ends. Disconnect no longer hangs: a stop that has waited 15 s offers **Force disconnect** (context menu and close prompt), and the uninstaller runs `LucisRover.exe --disconnect-cloud-drives` (via the launcher) to stop drives left running.
- Log files (`lucis-rover-services` `logging`): `%LOCALAPPDATA%\LucisRover\logs\LucisRover_<date>.log`, `_002` and up at 10 MB, earlier months zipped to `logs\archive\LucisRover_<YYYY-MM>.zip` (originals deleted after read-back), archives older than the setting (default 12 months) deleted, 500 MB cap. Levels LogAlways, Critical, Error, Warning, Information (default), Verbose; paths become `<path>` below Verbose. The helper and launcher log there too (`launcher.log` beside the launcher is gone). In portable mode the app logs beside the exe while the helper and launcher still use `%LOCALAPPDATA%`.
- Checks: `cargo fmt`, clippy `-D warnings` clean; `cargo test --workspace --locked` all passed (app 842); ui-smoke 1024x760 on wgpu and glow; perf gate within budget. The installer change (`StopCloudDrives`) was not compiled locally (no Inno Setup); CI builds it.
- Live in `LucisTest` (release build, OneDrive on Z:): closing with the drive On asked nothing, the app exited and rclone kept running; Z: listed from the desktop with the app closed; reopening took back the same rclone (same PID) and showed On; `LucisRover.exe --disconnect-cloud-drives` (launcher) stopped it in 3 s and removed the saved record; with the setting off, closing asked as before and "Disconnect drives anyway" stopped a taken-back drive and exited, also with Z: open in a pane (the app's own listing doesn't block unmount). Force disconnect after 15 s was unit-tested only (no drive that refuses to stop was available).

**UI refresh: contrast, message bars, progress and Activity (2026-12-27):**
Step 6 of the plan, built from the design canvas the owner approved, including its Themes board.
- `ui/theme/contrast.rs`: after a theme is built, secondary and faint text, accent, danger, warning, success, compressed and encrypted colours move only as far as needed to reach 4.5:1, and a new `stroke` token (field, button and progress-track edges) reaches 3:1, against the window, panel and chrome colours plus, with Liquid glass, the glass and popup fills over a 5×5 sample of the wallpaper, or with a backdrop or reduced opacity, those fills over Windows' material colour or white and black. A test walks every palette × light/dark × accent set × backdrop × glass level × wallpaper. `on_accent` now picks whichever of near-black or white reads better.
- Message bars (`ui/widgets/errors.rs`) replace the 44 `error_text` calls and `inline_error`: a severity icon, bold lead, the rest of the summary, actions, and a Details button for raw output. High contrast gets a 2 px border instead of a tint.
- Progress (`ui/widgets/progress.rs`): a 4 px bar (6 px in High contrast); unknown totals slide a segment after 0.5 s; a small ring replaces egui's spinner in tight rows and buttons; both hold still when Windows' Animation effects is off (`system_info::animations_enabled`, read once per run). Panels for folder loading, This PC, network shares, compare, disk usage, duplicates, checksums, file diff and transfers use the bar.
- Activity (`features/activity/`): a toolbar button with a count and a solid panel listing all running work from the `app/work.rs` registry (now labelled, plus checksum, disk-usage, duplicate and compare scans as observation-only entries), transfers with progress, Pause and Cancel, and user-started work that ended. The close prompt lists what is running and adds **Close when done**.
- Also in this step: a folder that takes more than half a second to list shows grey placeholder rows under "Loading this folder…" (`placeholder_rows`); a finished transfer adds its own row to Activity (done, warnings or skipped, cancelled, or failed, with the matching icon); a failed transfer cancels **Close when done** and brings the window back; the startup update housekeeping and background update checks are no longer listed (`Updater::user_busy`, a separate unlabelled `app_upkeep` registry entry keeps their close behaviour); the transfer panel's symbol buttons (✕ ▶ ⏸ ▲ ▼) now have accessible names.
- Undo history fix (separate commit): the journal grew by about 16 MB per 30,000-file copy, and past the 64 MiB `journal.json` limit the save failed, Configuration recovery opened and the app couldn't close normally. `Journal::record` now also drops the oldest entries until the indented JSON fits 32 MB; a single operation too large for that is kept as a row that can't be undone. Unit-tested.
- Checks: `cargo fmt`, clippy `-D warnings` clean; `cargo test --workspace --locked` 1,425 passed; ui-smoke 1024x760 on wgpu and glow (new `activity` scene); perf gate within budget.
- Live in `LucisTest` (release build): idle Activity reads "nothing running"; a 30,000-file copy and a 24 GB copy (six 4 GB files) showed their Activity rows with progress, Pause and Cancel; **Pause** from Activity held the copy (no bytes written in 5 s), **Resume** continued it, **Cancel** stopped it, removed the partial file and left a "Cancelled — 0 done" warning row; a finished copy left "Copied 6 items to dst" with matching SHA-256; **Close when done** minimized the window, and when the copy finished the window came back with only the cloud-drive question, after which **Disconnect drives anyway and close** exited the app and rclone. Content indexing showed as a sliding bar. A Hyper-V IOPS cap to slow copies starved the guest, so pausing was used instead.

**Cloud drives as folders (2026-12-27):**

- Each connection now has **Show it as: A folder / A drive letter**. New connections default to a
  folder at `%USERPROFILE%\Cloud drives\<name>` (owner decision: the user chooses, folder by
  default); connections saved before keep their drive letter (`Conn::folder` is `None`).
- `mounts/backend.rs` mounts at a `Target`: a letter keeps `--network-mode --volname`; a folder
  drops both, because network mode needs a drive letter. The folder's parent is created; an
  empty leftover folder is removed for rclone; a folder with files is refused, never hidden.
- `Status::On` carries the mount root (`Z:\` or the folder), so Open, the sidebar badge, the
  "current location" highlight and the status line work for both.
- New smoke scene `cloud` (Add cloud connection → SFTP form with the new rows).
- Checks: fmt, clippy, 1,416 tests, ui-smoke 21/21 on wgpu and glow.
- Live in the VM (release build): the existing OneDrive connection loaded unchanged and mounted
  as Z:; switched to a folder (by editing the saved connection with the app closed), it mounted
  as a junction at `Cloud drives\OneDrive` with no Z: and no network mode, the sidebar opened
  it, its 12 top-level items listed, and the parent's folder size stayed 0 B (the size walker
  skips junctions, so the cloud isn't crawled). Disconnect removed the mount folder. Restored to
  Z: afterwards.
- Not tested live: choosing Folder through the Edit dialog itself (UIA couldn't reach the
  sidebar entry; the dialog was checked in the smoke scene), and other programs' handling of a
  folder mount.

**Columns and terminal (2026-12-27):** step 3 of the approved plan.
- Details view: `Settings::detail_columns` (an ordered list with widths; `None` keeps the old
  three sized by `columns`). Header right-click → Choose columns, Move left/right, Hide,
  Reset columns. New columns: Date created, Date accessed, Attributes, Extension, Owner,
  Dimensions, Length and Folder (search results). Without Folder chosen, search results still
  show the folder in the Type column. Slow values come from `services/column_facts.rs`: batches
  of 48 visible rows on an owned task, re-read when the listing's modified time changes, capped
  at 20,000 entries. Narrow panes drop columns from the right but keep the last one.
  New columns don't sort (core `SortKey` unchanged).
- CSV/TSV Quick Look: the grid is now a virtual table with a sticky header, drag-to-resize
  edges, double-click to fit, **First row is header**, and Copy cell/Copy row. Widths and the
  header choice are kept in `Settings::table_layouts` for the 30 most recent files.
- Terminal: exit code 0 closes the panel; another code keeps it open with "ended with an error".
  The 16 ANSI colours (Campbell, a dark scheme) are moved toward black or white until they reach
  4.5:1 against the panel (`theme::colors::legible_on`), which fixes white text in light mode.
- New smoke scene `columns`.
- Checks: fmt, clippy, 1,415 tests, ui-smoke 20/20 on wgpu and glow (new `columns` scene; the
  table scenes showed a line break inside a cell as a box, now a space with a tooltip).
- Live in the VM (release build, unsigned test installer): in light mode White/Yellow/Gray/Cyan/
  Green `Write-Host` text was readable; `exit` closed the panel, `exit 3` kept it with the error
  line; Choose columns added Owner (BUILTIN\Administrators), Dimensions (3840 x 2400 on the
  wallpapers), Length (00:00:05 on a .wav) and Date created (dropped for width, as designed);
  Move left reordered; the CSV table used row 1 as names, double-click fitted a long column (to
  the 400 px cap) and both choices were in `settings.json` after closing.
- Known limits: a right-click on a header's resize edge doesn't open the menu; double-click
  fit stops at 400 px.

**Findings from the hang tests (2026-12-27):** four problems seen in the VM during the PR #31
tests.
- Closing: when a cloud drive refused to disconnect, `cloud_tick` called `cancel_quit()`, which
  hid the close screen; the reason was only a 6-second notice. The screen now stays up, names the
  drive's error (`Mounts::disconnect_problem`) and offers **Disconnect drives anyway**.
- WSL drops mounts when it stops (seen after an idle shutdown). After each Storage scan the app
  runs the existing read-only Check on each remembered mount, one at a time and without a notice
  when the mount is still there; a lost one is forgotten with "no longer mounted in WSL; WSL may
  have stopped". The check starts WSL if it is stopped.
- Hyper-V virtual disks answer the optional seek-penalty probe with `ERROR_GEN_FAILURE`, which
  marked the inventory incomplete. That code now means "media type unknown" for this probe only.
- Uninstall also removes `trust.json`, `update-artifacts.json` and the whole `app` folder (older
  versions and their rollback settings snapshots). `%APPDATA%\LucisRover` is still untouched.
- Not changed: the updater pauses closing the same silent way when an update download fails.
- Live in the VM (this branch's release build from an unsigned test installer): with OneDrive
  connected, the close screen stayed up with the drive's reason and **Disconnect drives anyway**
  closed cleanly; a hot-added Hyper-V disk showed no "inventory incomplete" warning; mount, then
  `wsl --shutdown`, then **Rescan** showed the "no longer mounted" notice and Mount buttons came
  back; silent uninstall left only `tools\rclone*` and all 18 settings files; the address-bar
  star stayed clear of the shortened folder name at 700 and 640 px (no change needed). The
  message without the duplicated "Still connected" prefix was not rebuilt into the VM.
- Seen, not fixed: the Storage window is wider than a 640–700 px main window and is cut off
  (part of the planned dialog/redesign work).

**CI on Node 24 (2026-12-27):** GitHub warned that `actions/checkout@v4` and
`actions/upload-artifact@v4` target the deprecated Node.js 20. Every workflow now uses v7 of
both (Node 24). No workflow uses `pull_request_target` or `workflow_run`, which checkout v7
restricts. The tag and branch pushes in `after-merge.yml`, `release.yml` and `start-release.yml`
rely on checkout's saved credentials (kept in a separate file since v6) and are only exercised
by the next release.

**Hangs and dead ends (2026-12-27):** an audit for freezes and states with no way out, checked
against the code. Fixed:

- Basket: the sidebar no longer checks each item on disk every frame (an item on an offline share
  or a stopped WSL froze the app repeatedly, also at every launch). A background check refreshes
  when the basket changes and when the window regains focus (no timer, so an idle app never
  wakes WSL or a sleeping disk); Copy/Move here no longer checks the disk first and leaves
  missing items to the transfer, which reports them.
- Bookmark popup: File/Folder is worked out once when it opens, not every frame.
- Checksum lists: entries are checked by the hashing task, not on the UI thread when the list opens.
- WSL mount, unmount and folder steps (app side and the elevated helper) now stop after the existing
  5-minute edit limit, reported as unconfirmed, so a hung WSL no longer blocks Storage and closing
  forever. Disk formatting and partitioning keep no limit on purpose.
- Unreadable `cloud.json` with no recovery copy: the sidebar adds Show settings folder and Start
  over…, which archives the unreadable bytes (never overwritten) and saves an empty list. A file
  too large to read, or a folder in its place, can't be archived that way; the message then says
  to move it from the settings folder and Retry.
- Uninstall also removes `versions.json.recovery.json`, which otherwise blocked a reinstall.
- Settings: leaving the Keyboard page ends a shortcut recording.

Deferred, with reasons: one-off disk checks on click (open bookmark, Make link, Diff, Disk usage
and others) freeze once per click on an offline share, not repeatedly; component installs
(`winget`, `rclone selfupdate`) still wait for their whole process tree, because a limit or not
waiting could cut an installer off partway; no "Close anyway" for a stuck storage request yet,
since exiting would also end processes the app owns. The launcher still stops (with a message)
at a version an interrupted cleanup left retired: skipping it was tried and reverted, because the
update code requires a busy version to be an explicit startup failure, and cleanup and Settings ›
Updates would still treat the skipped version as the one that starts.

**Cloud errors in plain language (2026-12-27):** the owner's OneDrive sign-in worked, but rclone's
`config create` then failed with Microsoft's `invalidRequest: "ObjectHandle is Invalid"`. A probe
of rclone's own setup in the VM showed why: the account lists six drives, the first a hidden
system drive (`ODCMetadataArchive`), and the app always took rclone's default, the first. It now
picks the drive named OneDrive (`protocol.rs`). rclone had already saved the entry, so the app
paused cloud again, and the
sidebar showed raw rclone text and internal wording ("requires reconciliation", "receipt",
"accepted snapshot") with the only way out in a hidden dialog. Owner: "the UI is also really bad
for human". Changes:

- When rclone's own `config create` fails for a new connection, the entry it saved under the fresh
  ID is deleted and the change settles as unchanged ("Adding the connection didn't work, and
  nothing was kept"). A create that finished but reads back differently, and any edit, are never
  deleted. Other remotes may change meanwhile (token refresh); only the delete is checked.
- `features/cloud/advice.rs`: known errors (Microsoft refusing the drive, denied
  consent, expired sign-in, cancel, rate limits, no network) get a plain first line with the next
  step; the raw text moves under Details. Added only when the change left nothing behind, so a
  saved or unresolved change is never told to "try again"; drive notices are left as they are.
- The cloud dialog's error stacks its Details under the message (they were squeezed into a
  narrow column beside it).
- Rewrote the sidebar notice, its buttons (Check again, Use the known result, Sort out this
  change…), the review dialog ("Sort out cloud settings", "Remove these connections from Lucis
  Rover") and the result messages in plain words.
- `primary_button` and `ghost_button` now give screen readers and UI Automation their names (the
  review dialog's main button was invisible to them).

- Sidebar cloud notices are one line each, with the full text on hover; the disconnect and
  closing messages for writable drives no longer talk about an "open-writer barrier".

**Verified live (VM `LucisTest`, owner's personal OneDrive, 2026-12-27):** the connection now
picks the OneDrive drive and mounts as Z:; a 256 KB file copied up and back matched its hash;
Disconnect on the read-write drive offered Disconnect anyway, which stopped rclone. The test
folder was deleted afterwards. The review dialog's buttons are found by name through UI
Automation. Goal 05's cloud-account check is done. Not live-checked: the one-line sidebar and
the new disconnect wording (unit-tested; the VM ran the build before them).

Reviewed twice by an independent code review before committing; it found six problems (a
contradictory retry message, a checkbox that hid that it removes the connection, cleanup also
deleting a create that only read back differently, advice on saved changes, cleanup blocked by
another drive's token refresh, a network hint hiding an upload warning), all fixed with tests.

**Cloud sign-in cancel and other dead ends fixed (2026-12-26):** the owner cancelled the
browser sign-in during the live cloud test, and cloud stayed paused with "A cloud configuration
request requires reconciliation": the cancelled `rclone authorize` returned before reporting the
backend unchanged, so the request was recorded as unconfirmed, and the only exit (Review retained
snapshots → remove unresolved shortcuts) was hard to find. A read-only audit for similar dead
ends then found three more, now fixed:

- Cloud: every read-only step before rclone's `config create`/`update`/`delete` (configuration
  and option reads, starting rclone, browser sign-in, password obscuring) now reports the
  backend unchanged when it fails or is cancelled, so the request clears and can be retried. A
  remote that "no longer matches" still stays unresolved on purpose. Recheck backend clears an
  already stuck request to add a connection when rclone has no trace of it; edits and removals
  are never cleared that way. Live in `LucisTest`: the stuck request cleared with the fixed build.
- Writable cloud drives could never be disconnected (rclone has no open-writer barrier), which
  also blocked closing the app and editing connections. Disconnect still stops there, and the
  drive's menu and the close screen now offer **Disconnect anyway**, which still waits for
  uploads and keeps a cache with errors. A drive that never appeared (Cancel while connecting,
  the 45-second timeout) stops without asking.
- Linux mount records whose partition is gone, or whose check keeps failing because the
  distribution was removed, blocked eject and disk changes on that disk with no way to clear
  them. The Storage window lists such records and offers **Forget record**, which runs no Linux
  command and advises restarting Windows or `wsl --shutdown` first.

The audit found the general configuration stores, the operations journal and saved transfers,
updater restore, component installs and the close screen safe. Not fixed (lower risk): a
corrupt `cloud.json` with no recovery copy, a leftover launcher recovery file, and elevated
helper commands without a time limit. New unit tests for each fix; live checks of Disconnect
anyway and Forget record are still to come.

**Live checks of the crash dialog's Yes path and the DirectX restart (2026-12-26):**

- Crash dialog, on the host: with `LUCIS_ROVER_TEST_PANIC=1` and an isolated config folder,
  Yes opened File Explorer on `crash-reports` with the new report selected, and the app exited.
- DirectX restart, in `LucisTest`'s basic console session (VM Connect's enhanced session
  turned off, setup rebuilt from the merged code): forcing OpenGL with
  `LUCIS_ROVER_RENDERER=glow` showed "Lucis Rover couldn't open its window" instead of exiting
  silently (a forced renderer isn't retried); a normal start through the launcher opened the
  window, with `d3d12.dll` loaded and its parent process already gone, which only the
  restart with DirectX 12 can do in that session.

**VM checks: cold mount, write mode, silent uninstall, renderer fallback (2026-12-26):** in
`LucisTest` (the owner removed tester's password and allowed blank-password network sign-in in
the VM), with this branch's release build staged into a setup compiled there and a throwaway
1 GB VHDX (GPT, one ext4 partition with 600/640/755 sample files) attached as a second disk.

- Cold WSL mount (LIVE_TESTS 2.3): after a VM restart, with no distribution running, Storage →
  Disk 1 → Mount read-only started WSL and mounted `/mnt/lucis-rover/physicaldrive1-part1`
  read-only within about a minute of the UAC approval; files and modes were intact, writing
  failed with "Read-only file system", and `\\wsl.localhost` reached the files.
- Write mode: Mount read-write… showed "Write to a Linux partition?"; after confirming and UAC
  the mount was `rw`. A file written from Windows through `\\wsl.localhost` and one written in
  Linux both landed; Unmount detached the disk; on the host both files were on the disk and
  `e2fsck -fn` was clean.
- Silent uninstall: after an interactive setup that installed Everything (recorded) and the
  bundled rclone, `unins000.exe /VERYSILENT` exited 0 in 3 s with no dialogs, logged "Silent
  uninstall keeps the optional packages", and left Everything and `tools\rclone.exe` in place.
- Fixed: in a Hyper-V basic console session the automatic renderer chose OpenGL, which offers
  only 1.1 there, and the app exited with code 1 and no message (`egui_glow requires opengl
  2.0+`; v0.1.2 does the same). When `run_native` fails with OpenGL and the renderer wasn't
  forced by `LUCIS_ROVER_RENDERER`, the app now starts itself again with DirectX 12 (a window
  event loop can't be created twice in one process); any other failure shows an error dialog
  instead of exiting silently. DirectX 12 was confirmed to work in that session; the fallback
  itself wasn't exercised, because the session had become an enhanced one, where OpenGL works,
  by the time the fix was built. Unit test for the retry rule.
- Testing note: WSL commands run from a PowerShell Direct session land in a different Linux
  mount namespace from the desktop session's (systemd's). A probe from there after the
  read-only mount kept a private copy of it, which went stale ("shutdown") when the app
  unmounted and detached the disk. The app's own namespace was always right; probe mounts from
  the desktop session.

**Crash reports, Linux permissions between distributions, shorter log (2026-12-26):**

- Crash-report dialog (`crash.rs`): the panic hook records UI-thread panics in memory only (a
  panic that is caught and survived leaves nothing behind). `main` wraps `run_native` in
  `catch_unwind`; when a panic ends the window, the report (version, build, Windows version,
  message, location, backtrace) is saved as `crash-<time>.txt` in `crash-reports` under the
  local app data, the newest ten are kept, and an error dialog says where it is, that nothing
  was sent, and asks "Show the report in File Explorer?" (`win::ask_error`, a Yes/No message box
  in `lucis-rover-platform`). Worker panics are still caught by their tasks. Live on the host
  with `LUCIS_ROVER_TEST_PANIC=1` and an isolated `LUCIS_ROVER_CONFIG_DIR`: the window closed,
  the dialog named the saved report, the report held the expected fields, and No exited. The
  Yes path calls the existing `reveal_in_explorer` and wasn't clicked. Unit tests cover the
  report text, unique names and pruning. `PRIVACY.md` and the website's privacy page say where
  reports are kept and that they are never sent.
- Linux permissions: copies between two distributions now keep their sources' permissions (the
  modes are read in the source distribution with `find -printf`/`stat` as NUL-terminated
  records, then set with `chmod` in the destination one, as each one's default user, symbolic
  links skipped), and renamed copies ("x - Copy.sh", "dir - Copy (2)", "x (3).sh") are paired
  with the item they came from (`copy_origins`, matching `ops::names::unique_path`). Copies to
  or from Windows still get default permissions: Windows files have none to keep. Unit tests
  cover the pairing, the parsing and both command paths; the two new scripts ran in Ubuntu on
  temporary folders and set 600/750/755/700/640 as expected, skipping a symbolic link.
- `docs/PROGRESS.md` keeps the Working agreement, Status and How to resume; the 7,062 lines of
  older entries moved unchanged to `docs/archive/PROGRESS-to-2026-12-25.md`.
- A Narrator pass is not wanted (owner, 2026-12-26).

**Uninstall asks about optional packages (2026-12-26):** the owner's decision on the bundled
rclone kept after uninstall: ask. Setup records each WinGet package it installed and confirmed
(`optional-installs.ini` in the install folder, `[Installed by setup]`). An interactive uninstall
asks about the bundled `tools\rclone.exe` (default Yes) and about each recorded package that is
still present (default No, removed with `winget uninstall --exact --id <id> --source winget`),
then lists anything it could not remove. Packages that were already present are never offered;
a silent uninstall keeps everything. Live in `LucisTest`: setup over the existing install with
Everything ticked installed it and wrote `Everything=voidtools.Everything`; uninstall asked about
rclone, then Everything; answering Yes to both removed `tools\` and `Everything.exe` and left only
the update data (`trust.json`, config backups). The silent path was checked only by a static
assertion in `scripts/test-installer.ps1`.

**Fixes for the VM-test findings (2026-12-26):** after PR #24, the findings recorded below were
fixed; the bundled rclone kept after uninstall is handled by the entry above.

- Installer, checked live in `LucisTest` with a setup compiled there (Inno Setup 6 per-user,
  `/DAppVersion=0.1.2`, staged from the installed v0.1.2 files):
  - The Cloud task's status is short ("rclone detected, WinFsp detected"; "…; installs only what
    is missing" when something is missing), so its checkbox and caption stay in view.
  - A WinGet failure is shown in hex, and WinGet's offline codes (0x8A15000F source data missing,
    0x8A150045 source open failed, 0x8A150008 download failed, descriptions from
    `winget error`) and WinINet's 0x80072EE0–0x80072F8F range add "it could not reach its package
    source or download the installer; check the internet connection". Offline, Everything
    failed with 0x80072EE7 and the dialog showed that text.
  - `DirExistsWarning=no` with `ConfirmExistingDir`: the old install folder, holding only
    uninstall leftovers, went straight to the next page; `C:\LucisTest\fixture` still asked
    "already exists. Would you like to install to that folder anyway?". New static assertions in
    `scripts/test-installer.ps1` pass locally; the compile step needs Inno Setup, so CI runs it.
- Updates: curl exit codes 5, 6, 7 and 28 read "Couldn't reach the server. Check the internet
  connection." and other failures "The download failed (curl exit code N)", instead of "Update
  download failed" for every request (`curl_failure` in `services/update/delivery.rs`, unit test).
- Components: "Not checked yet. Press Recheck components." replaces "Not verified" before the
  first recheck.
- `NOTICE` points to Settings > About > Licenses & credits > Compiled Rust dependency notices.
- Top bar: at narrow widths the search box shrinks to 100 points and the content-search and
  palette buttons are left out (both keep their shortcuts and palette entries) before anything
  runs past the edge (`nav_widths` in `views/topbar.rs`, unit tests; captured at 640 and 1000
  points). New smoke scene `main-narrow` (640x400).
- Accessibility: hand-drawn buttons now report the Button role through `ButtonRole` and
  `icon_button`/`command_button` (caption buttons, New tab, Workspaces, Settings, the bookmark
  star, breadcrumbs, the address area, the search box's side button), and the search box and
  address field have names. UI Automation on the host: 106 buttons, every named Custom element
  gone; 12 unnamed Custom elements remain (layout regions).
- Found while testing: the VM reported a battery, and scheduled tasks default to not starting on
  battery and stopping when power changes, which stalled the test helpers until they allowed it.
- Checks: fmt, Clippy, 1,382 workspace tests, UI smoke (19 scenes) with wgpu and glow, perf gate.

**Remaining Goal 05 scenarios, live check 2.3, DPI and accessibility passes in the VM, and
fixes for the uninstall entry and two WSL gaps (2026-12-26):** in the Hyper-V VM `LucisTest`
(Windows 11 Pro 26300, WSL 3.0.5.0, Ubuntu 24.04 imported offline from the cloud-images rootfs
with a verified SHA-256), with the published v0.1.2 installer, a release build of the address-bar
fix and debug builds of this branch, through the scripted-input harness and UI Automation, with
the owner clicking each UAC prompt.

- **2.3 passed.** A 1 GB VHDX added to the VM as a SCSI disk, GPT with a Linux partition
  formatted ext4 inside WSL. **Mount read-only**: UAC, the helper ran `wsl --mount --bare`, the
  app mounted the exact partition with `ro,noload` (`findmnt`: `ro,norecovery`; `touch` failed
  with "Read-only file system"), a tab opened at `physicaldrive1-part1` and Quick Look read the
  test file. **Unmount** ran `umount`, then UAC, then the helper detached the disk; Windows
  showed it Online again. A cancelled Unmount UAC prompt was handled safely (state unknown, no
  retry). The disk was removed and deleted afterwards.
- Fixed (found in 2.3): the first mount failed with "Couldn't read WSL mount state: It took too
  long" when Ubuntu was stopped on a freshly booted VM, because the `uname -r` check that wakes
  WSL had the 30-second read limit. Mount changes now begin with a separate start step with a
  3-minute limit (`Bridge::start`, `START_TIMEOUT` in `services/wsl.rs`); the test bridge fails
  any test whose kernel check uses the ordinary read. A warm restart now took 8.4 s
  (`wsl --shutdown`) and 5.2 s (distro only). The full mount was not repeated on a cold VM.
- Fixed (found in 2.3): in the Storage dialog the partition buttons sat in one row, so
  **Unmount** of a mounted Linux partition was pushed past the right edge. The row now wraps
  (`partition_row` in `features/storage/view.rs`); checked live in the VM.
- Fixed: copies within one WSL distribution lost their Linux permissions (9P creates files with
  default modes). After a copy whose sources and top-level results are all in one
  distribution, the app copies each source's permission bits onto its copy inside Linux
  (`chmod --reference`, folders recursively, symbolic links skipped), as the distribution's
  default user, in chunks well under the command-line limit; a failure is a warning on the
  finished copy (`keep_linux_modes` in `features/jobs/controller.rs`, `linux_copy_pairs` and
  `copy_linux_modes` in `services/wsl.rs`). Renamed copies ("x - Copy") and copies between
  Windows and Linux are left as before. Live in the VM, the same copy of a 600 file, a 755
  script and a 700 folder holding a 640 file gave 644/644/755/644 with the release build and
  600/755/700/640 with this branch.
- Fixed: after an in-app update Windows' Apps & features entry kept the old version. After the
  startup health acknowledgement the app now sets `DisplayVersion` and, when it is still the
  name setup wrote, `DisplayName` of the per-user entry
  `{6F1C2B9E-3D4A-4C8E-9B7F-2A5D8E1C4B60}_is1`, but only when its `InstallLocation` resolves to
  the running install's folder (`lucis-rover-launcher/src/uninstall_entry.rs`, registry access
  in `lucis-rover-platform/src/uninstall_entry.rs`). It never creates an entry; per-machine
  entries (HKLM) need elevation and are left to setup. A failure is a notice. Live in the VM:
  after a silent per-user install of v0.1.2, the entry was set back to 0.1.1 and this branch's
  build put in `app\0.1.2`; one start changed it to 0.1.2. The same build started from another
  folder left the entry alone.
- **Offline install passed.** With the VM's network adapter disconnected, v0.1.2 setup with all
  three optional components ticked installed the app and the bundled rclone, started WinGet three
  times and listed each failure with exit code -1978335217 (0x8A15000F) and "No automatic retry
  was made". The app ran offline; Updates reported curl's "Could not resolve host"; Components
  showed "Not verified" until **Recheck components**, then rclone 1.76.1 managed by Lucis Rover
  and the others with Install buttons.
- **Already-equipped machine and accepted optional installs passed.** Settings › Components ›
  Install Git ran WinGet and installed Git 2.56.1 (the close guard showed "A component request is
  still running" meanwhile). Setup then greyed out the Git row ("Already detected; setup will
  leave it unchanged"); with Cloud ticked, WinGet installed WinFsp 2.2.26323. Uninstall removed
  the app and kept Git and WinFsp.
- **Settings › About passed:** version 0.1.2, build `45b054d7cd6d` (the `v0.1.2` tag's commit),
  x86_64, Windows 10.0.26300; installed components rclone 1.76.1 (bundled), WinFsp 2.2.26323.0,
  Git 2.56.1, WSL 3.0.5.0; the system-information preview appears before copying; the notices
  are present.
- **Recycle Bin passed:** Delete sent a file to the Bin (checked through `Shell.Application`);
  Ctrl+Z after an app restart restored it with its content and left the Bin empty;
  Shift+Delete asked for confirmation, Cancel kept the file and confirming removed it without
  using the Bin.
- **High-DPI pass:** Windows scaling set through `LogPixels` and a VM reboot at 125 %, 150 %
  and 200 %: the main window, Settings, Storage and the 640-pixel dual pane lay out correctly;
  at 200 % the Settings sidebar scrolls.
- **Accessibility pass:** UI Automation shows the AccessKit tree: window title, tabs, the
  Navigation tree with expand buttons, toolbar buttons named with their shortcuts, breadcrumbs,
  column headers and the Files list with named items. Keyboard only: Tab moves focus visibly,
  arrows and Enter open folders, Ctrl+L takes a typed path, Shift+F10 opens the context menu.
  Narrator was not run.
- Found, not fixed: the installer's Cloud task label is too long, so its checkbox scrolls out of
  view on the partly-equipped page; setup shows WinGet's raw exit code instead of "no internet";
  Updates says "Update download failed" for a failed release check; Components shows "Not
  verified" before the first recheck; a reinstall warns "Folder exists" because of files
  uninstall leaves; the bundled `tools\rclone.exe` (84 MB) and its licence stay after uninstall
  (`uninsneveruninstall`); `NOTICE` names "Third-party notices" but About calls the section
  "Compiled Rust dependency notices"; at the 640-pixel minimum width the search box is cut off
  at the right edge; most buttons have the UIA role Custom rather than Button and the search box
  has no accessible name; the VM's inventory warns "Disk 0 media type is unavailable
  (0x8007001F)".
- Goal 05 still needs cloud accounts. Checks: fmt, Clippy, the workspace tests, UI smoke with
  wgpu and glow, and the perf gate pass.

**Goal 05 install/update/uninstall in a VM, live check 1.9, and the address-bar star
(2026-12-26):** run in the Hyper-V VM `LucisTest` (clean Windows 11 Pro 26300, WinGet present,
no PowerShell 7 or Git) with the published v0.1.1 and v0.1.2 installers, whose SHA-256 matched
each release's `SHA256SUMS.txt`. Setup pages were driven through UI Automation, the app through
the scripted-input harness, with a screenshot and process log for each step.

- Clean per-user install of v0.1.1, every option unticked: setup preselects Everything, Git and
  rclone/WinFsp in v0.1.1 and v0.1.2 (the `.iss` on `dev` now leaves them unticked); all three
  and the desktop shortcut were unticked, and the Ready page listed no tasks. Result: launcher,
  `versions.json` and `app\0.1.1` (app, helper, LICENSE, NOTICE, THIRD-PARTY-NOTICES) under
  `%LOCALAPPDATA%\Programs\LucisRover`, a per-user uninstall entry and a Start-menu shortcut,
  no desktop shortcut. No `winget`, `msiexec` or download process started during setup, and
  Everything, Git, rclone and WinFsp stayed absent.
- Signed in-app update: v0.1.1 offered 0.1.2 by itself; **Install 0.1.2** read the release,
  `update.json` and signatures with `curl.exe` and downloaded the package (512 MiB limit), then
  staged `app\0.1.2` and set `versions.json` `current` to 0.1.2 ("Restart to start using it").
  The next start ran `app\0.1.2` ("You have the latest version"); 0.1.1 was kept. v0.1.1 starts
  `curl.exe` by bare name (pinned to System32 since #14).
- Repair/upgrade with the v0.1.2 setup: it kept the per-user mode, re-ticked the three optional
  components (unticked again), and only ran `LucisRover.exe --select-installed-version "0.1.2"`.
  The uninstall entry then read 0.1.2.
- Uninstall: removed the programs, both versions' binaries and notices, `versions.json`, the
  uninstall entry and Start-menu folder. Left, as `docs/UPDATES.md` allows: `trust.json`,
  `update-artifacts.json`, `.started-ok` markers and the 0.1.1 configuration backup. Other
  software (OneDrive, WSL, Edge, WebView2, Copilot) and the long-path setting were untouched.
- Found: after an in-app update the Windows uninstall entry keeps the old `DisplayVersion`
  (0.1.1 until setup ran again); nothing in the app writes it. Not fixed. *(superseded
  2026-12-26: fixed, see the entry above.)*
- Live check 1.9 passed: UAC, `reg.exe` started by the app, `LongPathsEnabled=1`, Settings shows
  "On in Windows".
- Drive-health follow-ups: on a cold boot of the VM the helper's health query took 6.7 s, then
  3–5 s, so the earlier 30-second timeout was the VM's first boot after setup, not a cold start;
  the limit stays. Opening Health without **Read more** started no helper and no UAC prompt in
  two minutes; the host's two helper launches from one Health click did not reproduce.
- Fixed: at narrow widths the address bar's current folder ran under the bookmark star, because
  the deepest breadcrumb was always kept even when wider than the box and the "…" marker was not
  counted. `fit_crumbs` in `views/topbar.rs` now measures with the drawn spacing and, when even
  the current folder does not fit, shows it alone, shortened, without the marker. Unit tests;
  captures at 700x500, 640x420 dual pane and 1200x760 were checked by eye.
- Not run yet: offline install, already-equipped machine, accepted optional installs, Settings
  › About against installed components, Recycle Bin, cloud accounts, 2.3. Goal 05 stays open.
  *(superseded 2026-12-26: all but cloud accounts passed, see the entry above.)*

**Live checklist sections 2 and 4, and two disk-management fixes (2026-12-26):** host UAC is set
to elevate without prompting, so the elevated steps ran in a Hyper-V VM (`LucisTest`: Windows 11
Pro 26300, unactivated, local account, Windows Update off) on a release build, through the same
scripted-input harness, with the owner clicking each UAC prompt in the VM window.

- Passed on `5692b70`: 2.1 (UAC, helper started, "No problems reported", wear 0%; NVMe log and
  temperature unsupported on a virtual disk), 2.2 (UAC declined: "Couldn't start the elevated
  storage helper: The operation was canceled by the user.", no helper), 4.1 (the Windows disk
  says "Windows runs from this disk, so it can't be changed here." and offers no actions).
- Failed on `5692b70`, fixed here: 4.2. A blank 1 GB VHDX, which `Get-Disk` calls RAW, showed as
  "MBR" with **New partition…** and no **Initialize disk…**: `IOCTL_DISK_GET_DRIVE_LAYOUT_EX`
  answers MBR, no entries, signature 0 for a blank disk. `layout()` in the platform `storage.rs`
  now reads that as RAW.
- Failed after that fix, fixed here: once initialized, the disk was treated as the Windows disk,
  because `is_windows_disk` counted the Microsoft reserved partition that Windows adds to every
  GPT disk. `marks_windows_disk` now leaves MSR out (EFI system, recovery, MBR 0x27/0xEF and the
  Windows volume still count); WSL mounting uses the same rule. The helper's own check (the
  disks under the Windows volume, `windows_system_disks`) was already right. Unit tests cover
  both fixes.
- Passed on the fixed build: 4.2 (GPT, 16 MB MSR plus free space), 4.3 (1,003 MB NTFS `LUCISTEST`,
  D:), 4.4 (reformatted `FORMATTED`; a marker file written and read back), 4.5 (shrunk to 512 MB,
  grown to 921 MB, marker kept each time), 4.6 (partition deleted, only MSR left), 4.7 (`erase`
  in lower case leaves the button disabled; UAC declined on Delete leaves the partition and file
  unchanged). Disk 0 kept its four partitions throughout. The VHD was detached and deleted.
- Seen once: the first 2.1 attempt in the fresh VM ended with "It took too long and was
  stopped." because the helper's 30-second limit on the `Get-StorageReliabilityCounter` PowerShell
  read ran out on a cold machine; the retry answered in 4 s. On the host, one Health click
  caused two silent elevations about 30 s apart, possibly the same limit. Not changed yet.
- Not run: 1.9 and 2.3 (needs WSL and an ext4 disk in the VM). Goal 05 is unchanged.

**Live checklist run and 640-pixel toolbar fix (2026-12-25):** `docs/LIVE_TESTS.md` was run on
`dev` at `5e499c8` (debug build), through the app's scripted-input harness (owned config and
fixtures, process log per step), not by hand:

- Passed: 1.1 (`C:\Program Files\PowerShell\7\pwsh.exe`), 1.2 (Windows PowerShell 5.1 from
  System32 with `pwsh` off `PATH`), 1.3 (`wt.exe -d <folder>`), 1.4 (`C:\WINDOWS\system32\wsl.exe
  --distribution Ubuntu --cd <folder>`), 1.5 (distros listed; no `wsl.exe` start involved),
  1.6 (LINUX section: kind, `rwxr-xr--` 0754, owner, inode, ext2/ext3; no `wsl.exe` start),
  1.7 (`C:\WINDOWS\explorer.exe ftp://127.0.0.1/`), 1.8 (`C:\WINDOWS\system32\control.exe
  /name Microsoft.NetworkAndSharingCenter /page Advanced`, which Windows 11 forwards to Settings
  › Advanced sharing settings), 3.2 (More lists the folded commands, enabled; no plugins
  installed, so plugin entries were not seen).
- Failed: 3.1 at the 640-pixel minimum window width: in dual pane, New folder drew over Sort in
  both panes. Fixed here with a last `Fit::FoldNew` step that moves New folder into More and
  draws no left pill; a unit test and the new `dual-narrow` smoke scene (640x400) cover it.
  Because the strip keeps 16 points between its halves, New folder now also folds at 700 pixels,
  where it previously sat about 5 points from Sort.
- 3.3: the View menu sets the setting, but the details pane needs a pane wider than 556 points
  (`pane_view.rs`), which is never the case while the Details button is hidden. Not a
  regression; the checklist now says so.
- Skipped: 1.9 (long paths already on; needs UAC). Not run: all of section 2 and section 4,
  which need UAC approval and an administrator shell. Goal 05 is unchanged.
- One first run of 1.1 logged four `pwsh` processes under one parent; the parent was not
  recorded as the app, and a rerun with the app's process id showed one shell. Not reproduced.

**Settings glass contrast (2026-12-25):** with Liquid Glass, the Settings sheet's fill was
92–95% opaque, so the file list behind it showed through as ghost text ("New folder", "Sort",
file names and dates) under the settings text, at every glass level. The sheet now paints its
own opaque backing: its glass fill over the wallpaper as the window shows it there
(`theme::paint_glass_sheet`), plus its border, so it keeps the wallpaper's colours without the
text behind it. Classic (non-glass) Settings are unchanged. Unit tests cover the compositing;
Settings captures in light and dark with Strong glass over the Sunset wallpaper, the default
dark look and classic light were compared before and after by eye (classic light: 0.05% of
panel pixels differ, from pointer hover). Other glass popups and dialogs keep their
translucent fill.

**Narrow pane toolbar and live checklist (2026-12-25):** pane toolbars no longer overlap in
narrow panes. `views/strip_fit.rs` measures the strip with the same widths the buttons use and
picks the first step that fits: all labels, short labels, icons only, no Details button (the
View menu still toggles it), Terminal and plugin buttons in More, then the edit commands in
More too. Unit tests cover the steps; the `main` and `dual` smoke scenes were checked by eye at
the default size and at 1024x760, and the website's `dual.jpg` was regenerated. The More menu
entries were not opened in a smoke scene. `docs/LIVE_TESTS.md` is the manual pre-release
checklist for the full-path launches (#17), the elevated helper, this toolbar and disk
management on a throwaway VHD; none of it has been run yet.
*(superseded 2026-12-25: sections 1 and 3 were run, see the entry above.)*

**Rust version pinned (2026-12-25):** `rust-toolchain.toml` pins Rust 1.101.0 (GNU host, clippy,
rustfmt, wasm32 target). CI's setup action sets the GNU default host and installs exactly that
file's toolchain instead of the latest stable, after Rust 1.101.0 failed every PR with a new
Clippy lint. Bump the version on purpose in its own PR.

**Documentation accuracy review (2026-12-25):** all documents were checked against the code
and local git history, and clear errors were fixed. Dated claims in this log that are no
longer true were kept and annotated with `*(superseded 2026-12-25: …)*` notes rather than
rewritten. The root `CLAUDE.md` was added as the onboarding file for Claude Code (`d3d041d`).

**Code follow-ups from the review (2026-12-25):** merged into `dev` as #13, #14, #15, #17 and #18.
Rust 1.101.0 (2026-12-22) added a Clippy lint that failed CI on every PR; #18 fixed the one
existing hit. #17 starts Windows' own programs (PowerShell, WSL, Explorer, Control Panel,
`reg.exe`) by full path, including in the elevated helper, and adds the rule to
`CONTRIBUTING.md`; 1,362 workspace tests passed and CI passed, but the terminal, WSL mounts and
helper drive health were not exercised live. Commits from here on use Gitmoji subjects, checked
by `.githooks/commit-msg`, and are proposed for approval first.
The original three branches: `feature/workflow-names` (`9db00a5`) names the tagging workflow
"After merge to master" in `release.yml` and the release PR body. `feature/pin-system-curl` (`fd6cca7`) makes the update
downloader run `%SystemRoot%\System32\curl.exe` by full path, with a test. `feature/about-logo-links`
(`ffbecdd`) shows the logo and project/issues/releases links in Settings > About, with tests;
the about and about-narrow smoke scenes pass on glow and wgpu. On the code branches, strict
Clippy and `cargo test --workspace --locked` pass (1,363 passed, 0 failed, 17 ignored on the
About branch) and all 17 smoke scenes pass on wgpu at 1024x760.

**CSV/TSV table in Quick Look (2026-12-18):** Space opens `.csv` and `.tsv` files as a
paged table with a Raw text toggle. TSV uses tabs; CSV picks comma or semicolon from the
first rows. There is no header row: columns are labelled "Column 1", "Column 2", and so on.
Pages hold 20, 50 or 100 rows; the choice is kept until the app closes. Files of any size
stream from disk in 64 KiB chunks through one quote-aware parser (quoted cells may contain
delimiters, `""` and line breaks; CRLF, blank lines and a missing final newline are handled).
Counting jumps between quotes and line breaks with `memchr` and must match the byte-by-byte
parser exactly (randomized equivalence test); `table_count_speed` (ignored benchmark) measured
1,647 MiB/s in memory vs 346 MiB/s byte by byte, about 1 GB/s from a cached file. The count
runs in the background with live progress and shares a byte position every 1,000 rows with the
viewer, so the page box (type a number, press Enter) jumps directly to any page already
counted ("of N+" while counting); Last appears once the total is known. An unclosed quote marks
the total as "about". Raw text shows the page's exact bytes with a row-number gutter (only the
first line of each row is numbered) and draws only visible lines; a page over 2 MiB is cut
after its last complete row with a notice. Copy page copies the raw text. If the file changes
while open, Quick Look asks to be reopened; closing Quick Look cancels the count. Cells are
limited to 4 KiB and rows to 256 columns for display. Plugin previews still take precedence;
the Details pane is unchanged. Smoke scenes: `table`, `table-raw`.

**Rendered Markdown in Quick Look (2026-12-18):** Space opens `.md` and `.markdown` files
in Rendered mode with a Source toggle. The Details pane is unchanged. The native preview
supports standard Markdown and GitHub-style tables, task lists, and strikethrough. Links
open only on click; heading links stay in Quick Look. Local images load in a background
task. Remote, network-share, and unverified reparse paths require approval per image or
for all images in the current document. Embedded HTML starts as text and has its own
approval; only supported formatting is rendered, with the same image rules. Approvals
are discarded when Quick Look closes or switches files. Rendering is limited to 256 KiB
of source and 32 images per view (8 MiB and 16 megapixels per image, downscaled for display).

**git-flow branching model (2026-12-18):** at the user's request the repository moved from
"branch + PR into master" to git-flow (decisions recorded with the user; see CONTRIBUTING.md
"Branches and releases"). `dev` is the new default branch; `feature/*` branch from dev;
`release/x.y.z` (per version, deleted after merge) branch from dev via the new **Start release**
workflow, which bumps the version in the branch's first commit and opens the PR into master;
`hotfix/x.y.z` branch from master. Merges into master are auto-tagged `vX.Y.Z` and back-merged
into dev by **After merge to master** (`after-merge.yml`, uses the `FLOW_TOKEN` secret so the
tag and PR start other workflows). The Release workflow's one-click bump that pushed to master
was removed; Run workflow on a release/hotfix branch now builds a release candidate
`vX.Y.Z-rc.N` published as a GitHub pre-release (the build carries the full RC version via the
new `scripts\set-version.ps1`; in-app updates use `/releases/latest`, which excludes
pre-releases). Stable tags must point to a master commit. Checks/Regression run on every PR and
on pushes to master and dev; the release cache now warms on dev because tag runs can only
restore default-branch caches. `cmp_versions` now orders pre-release identifiers per SemVer
(`rc.2` < `rc.10`). `scripts\release-key.ps1` opens a PR instead of pushing. git-flow-next 2.1.0
is installed locally (`%LOCALAPPDATA%\Programs\git-flow-next`, checksum verified); its shared
config is committed as `.gitflow`. Local checks: `test-installer.ps1` (new release-workflow
cases: stable/RC tags, RC numbering, reruns, master ancestry, pre-release publication — it
caught a splatting bug that would have broken `--latest`), launcher tests, clippy, fmt and
actionlint 1.7.12 on all workflows. **Live validation (2026-12-18):** branch rulesets are active
and `FLOW_TOKEN` is configured. Release-cache warm run `50240670117` completed on `dev` and
saved the release cache. Start release run `50243913512` successfully created
`release/0.1.2` and [PR #8](https://github.com/Saiful-Islam-Sakib/LucisRover/pull/8) to
`master`; Checks, Regression UI smoke and perf all passed. **RC validation:** approved release
run `50294189477` succeeded and published [v0.1.2-rc.1](https://github.com/Saiful-Islam-Sakib/LucisRover/releases/tag/v0.1.2-rc.1)
as a pre-release from `release/0.1.2`. **Stable release/back-merge validation:** PR #8 was
merged into `master`; After merge run `50300207970` successfully created tag `v0.1.2` and
opened [back-merge PR #10](https://github.com/Saiful-Islam-Sakib/LucisRover/pull/10).
Stable release run `50300262003` published [v0.1.2](https://github.com/Saiful-Islam-Sakib/LucisRover/releases/tag/v0.1.2)
with the installer, update ZIP, `update.json` and `SHA256SUMS.txt`; its first attempt hit a
transient timeout in `excess_mutation_output_is_drained_without_stopping_the_owned_effect`,
but the targeted local test and workflow retry passed. PR #10's checks passed and it was merged
into `dev` (`d5c7ca7`), completing the back-merge test.

**Workflow performance (2026-12-18):** added a dedicated release-cache workflow that warms the
release-profile dependencies and application packages on relevant master pushes, weekly, or
manually; Release restores that cache. The 100,000-file perf fixture now uses parallel file
creation instead of a sequential PowerShell loop. Increased the two PowerShell-backed Windows
test timeouts from 15 to 60 seconds to reduce failures on busy hosted runners. Local and PR checks
pass. The first master cache warm (run `50138380358`) succeeded: its release build took 12m59s
and saved a 710 MB cache on `refs/heads/master`. Actual release-time savings remain unmeasured
until a later release uses it. PR #5 limits cache warming to Cargo manifests, the lockfile,
Cargo configuration and shared setup changes; source-only pushes do not trigger it. This change
does not alter the release LTO settings.

**Release v0.1.1 (2026-12-17):** patch release for the new logo, prepared through PR #2
(version bump + `docs/release-notes/v0.1.1.md`) and published by tagging the merge commit
`22b73f8`. Release run `50119418686` ran Checks and Regression in parallel (first use of the
Regression release gate; both passed) before building, signing and publishing. Verified
afterwards: v0.1.1 is the public latest release with setup EXE, update ZIP, `update.json`
(version 0.1.1) and `SHA256SUMS.txt`; all checksums match; the published installer and the
`LucisRover.exe` inside the update ZIP carry the new icon. Changes now go through branches
and pull requests (see CONTRIBUTING.md); PR #1 fixed the Pages deploy (separate build/deploy
jobs) and removed duplicate PR runs.
**CI caching and release gating (2026-12-17):** before this change each push restored three
separate Rust caches (Checks 1.7 GB, UI smoke 1.3 GB, perf 0.45 GB; ~45 s restore for Checks)
and the repository used 9.95 GB of the 10 GB Actions cache limit. The setup action now sets
`CARGO_PROFILE_DEV_DEBUG=0` and accepts `cache-key`/`save-cache`; Checks, UI smoke and perf
share the `debug` cache that only Checks saves. Release now needs both Checks and Regression
(`regression.yml` gained `workflow_call`, with the same caller-aware concurrency guard as
`ci.yml`). The Website workflow runs `scripts/check-website.ps1` (local links, assets and
`#fragment` targets) before deploying. actionlint passes on all workflows.
**Brand identity (2026-12-17):** new logo designed with the user layer by layer: no
container, classic folder, `>` prompt leading into a file tree, blue→purple gradient with a
white mark (sources and guide: `assets/brand/`). `scripts\brand-icons.ps1` renders the SVGs
with headless Edge into `lucis-rover.ico` (16–256 px; ≤24 px use the simplified
`lucis-rover-small.svg`), `lucis-rover-256.png`, and the website copies. `build-support/
windows_icon.rs` embeds the icon in `LucisRover.exe`, the launcher and the elevated helper by
writing a `.res` and converting it with binutils `windres` (no C preprocessor needed, so CI's
binutils-only MSYS2 setup works); the existing manifests remain intact (verified via
`FindResource`). The app sets the same artwork as the window icon (eframe otherwise uses its
egui default); the live window reported 48/24 px icons with the logo. The installer uses it
via `SetupIconFile`. Website pages and README use the new logo; favicons are `favicon.svg`
(small drawing) plus `favicon.ico`.
**Project website (2026-12-17):** static site in `website/` (plain HTML/CSS + a small script
that points Download buttons at the latest release's `LucisRover-*-setup.exe` via the GitHub
API, falling back to `/releases/latest`). Pages: home, features, download (requirements,
SmartScreen guidance, SHA-256 verification, SignPath "Code signing policy" wording), code
signing policy, privacy, 404, robots/sitemap. Deployed by `.github/workflows/pages.yml`
(GitHub Pages, Actions source) on pushes touching `website/**`:
https://saiful-islam-sakib.github.io/LucisRover/. Screenshots come from the real app via
`scripts\website-screenshots.ps1` (release build, wgpu, fresh configs, generic sample on a
temporary SUBST drive so no personal paths appear; JPEG output). Re-run it after UI changes.
Known UI issue visible in `dual.jpg`: narrow per-pane toolbars overlap the terminal/sort icons.
*(superseded 2026-12-25: fixed; narrow toolbars now fold buttons into More, see Status.)*
**Website feature coverage (2026-12-17):** `features.html` now has eight chapters (navigate,
find, safe operations, archives, storage/Linux, network/cloud, customize, plugins/updates)
with availability badges, a sticky chapter bar and an Explorer comparison; new
`technology.html` covers process model, crate layers, concurrency, persistence, signed
updates, plugins, the WSL backend and CI gates. `site.js` adds a screenshot lightbox and
active-chapter highlighting. The screenshot script now captures 28 scenes (`-Scenes` selects
a subset; scene definitions are in the `$all` table). Scene safety rules: `delete` uses
Shift+Delete so only the confirmation is shown (a plain Delete once recycled a sample file,
which was removed from the Bin); `terminal` starts `pwsh -NoProfile` because a host profile
prompt can show user/machine names; `storage` is cropped (`cropHeight`) to hide the drive-alias
row, which shows the host repository path. A no-mutation guard now fingerprints the disposable
fixture (paths + SHA-256) and reads the Recycle Bin item count before the run, rechecks both
after every scene and stops on any change; all 28 scenes pass it. Review every image before
publishing.
**First public release (2026-12-17):** tag `v0.1.0` ran the Release workflow (run
`50000703199`): checks, build, packaging, draft readback and publication all succeeded.
https://github.com/Saiful-Islam-Sakib/LucisRover/releases/tag/v0.1.0 is the public latest
release with the installer, update ZIP, `update.json` and `SHA256SUMS.txt`. Binaries are not
Authenticode-signed; Windows may show SmartScreen warnings until SignPath signing is active.

**SignPath Foundation preparation (2026-12-17):** added root `CODE_SIGNING.md` and
`PRIVACY.md`, a README "Code signing policy" section, and release-note links to both pages.
The privacy policy reflects the code: no telemetry/analytics/crash reporting; the default
startup update check contacts GitHub (Manual disables it); WinGet/GitHub component requests run
only after explicit setup/Components choices. The signing page states the application is
pending and that no published binary is Authenticode-signed yet. Remaining SignPath prerequisites
outside the code: a published release *(superseded 2026-12-25: v0.1.0, v0.1.1 and v0.1.2 are published, see the release entries above)*, verifiable project reputation, GitHub/SignPath MFA, and
after approval Windows product name/version metadata in each signed executable plus a CI signing step.

**Public open-source publication (2026-12-17):** at the user's explicit request,
`Saiful-Islam-Sakib/LucisRover` is now a **public** GitHub repository under the existing
Apache-2.0 license and approved copyright notice. README and delivery instructions now reflect
public source/download access. No binary release was published *(superseded 2026-12-25: v0.1.0 was published later the same day, run `50000703199`; v0.1.1 and v0.1.2 followed, see the entries above)* and Authenticode signing has
not been enabled; making the source public does not itself obtain SignPath approval.

Before changing visibility, a local redacted Gitleaks scan covered all 771 commits. Its two
findings were historical release-certificate public keys, confirmed against their accompanying
public-key files. A separate exact-value scan of all 3,475 historical blobs found neither of
the current private signing keys. No private-key values were printed or added to the repository; private
key/credential ignore rules remain in place. These checks are publication precautions, not a
claim of a complete security audit. Existing historical private-repository notes below describe
the state at their respective checkpoints.

**Installer and GitHub Releases (2026-12-17):** setup now displays the actual
project license and project/support/releases links, requires explicit opt-in for the Windows
long-path setting, and no longer recursively deletes untracked versions/downloads on uninstall.
Packaging uses the committed lockfile, cryptographically validates its release key/certificate
against the app's public root before staging, checks the exact update ZIP contents and writes
`SHA256SUMS.txt`. No signing keys were rotated.

The Release workflow supports default-branch patch/minor/major dispatch and matching version
tags, fixes tag-triggered release notes, uploads only exact current-version assets, and verifies
downloaded draft assets before publishing. Failed dispatch retries recognize only their own
already-created release tag. The existing matching release key is now configured as the
repository's encrypted `RELEASE_KEY` Actions secret; the root private key was not uploaded.
The repository remains private, and no version/tag/release has been published for this task. *(superseded 2026-12-25: the repository became public on 2026-12-17 and v0.1.0, v0.1.1 and v0.1.2 were published, see the entries above; the current version is 0.1.2 in `crates/lucis-rover/Cargo.toml`.)*
README, BUILDING and UPDATES document downloads, operation, visibility and Authenticode limits.

The expanded installer suite passes, compiling a 2,131,838-byte stand-in installer and
exercising asset selection/hash/incomplete-ZIP rejection plus real owned-Git version-bump,
retry and foreign-tag refusal. Mocked publication additionally checks exact uploads, altered
download refusal and published-release immutability; it exposed a relative-path/.NET working
directory mismatch in ZIP validation, now fixed by resolving asset directories first.
The release-tool tests (two), strict release-tool Clippy/build,
formatting, YAML and all ten embedded PowerShell blocks pass. Inno Setup and Git's GnuPG
are available on this host, and the real release-key preflight passes. A production package
build now succeeds. The first real builds exposed a reserved PowerShell `$HOME` assignment,
Git's MSYS GnuPG path/socket assumptions, and a Schannel handshake failure at the separate
rclone download host. Packaging now uses the official GitHub release's signed `SHA256SUMS`
asset and an isolated public verification keyring with relative paths. Its pinned signer,
signature and archive-hash checks are unchanged; no TLS or signature verification was bypassed
and no GnuPG agent/keyserver daemon is required.

The local `dist\LucisRover-0.1.0-setup.exe` is **33,740,027 bytes**, SHA-256
`eb02b34bd78cc1aeb38cce9e762d4b73459ba4667e4040b762794eff89172af6`.
The signed update ZIP is **16,642,259 bytes**, SHA-256
`59e3fd0fb4c0d864083cb38be559dfc32a614214eb1ebf2a153d3ae2fb1531c1`.
It contains exactly the app/helper/lifecycle marker and three legal files. Independent Python
Ed25519 verification confirms the release certificate and package signature; built/staged/ZIP
bytes, x64 PE targets, exact notice bytes and every `SHA256SUMS.txt` entry match.
The installer bundles rclone **v1.76.1**, verified archive SHA-256
`DD427474E0CDB8BF1461C742340C893F153EC7BEDE92E5C1C80659248EC1DFA8`, with its matching
upstream MIT notice. The final installer regression suite passes again.
Implementation checkpoint `033324d` is pushed and passes hosted Checks `49880232836` and
Regression `49880233223`. The subsequent packaging fixes are covered by the successful real
build and final installer suite above, not a hosted Release publication.
Installer execution, Authenticode publisher signing and the user's excluded live scenarios
remain deferred; Goal 05 is not marked complete.

**Live WSL checks (2026-12-16):** on the user's Windows PC, Ubuntu and docker-desktop are both
registered as WSL 2 distributions; Ubuntu was running and docker-desktop stopped. The actual
Lucis Rover debug UI displayed both under Linux, opened Ubuntu from the sidebar, and rendered
its root listing (23 entries). A six-entry Linux fixture verified app listing of a dotfile,
case-distinct names, a symbolic link, a 0640 file and a spaced name. The first UI create/rename
attempt exposed Win32 error 50 because WSL 9P rejects the modern file-ID query. A legacy
handle-identity and DOS-volume-path fallback now retains object verification. The final rebuilt
app's UI passed create/rename, content-verified copy, directory move and permanent delete in
fresh WSL fixtures; all were checked from Linux, and the fixtures were cleaned. Copy content
matched, but mode 0600 became 0644, so POSIX-mode preservation is not claimed. A separate
external-drop attempt and app symlink-following remain unverified. Ubuntu was not stopped and
no disk was mounted; distro auto-start and `wsl --mount` remain open. WSL refresh is manual
(F5). Focused platform tests and the evidence/scope are at
live WSL checks (that evidence folder was removed on 2027-01-01). *(superseded
2026-12-26: copies within one distribution now keep their permissions, `wsl --mount` passed live
check 2.3, and mount changes wait up to 3 minutes for a stopped distro; see the Status entry.)*

The final WSL fallback worktree passes `cargo fmt --all -- --check`, strict locked
workspace Clippy, locked workspace build and locked workspace tests (**1,341 passed, zero
failed, 16 ignored**). The new platform regression checks fallback identity remains stable
and distinct across share roots, file indexes and lossless UTF-16 names.

## Older entries

The detailed entries before the Status section took over (refactor checkpoints, protected
persistence and native-boundary slices, early feature batches, UI redesigns) are in
[archive/PROGRESS-to-2026-12-25.md](archive/PROGRESS-to-2026-12-25.md). Search it by topic; much of
it is superseded.

## How to resume

1. Read the root `CLAUDE.md`, then the Working agreement and Status sections at the top of this log.
2. Set up the toolchain per BUILDING.md (already installed on the original machine).
3. Confirm a clean state with the CI checks plus `--locked`: `cargo fmt --all -- --check`,
   `cargo clippy --workspace --all-targets --locked -- -D warnings` and
   `cargo test --workspace --locked`.
4. Continue with the open items in `CLAUDE.md` ("Other open items"). Goal 05 needs only the
   cloud-account run, which needs the owner; the Hyper-V VM `LucisTest` is kept for live tests.
   Don't mark Goal 05 complete without live evidence. Record and verify each milestone here.
