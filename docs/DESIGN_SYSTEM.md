# Design system

How Lucis Rover's interface is put together, so new screens look like the existing ones. Read
this before you add or change UI. The values live in code, in `crates/lucis-rover/src/ui/`; this
page says which one to use and doesn't repeat them. If the two disagree, the code is right and
this page needs fixing.

`design/*.html` are historical mockups, not the visual target.

## Principles

- **Reuse before drawing.** Look in `ui/widgets/` first. If a widget nearly fits, add a parameter
  to it. If two screens need the same new control, it belongs in `ui/widgets/`.
- **Everything follows the theme.** Users choose light or dark, a palette (including High
  contrast), an accent, density, fonts, gloss and Liquid Glass. A fixed colour or size ignores
  those choices.
- **Quiet by default.** The accent marks the main action, the selection and focus.

## Colour

Get the theme with `Theme::get(ctx)`. The fields are in `ui/theme/tokens.rs`.

| Use | Token |
|---|---|
| Normal text, secondary text, hints and disabled text | `text`, `muted`, `faint` |
| Page, toolbar and content backgrounds | `canvas`, `chrome`, `surface` |
| Inner card, floating surface, field | `card_fill()`, `glass_fill()`, `widgets::field_fill` |
| Dividers; edges of controls and cards | `line`; `stroke` |
| Pointer over, pressed, selected | `hover`, `pressed`, `selected` |
| Main action, selection, focus; its soft background | `accent`; `accent_soft` |
| Text on an accent fill; on another fill (danger) | `on_accent()`; `on_fill(colour)`. Never plain white |
| Error or destructive, warning, success | `danger`, `warn`, `success` |

- `contrast.rs` adjusts text, status, accent and edge colours until they can be read on the chosen
  background. That works only for theme colours.
- `ui/theme/status.rs` (`green`, `red`, `amber`, `blue`) is for comparison results in the
  checksum and compare windows. It knows only light and dark, so use `danger`, `warn` and
  `success` elsewhere.
- `ui/theme/segment.rs` (`color(index)`) tells items in a row of segments apart, such as the
  partitions in Storage's disk bar and their table swatches. Neighbours always differ and each
  colour keeps white labels at 4.5:1 (a test checks).
- Never use colour alone to carry meaning. Add an icon or a word.
- A literal colour is fine when it is data: a tag's colour, a chart segment, a terminal cell.

## Text

| Use | How |
|---|---|
| Dialog title | `ui.heading(…)` |
| Normal text | the default style (`t.font`) |
| Button and control labels | `t.label()` |
| Captions, descriptions, metadata | `t.small()`, usually in `t.muted` |
| Section title | `widgets::heading`, `section` or `section_with` |
| Emphasis | `fonts::semibold()` or `.strong()` |
| Paths, hashes, code | `.monospace()` |

Don't write a number for a size, or calculate one from `t.font`: density changes the base size.

Write in sentence case. Name buttons after what they do ("Disconnect", not "OK"). A confirmation's
title asks the question, and the text under it says what will happen.

## Spacing and shape

Use `ui/theme/space.rs` with `add_space`:

| Token | Use |
|---|---|
| `space::XS` | between a control and its own detail |
| `space::S` | between related controls |
| `space::M` | before a message bar or a secondary block |
| `space::L` | between groups, and under a dialog's heading |
| `space::XL` | before a dialog's buttons |

egui already adds item spacing between widgets, so add space only where a group ends. Older views
still use literal values. Move them to the nearest token when you change that part of the view.

For corners use `t.card_radius()` on cards and panels, and `t.round(classic, height)` on controls.
Row heights are `t.row` (file lists) and `t.side_row` (sidebar).

## Icons

Use the constants in `ui/theme/glyphs.rs` with `theme::paint_glyph` or a widget that takes a
glyph. Add a constant there for a new icon. Don't put Unicode symbols such as "⟳" or "✕" in labels.
Every icon-only button needs a tooltip, which is also its name for screen readers.

## Widgets

All are exported from `ui/widgets/mod.rs`.

