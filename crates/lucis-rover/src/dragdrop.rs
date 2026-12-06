//! Dragging items: inside the app onto folders, panes and sidebar places, and out to other apps
//! (Explorer, the desktop, mail, editors) through OLE once the pointer leaves the window.

use std::{
    os::windows::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
};

use eframe::egui::{self, Color32, FontId, Id, Rect, Stroke, StrokeKind};
use lucis_rover_ops::plan::{Kind, display_name};
use windows::{
    Win32::{
        Foundation::POINT,
        Graphics::Gdi::ScreenToClient,
        System::{
            Com::{CoTaskMemFree, IDataObject},
            Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE},
        },
        UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_SHIFT},
        UI::Shell::{
            BHID_DataObject, Common::ITEMIDLIST, IShellItemArray,
            SHCreateShellItemArrayFromIDLists, SHDoDragDrop, SHParseDisplayName,
        },
        UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetCursorPos, WindowFromPoint},
    },
    core::PCWSTR,
};

use crate::{app::App, theme::Theme};

/// egui payload marking an item drag, so any widget can act as a drop target.
pub(crate) struct Payload;

pub(crate) struct ItemDrag {
    pub paths: Vec<PathBuf>,
    /// The folder the items came from (dropping back there does nothing).
    pub from: Option<PathBuf>,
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
    !lucis_rover_core::path::is_page(p) && !lucis_rover_core::path::is_ftp(p) && p.is_dir()
}

/// How long a dragged item has to rest on a tab before the tab opens.
pub(crate) const SPRING_DELAY: std::time::Duration = std::time::Duration::from_millis(700);

fn volume(p: &Path) -> Option<String> {
    match p.components().next()? {
        Component::Prefix(prefix) => Some(prefix.as_os_str().to_string_lossy().to_lowercase()),
        _ => None,
    }
}

