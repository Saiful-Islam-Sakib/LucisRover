//! Displayed names, icons, file colours and metadata descriptions.

use crate::{
    icons::Icons,
    settings::Settings,
    theme::{self, Theme},
};
use egui::{Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};
use lucis_rover_core::{
    entry::Entry,
    format::{format_size, format_time},
};

/// The name shown for `e`, hiding known extensions when that setting is on.
pub(crate) fn shown_name<'a>(e: &'a Entry, settings: &Settings) -> &'a str {
    if settings.hide_extensions
        && !e.is_dir
        && !e.extension.is_empty()
        && crate::win::is_known_extension(&e.extension)
    {
        let cut = e.display_name.len() - e.extension.len() - 1;
        if e.display_name.is_char_boundary(cut) && cut > 0 {
            return &e.display_name[..cut];
        }
    }
    &e.display_name
}

pub(super) fn name_color(e: &Entry, settings: &Settings, t: &Theme) -> egui::Color32 {
    if settings.color_compressed && e.encrypted {
        t.encrypted
    } else if settings.color_compressed && e.compressed {
        t.compressed
    } else if e.hidden || e.system {
        t.muted
    } else {
        t.text
    }
}

/// Paints the item's shell icon (or thumbnail) centered in `rect`, with built-in art as fallback.
pub(crate) fn paint_icon(ui: &Ui, rect: Rect, e: &Entry, t: &Theme, icons: &Icons) {
    let ppp = ui.ctx().pixels_per_point();
    let px = rect.height() * ppp;
    let thumb = match px {
        p if p > 128.0 => 256,
        p if p > 40.0 => 128,
        _ => 0,
    };
    let media = matches!(
        e.extension.as_str(),
        "jpg"
            | "jpeg"
            | "png"
            | "gif"
            | "bmp"
            | "webp"
            | "heic"
            | "tif"
            | "tiff"
            | "ico"
            | "mp4"
            | "mkv"
            | "mov"
            | "avi"
            | "webm"
            | "wmv"
    );
    // Simple icons keep picture and video thumbnails but skip Windows' type icons.
    let tex = if t.simple_icons && !(thumb > 0 && media) {
        None
    } else {
        icons.texture(e, thumb)
    };
    if let Some(tex) = tex {
        let size = ui
            .ctx()
            .tex_manager()
            .read()
            .meta(tex)
            .map(|m| m.resolution);
        let r = match size {
            Some([w, h]) if w > 0 && h > 0 => {
                let (w, h) = (w as f32, h as f32);
                // Icons keep their native size up to the slot; thumbnails fit the slot.
                let scale = (rect.width() / w).min(rect.height() / h);
                Rect::from_center_size(rect.center(), Vec2::new(w, h) * scale)
            }
            _ => rect,
        };
        ui.painter().image(
            tex,
            r,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    } else if e.is_dir {
        theme::paint_folder(ui, rect, t);
    } else {
        theme::paint_file_badge(ui, rect, &e.extension, t);
    }
    if e.hidden || e.system {
        // Explorer fades hidden items' icons.
        ui.painter()
            .rect_filled(rect.expand(1.0), 0, t.surface.gamma_multiply(0.45));
    }
    if e.is_link {
        let r = Rect::from_min_size(
            Pos2::new(rect.left() - 1.0, rect.bottom() - 10.0),
            Vec2::splat(11.0),
        );
        ui.painter().rect(
            r,
            2,
            t.surface,
            Stroke::new(1.0, t.line),
            StrokeKind::Inside,
        );
        theme::paint_glyph(ui, r.center(), '\u{E71B}', 8.0, t.accent);
    }
}

pub(super) fn file_tip(e: &Entry) -> String {
    let mut lines = vec![format!("Type: {}", e.type_label())];
    if let Some(size) = e.size {
        lines.push(format!("Size: {}", format_size(size)));
    }
    if let Some(m) = e.modified {
        lines.push(format!("Date modified: {}", format_time(m)));
    }
    lines.join("\n")
}

/// Where a search result lives, relative to the searched folder (`.` for directly inside).
pub(super) fn result_folder(base: Option<&std::path::Path>, path: &std::path::Path) -> String {
    let parent = path.parent().unwrap_or(path);
    match base.and_then(|b| parent.strip_prefix(b).ok()) {
        Some(rel) if rel.as_os_str().is_empty() => ".".into(),
        Some(rel) => rel.display().to_string(),
        None => parent.display().to_string(),
    }
}
