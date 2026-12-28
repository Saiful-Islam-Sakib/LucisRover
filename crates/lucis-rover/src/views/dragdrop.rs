//! Dragging items: inside the app onto folders, panes and sidebar places, and out to other apps
//! (Explorer, the desktop, mail, editors) through OLE once the pointer leaves the window.
#![forbid(unsafe_code)]

use std::path::{Component, Path, PathBuf};

use eframe::egui::{self, Id, Rect, Stroke, StrokeKind};
use lucis_rover_ops::{
    names::path_key,
    osfs,
    plan::{Kind, display_name},
};
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_MOVE};

use crate::{app::App, theme::Theme};

/// egui payload marking an item drag, so any widget can act as a drop target.
pub(crate) struct Payload;

pub(crate) struct ItemDrag {
    pub paths: Vec<PathBuf>,
    /// The folder the items came from (dropping back there does nothing).
    pub from: Option<PathBuf>,
    /// The window the drag started in: it holds the mouse until the drop.
    pub window: egui::ViewportId,
    /// Ctrl/Shift as the badge last showed them: a drop does what it promised even when Ctrl
    /// is let go in the same instant as the mouse.
    pub keys: egui::Modifiers,
}

/// The window an item drag started in, for the other windows' input hooks.
static DRAG_SOURCE: std::sync::Mutex<Option<egui::ViewportId>> = std::sync::Mutex::new(None);

fn set_drag_source(window: Option<egui::ViewportId>) {
    if let Ok(mut source) = DRAG_SOURCE.lock() {
        *source = window;
    }
}

/// Highlights a drop target under the pointer and records it for this frame.
pub(crate) fn target(ui: &egui::Ui, rect: Rect, path: &Path, hover: &mut Option<PathBuf>) {
    if hover.is_none() && ui.rect_contains_pointer(rect) {
        let t = Theme::get(ui.ctx());
        ui.painter()
            .rect_stroke(rect, 5, Stroke::new(2.0, t.accent), StrokeKind::Inside);
        *hover = Some(path.to_path_buf());
    }
}

/// Whether items can be dropped into p: a real folder, not a page (This PC, Network, a
/// server) or an FTP location.
pub(crate) fn droppable(p: &Path) -> bool {
    lucis_rover_core::provider::is_filesystem(p)
        && osfs::metadata(p).is_ok_and(|metadata| metadata.is_dir())
}

/// How long a drag stays outside the app's windows before Windows takes it over.
const LEAVE_DELAY: std::time::Duration = std::time::Duration::from_millis(150);

/// How long a dragged item has to rest on a tab before the tab opens.
pub(crate) const SPRING_DELAY: std::time::Duration = std::time::Duration::from_millis(700);

// Advisory drive/share grouping, not a resolved mounted-volume identity.
fn volume(p: &Path) -> Option<Vec<u8>> {
    if !p.is_absolute() {
        return None;
    }
    let plain = lucis_rover_core::path::plain_path(p.to_path_buf());
    match plain.components().next()? {
        Component::Prefix(prefix) => Some(path_key(Path::new(prefix.as_os_str()))),
        _ => None,
    }
}

/// What a plain drop does, as in Explorer: Ctrl copies, Shift moves, otherwise the same drive
/// moves and another drive copies.
pub(crate) fn effect(paths: &[PathBuf], dest: &Path, m: egui::Modifiers) -> Kind {
    if m.ctrl {
        Kind::Copy
    } else if m.shift
        || paths
            .first()
            .and_then(|p| volume(p))
            .is_some_and(|source| Some(source) == volume(dest))
    {
        Kind::Move
    } else {
        Kind::Copy
    }
}

/// Why `paths` can't be dropped on `dest`, if they can't.
pub(crate) fn refuse(drag: &ItemDrag, dest: &Path, kind: Kind) -> Option<&'static str> {
    if drag.paths.iter().any(|p| dest.starts_with(p)) {
        Some("A folder can't be put inside itself.")
    } else if kind == Kind::Move && drag.from.as_deref() == Some(dest) {
        Some("")
    } else {
        None
    }
}

impl App {
    pub(crate) fn begin_item_drag(&mut self, s: usize, pos: usize) {
        self.pane_mut(s).ensure_selected(pos);
        let paths = self.selected_paths(s);
        if paths.is_empty() {
            return;
        }
        egui::DragAndDrop::set_payload(&self.ctx, Payload);
        self.navigation.drag = Some(ItemDrag {
            paths,
            from: self.current(s),
            window: self.ctx.viewport_id(),
            keys: egui::Modifiers::NONE,
        });
    }