/// What a plain drop does, as in Explorer: Ctrl copies, Shift moves, otherwise the same drive
/// moves and another drive copies.
pub(crate) fn effect(paths: &[PathBuf], dest: &Path, m: egui::Modifiers) -> Kind {
    if m.ctrl {
        Kind::Copy
    } else if m.shift || paths.first().and_then(|p| volume(p)) == volume(dest) {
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
        self.drag = Some(ItemDrag {
            paths,
            from: self.current(s),
        });
    }

    /// Runs after all drop targets have been drawn: drops on release, hands off to OLE when the
    /// pointer leaves the window, and otherwise draws the drag badge.
    pub(crate) fn update_item_drag(&mut self, ctx: &egui::Context) {
        let Some(drag) = &self.drag else {
            return;
        };
        let (pos, down, m) =
            ctx.input(|i| (i.pointer.hover_pos(), i.pointer.primary_down(), i.modifiers));
        let target = self.drop_hover.clone();
        if !down {
            let drag = self.drag.take().expect("checked above");
            let Some(dest) = target else { return };
            if crate::basket::is_drop_target(&dest) {
                self.add_to_basket(drag.paths);
                return;
            }
            let kind = effect(&drag.paths, &dest, m);
            match refuse(&drag, &dest, kind) {
                Some("") => {}
                Some(why) => self.notify(why),
                None => {
                    self.start_transfer(Some(kind), drag.paths, dest, false);
                }
            }
            return;
        }
        let inside =
            pos.is_some_and(|p| ctx.content_rect().shrink(2.0).contains(p)) && ours_under_cursor();
        if !inside {
            let drag = self.drag.take().expect("checked above");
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

        let n = drag.paths.len();
        let what = if n == 1 {
            format!("\"{}\"", display_name(&drag.paths[0]))
        } else {
            format!("{n} items")
        };
        let line = match &target {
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
        ctx.request_repaint();
    }

    /// While files from another app hover over the window: what dropping them here would do.
    pub(crate) fn external_drag_badge(&self, ctx: &egui::Context) {
        let Some(paths) = &self.external_drag else {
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
        let dest = self.drop_hover.clone().or_else(|| {
            let s = (0..2)
                .find(|&s| (self.split || s == 0) && self.sides[s].rect.contains(pos))
                .unwrap_or(self.active);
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
    let t = Theme::get(ctx);
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        Id::unique("item-drag"),
    ));
    let galley = painter.layout_no_wrap(line, FontId::proportional(t.small() + 1.0), t.text);
    let rect = Rect::from_min_size(p + egui::vec2(18.0, 18.0), galley.size())
        .expand2(egui::vec2(10.0, 6.0));
    painter.rect(
        rect,
        6,
        t.glass_fill(),
        Stroke::new(1.0, t.line),
        StrokeKind::Outside,
    );
    painter.galley(
        rect.min + egui::vec2(10.0, 6.0),
        galley,
        Color32::PLACEHOLDER,
    );
}

/// While files from another app hover over the window, Windows sends no mouse moves or key
/// presses to it, so feed egui the real pointer position and Ctrl/Shift state each frame. The
/// ordinary drop targets (folder rows, tabs, breadcrumbs, sidebar) then work for them too.
pub(crate) fn track_external_drag(ctx: &egui::Context, raw: &mut egui::RawInput) {
    if raw.hovered_files.is_empty() && raw.dropped_files.is_empty() {
        return;
    }
    let hwnd = crate::keyhook::main_window();
    let mut pt = POINT::default();
    unsafe {
        if hwnd.0.is_null()
            || GetCursorPos(&mut pt).is_err()
            || !ScreenToClient(hwnd, &mut pt).as_bool()
        {
            return;
        }
        let down = |vk: u16| GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0;
        let mut m = egui::Modifiers::NONE;
        if down(VK_CONTROL.0) {
            m = m.plus(egui::Modifiers::CTRL).plus(egui::Modifiers::COMMAND);
        }
        if down(VK_SHIFT.0) {
            m = m.plus(egui::Modifiers::SHIFT);
        }
        raw.events.push(egui::Event::ModifiersChanged(m));
    }
    let ppp = ctx.pixels_per_point();
    raw.events.push(egui::Event::PointerMoved(egui::pos2(
        pt.x as f32 / ppp,
        pt.y as f32 / ppp,
    )));
    if !raw.hovered_files.is_empty() {
        ctx.request_repaint_after(std::time::Duration::from_millis(40));
    }
}

/// Whether the window under the mouse is ours (another app's window may overlap the app while
/// the pointer is still inside our client area).
fn ours_under_cursor() -> bool {
    if crate::snapshot::scripted() {
        return true;
    }
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_err() {
            return true;
        }
        let root = GetAncestor(WindowFromPoint(pt), GA_ROOT);
        root == crate::keyhook::main_window()
    }
}

struct Pidl(*mut ITEMIDLIST);

impl Drop for Pidl {
    fn drop(&mut self) {
        unsafe { CoTaskMemFree(Some(self.0 as *const _)) };
    }
}

/// Starts a shell drag of `paths` (blocks until the drop; the shell supplies the drag image and
/// the drop source). Returns what the target did.
pub(crate) fn drag_out(paths: &[PathBuf]) -> Result<DROPEFFECT, String> {
    unsafe {
        let mut pidls = Vec::new();
        for p in paths {
            let wide: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
            let mut pidl = std::ptr::null_mut();
            SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None)
                .map_err(|e| format!("Windows can't find \"{}\": {}", p.display(), e.message()))?;
            pidls.push(Pidl(pidl));
        }
        let ptrs: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| p.0 as *const _).collect();
        let items: IShellItemArray =
            SHCreateShellItemArrayFromIDLists(&ptrs).map_err(|e| e.message())?;
        let data: IDataObject = items
            .BindToHandler(None, &BHID_DataObject)
            .map_err(|e| e.message())?;
        SHDoDragDrop(
            Some(crate::keyhook::main_window()),
            &data,
            None,
            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
        )
        .map_err(|e| format!("Drag and drop failed: {}", e.message()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        };
        assert!(refuse(&drag, Path::new(r"C:\a\dir\sub"), Kind::Move).is_some());
        assert_eq!(refuse(&drag, Path::new(r"C:\a"), Kind::Move), Some(""));
        assert_eq!(refuse(&drag, Path::new(r"C:\a"), Kind::Copy), None);
        assert_eq!(refuse(&drag, Path::new(r"C:\other"), Kind::Move), None);
    }
}