| Need | Widget |
|---|---|
| The one main action of a view or dialog | `primary_button` |
| A main action that destroys data (Delete permanently, Force disconnect, End programs) | `danger_button` |
| Any other button beside it | `ghost_button` |
| A dialog's button row | `dialog_buttons`: `space::XL` above, right-aligned, wraps when long. Add Cancel first so it lands at the far right, then the main action |
| Toolbar command, icon-only command | `command_button`, `icon_button` |
| Divider between toolbar groups | `vsep`, or `group_break` with a `GlassSlot` |
| Text input, password | `field`, `secret_field` |
| On/off setting | `switch`; a full settings line is `setting_row`: the title in one line and the description in two at most, stopping before the control (measured, whatever its width); longer text ends in "…" and shows whole on hover (`trimmed`). A control too wide to share the line (the colour picker's swatches) goes under the text with `setting_row_below` (settings `row_below`). A whole-number setting is settings `number_row`: a `field` that keeps only digits |
| A number in a range | `slider`: thin accent track, round thumb, the value as text on the right; arrow keys, Page Up/Down, Home/End. Not egui's `Slider` |
| One of a few colours (accent, folder colour) | settings `color_choice`: circles in the colour each option gives, a ring on the chosen one, its name on hover and after the description. Not a drop-down |
| Filter or toggle, read-only label | `chip`, `info_chip` |
| Small status label, status with an icon | `pill`, `label_badge` |
| Card, nothing to show | `card`, `empty_state` |
| Label and value in a grid | `grid_row` |
| Message in a view | `message_bar`, or `message_bar_with` for one with actions |
| Failed load the user can retry | `inline_error` (returns true when "Try again" is clicked) |
| A form value that fails validation | `field_flagged(…, invalid)` for the danger border, then `field_error` under that field with the message. Point at the field rather than showing a bar under the buttons; hide both once the user edits the form (Search in files keeps the form the error was found for and compares). Prefer a sensible default over a required field: an empty folder in Search in files means the current folder |
| A form heading whose field needs an explanation | `heading_with_tip`: the `heading` with a small info icon after it; the explanation shows on hover. Keep it to what the field accepts (Search in files lists the file types "Find text" reads) |
| A date | `date_field`: a field-sized button with the calendar glyph that opens a month calendar (previous/next month, Today, today ringed, the chosen day in the accent). Nothing can be typed, so the value is always a valid `YYYY-MM-DD` or empty; an × clears it. Use it instead of a text field for dates |
| Progress, waiting, loading a list | `progress_row` or `progress_bar`, `busy_ring`, `placeholder_rows` |
| Busy state of work the app refreshes by itself (search results after a file change) | `busy_fade` with how long until it should show: keep the content and its controls in place, show the busy state at once only for work the user started and after a short delay for background work, fade it (held still when Windows' animations are off), and keep its space reserved so nothing moves. The search box keeps its magnifier and fades a small ring in before the clear button; the status bar keeps the last result, dimmed, with "Searching…" to its left |
| Search box trailing icons | While the box has text, from the right: × clears it, a star saves the search (outline and `faint`; filled and `accent` once saved, with the saved name as tooltip, like the address bar's bookmark star), then the busy ring, each in a fixed slot so nothing moves. An empty box shows none; Search inside files lives only on the toolbar |
| Sidebar entry, its heading, drive usage | `side_item`, `side_heading`, `capacity_bar` |
| Collapsed sidebar (rail) | `set_rail(ctx, true)` while drawing it: `side_item`, `side_heading` and `navtree::tree_row` then draw icon-only rows centred in `RAIL_W`, with the label as tooltip and accessible name, and headings become short dividers. A row given its own tooltip shows only that one on the rail (`rail_tip` defers the label), so lead it with the name there. Don't add a second rail widget; new sidebar rows get the rail form by using these |
| Sidebar heading with one action (RECENT's "Clear recent folders") | `side_heading_with(ui, label, Some((glyph, tooltip)))`: the icon shows beside the chevron while the heading is hovered or the button has keyboard focus; returns (open, clicked). Keep the same action in the items' right-click menu |

`primary_button`, `danger_button` and `ghost_button` draw a 2-point accent ring outside the button while it has keyboard focus. Don't draw another focus mark on them.

## Windows, dialogs and panels

| Kind | Use | How |
|---|---|---|
| Tool the user works in beside the file list | Checksums, Storage, Compare files | `widgets::tool_window` |
| Question or short form that must be answered first | Rename workspace, Compress | `widgets::modal` (an `egui::Modal` on the opaque `chrome` fill, a 20-point margin and a darker backdrop); never `egui::Modal::new` directly |
| Quick look at status from a toolbar button | Activity (owner decision, 2026-12-28) | panel inside the app, under its button |
| Another file-manager window | New window (Ctrl+N), Opening Lucis Rover again | `app/windows.rs`: same chrome and backdrop as the main window; a dialog, confirmation or Settings draws in the window whose action opened it and stays there until it closes; a finished-operation toast, a transfer's questions and its status-bar notices draw in the window that started the transfer, and an action's status-bar notice in the window where it was taken; anything else follows the window last used (`ui/routing.rs`) |

- Don't add new `egui::Window`s. The existing ones are Settings, which draws its own glass sheet,
  the command palette, and the storage and disk management dialogs.
- Dialog order: `ui.heading`, an explanation in `t.muted`, the controls, any message bar,
  then the buttons in `widgets::dialog_buttons` (which adds the `space::XL`). Buttons are
  right-aligned with Cancel at the far right and the main action to its left. Escape cancels.
  A warning or error goes in a `message_bar`, not a label with a "⚠".
- A confirmation that deletes shows what it acts on: an icon tile beside the heading (accent
  for something undoable, danger for a permanent delete) and a card listing the items with
  their icon, name, folder and size (the delete prompt in `features/jobs/view.rs`). A
  permanent delete opens with Cancel focused and never confirms on Enter alone; an undoable
  one may confirm on Enter while no button has the focus.
- Register each window or dialog in `app/overlays.rs`, which also gives it the keyboard. A
  dialog registered with `Keyboard::Dialog` also stays in the window whose action opened it
  (`App::dialogs_open`); one without that key policy follows the window last used.

`features/workspaces/view.rs` (`dialog`) is the example for a dialog, and
`features/checksum/view.rs` for a tool window.

## Accessibility

- Everything works from the keyboard, and commands are in the command palette.
- A control painted by hand needs a role and a name: use `widget_info`, `ButtonRole` or
  `ui/accessibility.rs`.
- Wait animations go through the shared progress widgets.

## Checklist for new or changed UI

1. Shared widgets are used where one exists.
2. Colours, text sizes and spacing come from the theme.
3. It has been looked at in light, dark and High contrast, in both densities, with Liquid Glass on
   and off, and at the 1024x760 smoke size.
4. Icon-only buttons have tooltips, and it works from the keyboard.
5. A new user-visible feature has a smoke scene (`scripts/ui-smoke.ps1`).
6. A new token, widget or pattern is added to this page in the same PR.

## What is checked automatically

`ui/design_rules.rs` is a test that counts literal colours and font sizes in `app/`, `features/`
and `views/`. Existing ones are listed per file in `KNOWN`. The test fails when a count goes up,
and also when it goes down, so that the list is lowered and the gain is kept. Raise a number only
for a colour that is data. Spacing, widget choice and window kinds are left to review.