    /// Runs after all drop targets have been drawn: drops on release, hands off to OLE when the
    /// pointer leaves the window, and otherwise draws the drag badge.
    pub(crate) fn update_item_drag(&mut self, ctx: &egui::Context) {
        let Some(drag) = &self.navigation.drag else {
            set_drag_source(None);
            return;
        };
        let (pos, down, m) =
            ctx.input(|i| (i.pointer.hover_pos(), i.pointer.primary_down(), i.modifiers));
        if drag.window != ctx.viewport_id() {
            // A drag from another window over this one: the source window drops on this target.
            if pos.is_some() && ours_under_cursor() {
                self.windows.foreign_drop = self.navigation.drop_hover.clone();
                self.drag_badge(ctx, pos, m);
            }
            return;
        }
        set_drag_source(Some(drag.window));
        if down && let Some(drag) = &mut self.navigation.drag {
            drag.keys = m;
        }
        let target = self.navigation.drop_hover.clone();
        if !down {
            let foreign = self.windows.foreign_drop.take();
            self.windows.outside_since = None;
            let drag = self.navigation.drag.take().expect("checked above");
            let Some(dest) = target.or(foreign) else {
                return;
            };
            let m = drag.keys;
            if crate::basket::is_drop_target(&dest) {
                self.add_to_basket(drag.paths);
                return;
            }
            let kind = effect(&drag.paths, &dest, m);
            match refuse(&drag, &dest, kind) {
                Some("") => {}
                Some(why) => self.notify(why),
                None => {
                    self.start_transfer(Some(kind), drag.paths, dest, None);
                }
            }
            return;
        }
        let inside =
            pos.is_some_and(|p| ctx.content_rect().shrink(2.0).contains(p)) && ours_under_cursor();
        let over_other = !inside && self.windows.under_cursor();
        if inside || over_other {
            self.windows.outside_since = None;
            if inside {
                self.windows.foreign_drop = None;
            }
        } else {
            self.windows.foreign_drop = None;
        }
        // Crossing the desktop between two of this app's windows mustn't hand the drag to
        // Windows, which blocks every window until the drop.
        let left = !inside
            && !over_other
            && self
                .windows
                .outside_since
                .get_or_insert_with(std::time::Instant::now)
                .elapsed()
                >= LEAVE_DELAY;
        if !inside && !left {
            // Another of this app's windows draws the target and the badge. Every window draws
            // in the main window's frame, so that is the one to wake.
            ctx.request_repaint_of(egui::ViewportId::ROOT);
            return;
        }
        if left {
            self.windows.outside_since = None;
            let drag = self.navigation.drag.take().expect("checked above");
            match drag_out(&drag.paths) {
                Ok(effect) if effect.0 & DROPEFFECT_MOVE.0 != 0 => {
                    self.run(crate::commands::Cmd::Refresh)
                }
                Ok(_) => {}
                Err(e) => self.notify(e),
            }
            crate::keyhook::release_pointer(ctx);
            return;
        }
        self.drag_badge(ctx, pos, m);
    }

    /// The badge by the pointer: what dropping the dragged items here would do.
    fn drag_badge(&self, ctx: &egui::Context, pos: Option<egui::Pos2>, m: egui::Modifiers) {
        let Some(drag) = &self.navigation.drag else {
            return;
        };
        let target = &self.navigation.drop_hover;
        let n = drag.paths.len();
        let what = if n == 1 {
            format!("\"{}\"", display_name(&drag.paths[0]))
        } else {
            format!("{n} items")
        };
        let line = match target {
            Some(dest) if crate::basket::is_drop_target(dest) => {
                format!("Add {what} to the basket")
            }
            Some(dest) => {
                let kind = effect(&drag.paths, dest, m);
                match refuse(drag, dest, kind) {
                    Some(_) => format!("{what}\nCan't drop here"),
                    None => format!(
                        "{} {what} to \"{}\"",
                        if kind == Kind::Copy { "Copy" } else { "Move" },
                        display_name(dest)
                    ),
                }
            }
            None => format!("{what}\nDrag out of the window to drop in another app"),
        };
        let Some(p) = pos else { return };
        badge(ctx, p, line);
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }

    /// While files from another app hover over the window: what dropping them here would do.
    pub(crate) fn external_drag_badge(&self, ctx: &egui::Context) {
        let Some(paths) = &self.navigation.external_drag else {
            return;
        };
        let (Some(pos), m) = ctx.input(|i| (i.pointer.hover_pos(), i.modifiers)) else {
            return;
        };
        let n = paths.len();
        let what = if n == 1 {
            format!("\"{}\"", display_name(&paths[0]))
        } else {
            format!("{n} items")
        };
        let dest = self.navigation.drop_hover.clone().or_else(|| {
            let s = (0..2)
                .find(|&s| {
                    (self.navigation.split || s == 0) && self.navigation.sides[s].rect.contains(pos)
                })
                .unwrap_or(self.navigation.active);
            self.current(s)
        });
        let line = match dest {
            Some(dest) if crate::basket::is_drop_target(&dest) => {
                format!("Add {what} to the basket")
            }
            Some(dest) => {
                let kind = effect(paths, &dest, m);
                let from = paths
                    .first()
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf);
                let drag = ItemDrag {
                    paths: paths.clone(),
                    from,
                    window: ctx.viewport_id(),
                    keys: egui::Modifiers::NONE,
                };
                match refuse(&drag, &dest, kind) {
                    Some(_) => format!("{what}\nCan't drop here"),
                    None => format!(
                        "{} {what} to \"{}\"\nCtrl copies, Shift moves",
                        if kind == Kind::Copy { "Copy" } else { "Move" },
                        display_name(&dest)
                    ),
                }
            }
            None => format!("{what}\nDrop on a folder, tab or the file list"),
        };
        badge(ctx, pos, line);
    }
}

