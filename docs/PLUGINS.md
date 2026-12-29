# Plugins

A plugin is a folder inside the plugins folder (`<settings folder>\plugins`, see **Settings → Plugins → Open plugins folder**) with a `plugin.toml` manifest. New plugins start **off**; turn them on in Settings → Plugins. **Reload** picks up new or changed plugins.

A plugin can add:

- **Actions** that run a program or a PowerShell script. They can appear in the item right-click menu, the folder background menu, the command palette, the toolbar, and on a keyboard shortcut.
- **Previews** and **list columns** written in WebAssembly. These run sandboxed: no file, network, or process access; a fuel limit (10⁹ instructions); 256 MiB memory; 4 MiB of output.

Actions run as you, with your permissions. Only turn on plugins you trust.

Hidden actions have a five-minute deadline for the whole action and an 8 MiB captured-output
limit. Exceeding either stops the background command and reports an error, rather than returning
truncated output as success. Commands explicitly launched with `window = true` remain
user-controlled and are not subject to capture limits.

## Discovery and input limits

Unreadable or incomplete discovery is reported in Settings instead of silently clearing a
working catalog. A failed refresh retains the previous catalog; an initial partial scan can
show readable plugins alongside its warning. A missing plugins folder is an ordinary empty
catalog. Invalid individual manifests/modules remain visible as disabled, broken entries.

Discovery examines at most 20,000 entries and loads at most 1,024 plugin folders. Manifests
are limited to 1 MiB, Wasm files to 64 MiB, and each catalog has a 256 MiB input budget
(bounded reads can use one extra probe byte per file). Discovery retains eight diagnostics
and counts omitted problems; individual diagnostics are shortened to 1,024 characters.
Reads preserve native Windows names and exclude writers/deletion while each input is open.
Cancellation is cooperative between stages, not inside a running native call or Wasm
compilation. These are input limits, not a bound on total compiled-module memory or an
atomic snapshot of a multi-file plugin package.

Discovery and Wasm compilation run in the background. Repeated Reload requests coalesce;
an obsolete result cannot replace the current catalog. Settings shows loading and persistent
failure state. Closing cancels reads and waits for their actual exit; Keep running resumes
the latest interrupted request without overlapping its old worker.

## Manifest

```toml
id = "my-plugin"            # unique; 1-64 lowercase letters, digits, - and _
name = "My plugin"
version = "1.0.0"
description = "What it does."
author = "Me"
wasm = "my_plugin.wasm"     # only needed for [[preview]] / [[column]]

[[action]]
id = "open"
title = "Open in Tool"
icon = "code"               # see Icons below
run = "tool"                # program: plugin folder first, then PATH (+ PATHEXT)
# powershell = "go.ps1"     # or a script in the plugin folder (Windows PowerShell, -File)
args = ["--flag", "{paths}"] # default ["{paths}"]
show = ["context", "background", "palette", "toolbar"] # default ["context", "palette"]
shortcut = "Ctrl+Alt+T"     # needs Ctrl or Alt, or an F-key
targets = "any"             # any | files | folders | none (current folder only)
extensions = ["png", "jpg"] # empty = any
mode = "all"                # all = one run with every item; each = one run per item
window = false              # true = show the console window instead of capturing output
refresh = false             # refresh the folder when it ends (a failed action always refreshes)
confirm = "Process {count} items?"
output = "none"             # none | notify (first line) | clipboard

[[preview]]
extensions = ["bin"]
max_bytes = 1048576         # bytes handed to the module (default 1 MiB, max 16 MiB)

[[column]]
id = "dims"
title = "Dimensions"
width = 110                 # default 110, clamped to 50-400
extensions = ["png"]        # empty = every file; folders never get a value
align = "left"              # left | right
max_bytes = 65536           # default 64 KiB, max 16 MiB
```

