# Lucis Rover brand assets

<p>
  <img src="lucis-rover.svg" alt="Lucis Rover logo" width="96" height="96">
  &nbsp;
  <img src="lucis-rover-small.svg" alt="Lucis Rover small-size logo" width="32" height="32">
</p>

## The mark

A **classic folder** holding a **command prompt (`>`) that leads into a file tree**.

| Element | Meaning |
|---|---|
| Classic folder | It is a file manager: recognisable at a glance, even at 16 px. |
| `>` prompt | Speed and control: keyboard-first, command palette, technical depth. |
| File tree (nodes and branches) | Organisation: hierarchy, structure, many capabilities in one place. |
| Blue → purple gradient | Shared with the website and app accents; modern and trustworthy. |

There is no background container: the symbol's own silhouette is the logo. It is an original
design for this project, released with the repository under Apache-2.0. Letter-based marks
(for example "LR") were ruled out because they resemble an existing product icon.

## Colours

| Use | Value |
|---|---|
| Gradient start (top left) | `#5aa9ff` |
| Gradient end (bottom right) | `#8b5cf6` |
| Back tab gradient | `#3f86e0` → `#6a3fd6` |
| Mark | `#ffffff` |

## Files

| File | Purpose |
|---|---|
| `lucis-rover.svg` | Master artwork (24 px and larger, README, website header). **Edit this.** |
| `lucis-rover-small.svg` | Simplified drawing for 16–24 px: the tree becomes two rows. **Edit this.** |
| `lucis-rover.ico` | Generated. Windows icon, 16–256 px; embedded in `LucisRover.exe`, the launcher, the elevated helper and the installer. |
| `lucis-rover-256.png` | Generated. Window/taskbar icon loaded by the app at runtime. |

`website/assets/logo.svg`, `favicon.svg` and `favicon.ico` (16/32/48 px) are generated copies,
because GitHub Pages publishes only `website/`.

## Regenerating

After editing either SVG, run (PowerShell 7, uses Microsoft Edge to render):

```powershell
.\scripts\brand-icons.ps1
```

Then rebuild. The executables pick up `lucis-rover.ico` through
[`build-support/windows_icon.rs`](../../build-support/windows_icon.rs) and the installer through
`SetupIconFile` in [`installer/lucis-rover.iss`](../../installer/lucis-rover.iss).

## Usage

- Keep clear space around the mark of at least a quarter of its width.
- Don't recolour, rotate, stretch, outline, or add effects; don't put it in a container shape.
- Pair it with the name in the site's heading font: "Lucis Rover".