/// The note that follows the pointer during a drag.
fn badge(ctx: &egui::Context, p: egui::Pos2, line: String) {
    crate::ui::widgets::pointer_badge(ctx, p, line, Id::unique("item-drag"));
}

/// While files from another app hover over the window, Windows sends no mouse moves or key
/// presses to it, so feed egui the real pointer position and Ctrl/Shift state each frame. The
/// ordinary drop targets (folder rows, tabs, breadcrumbs, sidebar) then work for them too.
/// Ctrl/Shift as of the last frame files hovered (bit 2 marks it as set).
static HOVER_KEYS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The Ctrl/Shift state a drag acts on. While hovering it's the live state, which the copy/move
/// hint shows; on the drop it's that last hover state, because the drop is read a frame later,
/// when the key may already be up (a quick release turned a shown copy into a move).
fn drag_keys(
    last: &std::sync::atomic::AtomicU8,
    hovering: bool,
    ctrl: bool,
    shift: bool,
) -> (bool, bool) {
    use std::sync::atomic::Ordering;
    if hovering {
        last.store(
            4 | u8::from(ctrl) | (u8::from(shift) << 1),
            Ordering::Relaxed,
        );
        return (ctrl, shift);
    }
    match last.swap(0, Ordering::Relaxed) {
        0 => (ctrl, shift),
        bits => (bits & 1 != 0, bits & 2 != 0),
    }
}

pub(crate) fn track_external_drag(ctx: &egui::Context, raw: &mut egui::RawInput) {
    track_external_drag_in(ctx, raw, crate::keyhook::main_window());
}

/// [`track_external_drag`] for the window `hwnd` (each file-manager window has its own), and
/// item drags from the app's other windows passing over it.
pub(crate) fn track_external_drag_in(
    ctx: &egui::Context,
    raw: &mut egui::RawInput,
    hwnd: windows::Win32::Foundation::HWND,
) {
    // An item drag from another of this app's windows: that window holds the mouse, so this
    // one sees the pointer only from here.
    let item_drag = DRAG_SOURCE
        .lock()
        .ok()
        .and_then(|source| *source)
        .is_some_and(|source| source != raw.viewport_id)
        && lucis_rover_platform::dragdrop::window_under_cursor(hwnd);
    if !item_drag && raw.hovered_files.is_empty() && raw.dropped_files.is_empty() {
        return;
    }
    let Some(pointer) = lucis_rover_platform::dragdrop::external_drag_pointer(hwnd) else {
        return;
    };
    let hovering = !raw.hovered_files.is_empty();
    let (ctrl, shift) = if item_drag {
        (pointer.ctrl, pointer.shift)
    } else {
        drag_keys(&HOVER_KEYS, hovering, pointer.ctrl, pointer.shift)
    };
    let mut m = egui::Modifiers::NONE;
    if ctrl {
        m = m.plus(egui::Modifiers::CTRL).plus(egui::Modifiers::COMMAND);
    }
    if shift {
        m = m.plus(egui::Modifiers::SHIFT);
    }
    raw.events.push(egui::Event::ModifiersChanged(m));
    // This runs before the pass, so take the scale from this window's own input.
    let native = raw
        .viewports
        .get(&raw.viewport_id)
        .and_then(|v| v.native_pixels_per_point);
    let ppp = native.map_or_else(|| ctx.pixels_per_point(), |n| n * ctx.zoom_factor());
    raw.events.push(egui::Event::PointerMoved(egui::pos2(
        pointer.x as f32 / ppp,
        pointer.y as f32 / ppp,
    )));
    if hovering || item_drag {
        ctx.request_repaint_after_for(std::time::Duration::from_millis(40), egui::ViewportId::ROOT);
    }
}

/// Whether the window under the mouse is ours (another app's window may overlap the app while
/// the pointer is still inside our client area).
fn ours_under_cursor() -> bool {
    if crate::snapshot::scripted() {
        return true;
    }
    lucis_rover_platform::dragdrop::window_under_cursor(crate::keyhook::current_window())
}