**Required fields.** Every manifest needs `id` and a non-empty `name`. Each `[[action]]` needs
`id`, `title`, exactly one of `run` or `powershell`, and a non-empty `show`. Each `[[column]]`
needs `id` and `title`, and each `[[preview]]` needs a non-empty `extensions`. Previews and
columns need `wasm`. Action ids and column ids must each be unique within the plugin. Unknown
keys are rejected. When two plugin folders use the same `id`, the later folder in folder-name
order is shown as broken.

A plugin preview takes precedence: the first enabled plugin with a `[[preview]]` matching the
file's extension handles it, instead of the built-in image, PDF or text preview.

### Argument tokens

| Token | Value |
|---|---|
| `{paths}` | Alone in an argument: one argument per item. Inside a longer argument: the quoted paths joined with spaces. |
| `{path}` | First item (the current folder when there are no items) |
| `{name}` / `{stem}` / `{ext}` | File name, name without extension, extension of the first item |
| `{dir}` | Current folder (also the working directory) |
| `{plugin}` | The plugin's folder |

`{count}` (the number of items, at least 1) is replaced only in `confirm`, not in `args`.

An action started from the palette, toolbar, or a shortcut works on the selection, or on the current folder when nothing is selected. Background-menu actions always get the current folder.

Errors come from the first non-empty line of stderr (then stdout, or the exit code) and are shown in the status bar. PowerShell scripts run with `-NoProfile -ExecutionPolicy Bypass` and without PowerShell 7's `PSModulePath`.

### Icons

`code copy image picture terminal folder search zip archive share settings sync tag star globe web document text music video rename delete cloud info`. Anything else gets the puzzle-piece icon.

## WebAssembly ABI

The module must have **no imports**. It must export:

- `memory`
- `alloc(len: i32) -> i32`: returns a buffer the host writes inputs into.
- `preview(name_ptr, name_len, data_ptr, data_len: i32) -> i64`, if the plugin has `[[preview]]`.
- `column(id_ptr, id_len, name_ptr, name_len, data_ptr, data_len: i32) -> i64`, if it has `[[column]]`.

The return value packs `(ptr << 32) | len` of a UTF-8 result. For `column`, a zero length means "no value"; `preview` must return valid JSON (an empty result is reported as an error). `data` is the first `max_bytes` of the file.

- `column` returns plain text; only the first line is used.
- `preview` returns JSON: `{"title": "…", "text": "…", "mono": true, "table": [["Key", "Value"], …]}`. Every field is optional.

Each call gets a fresh instance, so modules may leak memory freely. Column values are computed on a background thread, newest rows first, and cached until the file changes or the plugin set changes.

When enabled plugins change, open previews refresh automatically without changing the file selection.

## Samples

`plugins/samples/` holds five examples. **Settings → Plugins → Install sample plugins** adds missing
examples (they are built into the app) and enables only those newly installed. Existing plugin
folders, files and junctions are left unchanged and keep their current enabled/disabled setting;
installation reports which entries were preserved. To replace an existing example, first back up
or move its folder yourself. A failed installation retains completed packages and reports the
failure; cleanup removes only the unfinished files created by that attempt.

Sample installation and plugins-folder creation also run in the background. Accepted requests
finish before normal app shutdown; confirmed package receipts survive a later worker failure.
Failures pause closing and are not replayed automatically. Only confirmed newly installed
samples are enabled. Folder navigation happens only after successful creation, in the pane
that requested it. These requests serialize with file mutations and plugin actions.

| Sample | Kind |
|---|---|
| `image-size` | WASM column "Dimensions" for PNG/JPEG/GIF/BMP/WebP/ICO |
| `hex-view` | WASM preview: hex dump plus PE header details for exe/dll/sys/… |
| `open-in-vscode` | `code {paths}` in every menu, toolbar, Ctrl+Alt+V |
| `copy-sha256` | PowerShell; SHA-256 of the selected files to the clipboard |
| `resize-images` | PowerShell + System.Drawing; half-size copies, with confirm and refresh |

Rebuild the WASM samples (they are also checked in) with `scripts\build-plugins.ps1`. This needs the `wasm32-unknown-unknown` target. The samples are embedded in the app at compile time, so rebuild the app afterwards; until then, **Install sample plugins** still writes the old copies.