/// Starts a shell drag of `paths` (blocks until the drop; the shell supplies the drag image and
/// the drop source). Returns what the target did.
pub(crate) fn drag_out(paths: &[PathBuf]) -> Result<DROPEFFECT, String> {
    lucis_rover_platform::dragdrop::drag_out(crate::keyhook::current_window(), paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_uses_the_keys_shown_while_hovering_even_if_released_just_before() {
        let last = std::sync::atomic::AtomicU8::new(0);
        // Hovering with Ctrl: the hint shows a copy.
        assert_eq!(drag_keys(&last, true, true, false), (true, false));
        // Ctrl is already up when the drop is read: still the copy that was shown.
        assert_eq!(drag_keys(&last, false, false, false), (true, false));
        // The next drag starts fresh: a drop without hovering reads the live keys.
        assert_eq!(drag_keys(&last, false, false, true), (false, true));
    }

    #[test]
    fn drop_effect_follows_explorer() {
        let none = egui::Modifiers::NONE;
        let a = [PathBuf::from(r"C:\a\x.txt")];
        assert_eq!(effect(&a, Path::new(r"c:\b"), none), Kind::Move);
        assert_eq!(effect(&a, Path::new(r"D:\b"), none), Kind::Copy);
        assert_eq!(
            effect(&a, Path::new(r"D:\b"), egui::Modifiers::SHIFT),
            Kind::Move
        );
        assert_eq!(
            effect(&a, Path::new(r"C:\b"), egui::Modifiers::CTRL),
            Kind::Copy
        );

        let drag = ItemDrag {
            paths: vec![PathBuf::from(r"C:\a\dir")],
            from: Some(PathBuf::from(r"C:\a")),
            window: egui::ViewportId::ROOT,
            keys: egui::Modifiers::NONE,
        };
        assert!(refuse(&drag, Path::new(r"C:\a\dir\sub"), Kind::Move).is_some());
        assert_eq!(refuse(&drag, Path::new(r"C:\a"), Kind::Move), Some(""));
        assert_eq!(refuse(&drag, Path::new(r"C:\a"), Kind::Copy), None);
        assert_eq!(refuse(&drag, Path::new(r"C:\other"), Kind::Move), None);
    }

    #[test]
    fn default_drop_effect_recognizes_extended_drive_and_share_aliases() {
        for (source, destination) in [
            (r"\\?\C:\a\x.txt", r"c:\b"),
            (r"C:\a\x.txt", r"\\?\c:\b"),
            (r"\\?\UNC\server\share\a\x.txt", r"\\SERVER\share\b"),
            (r"\\server\share\a\x.txt", r"\\?\UNC\SERVER\share\b"),
        ] {
            assert_eq!(
                effect(
                    &[PathBuf::from(source)],
                    Path::new(destination),
                    egui::Modifiers::NONE
                ),
                Kind::Move,
                "{source} -> {destination}"
            );
        }
    }

    #[test]
    fn default_drop_effect_keeps_native_share_names_distinct_and_unknown_roots_copy() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};

        let share = |unit| {
            let mut root = OsString::from(r"\\server\");
            root.push(OsString::from_wide(&[unit]));
            PathBuf::from(root)
        };
        let source = [share(0xd800).join("item.txt")];
        for destination in [share(0xd801), share(0xfffd), PathBuf::from("unknown")] {
            assert_eq!(
                effect(&source, &destination, egui::Modifiers::NONE),
                Kind::Copy
            );
            assert_eq!(
                effect(&source, &destination, egui::Modifiers::SHIFT),
                Kind::Move
            );
            assert_eq!(
                effect(&source, &destination, egui::Modifiers::CTRL),
                Kind::Copy
            );
        }
        assert_eq!(
            effect(
                &[PathBuf::from("relative")],
                Path::new("unknown"),
                egui::Modifiers::NONE
            ),
            Kind::Copy
        );
        assert_eq!(
            effect(&[], Path::new("unknown"), egui::Modifiers::NONE),
            Kind::Copy
        );
    }

    #[test]
    fn drop_target_metadata_preserves_literal_native_folders() {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                lucis_rover_ops::platform::remove_all(&self.0).unwrap();
            }
        }
        let root = Fixture(std::env::temp_dir().join(format!(
            "lucis-native-drop-{:032x}",
            windows::core::GUID::new().unwrap().to_u128()
        )));
        std::fs::create_dir(&root.0).unwrap();
        let selected = root.0.join("target. ");
        lucis_rover_ops::osfs::create_dir(&selected).unwrap();
        std::fs::write(root.0.join("target"), b"not a folder").unwrap();
        assert!(droppable(&selected));
        assert!(!droppable(&root.0.join("target")));
        assert!(!droppable(&lucis_rover_core::path::this_pc()));
        assert!(!droppable(Path::new("ftp://fixture.invalid")));
    }
}
