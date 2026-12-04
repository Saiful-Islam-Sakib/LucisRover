//! The visual design from `design/ui-mockup.html`: light/dark palettes and compact/comfortable
//! density applied to egui's style, plus the small painted widgets the browsing UI is built from.

use std::sync::Arc;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Galley, Id, Margin, Pos2, Rect, Response, Sense,
    Shadow, Stroke, TextStyle, Ui, Vec2,
    text::{LayoutJob, TextWrapping},
};

use crate::{
    fonts,
    settings::{Density, ThemeChoice},
};

/// Segoe MDL2 Assets code points (the full set the design uses; some are for upcoming views).
#[allow(dead_code)]
pub mod glyph {
    pub const BACK: char = '\u{E72B}';
    pub const FORWARD: char = '\u{E72A}';
    pub const UP: char = '\u{E74A}';
    pub const REFRESH: char = '\u{E72C}';
    pub const HOME: char = '\u{E80F}';
    pub const CHEVRON_RIGHT: char = '\u{E76C}';
    pub const CHEVRON_DOWN: char = '\u{E70D}';
    pub const CHEVRON_UP: char = '\u{E70E}';
    pub const SEARCH: char = '\u{E721}';
    pub const ADD: char = '\u{E710}';
    pub const CLOSE: char = '\u{E8BB}';
    pub const CUT: char = '\u{E8C6}';
    pub const COPY: char = '\u{E8C8}';
    pub const PASTE: char = '\u{E77F}';
    pub const RENAME: char = '\u{E8AC}';
    pub const DELETE: char = '\u{E74D}';
    pub const TERMINAL: char = '\u{E756}';
    pub const SORT: char = '\u{E8CB}';
    pub const VIEW: char = '\u{E8A9}';
    pub const PANE: char = '\u{E8A0}';
    pub const MORE: char = '\u{E712}';
    pub const HISTORY: char = '\u{E81C}';
    pub const STAR: char = '\u{E734}';
    pub const STAR_FILLED: char = '\u{E735}';
    pub const DESKTOP: char = '\u{E7F4}';
    pub const DOWNLOAD: char = '\u{E896}';
    pub const DOCUMENT: char = '\u{E8A5}';
    pub const PICTURE: char = '\u{EB9F}';
    pub const MUSIC: char = '\u{E8D6}';
    pub const VIDEO: char = '\u{E714}';
    pub const DRIVE: char = '\u{EDA2}';
    pub const NETWORK: char = '\u{E968}';
    pub const USB: char = '\u{E88E}';
    pub const DISC: char = '\u{E958}';
    pub const SETTINGS: char = '\u{E713}';
    pub const CHECK: char = '\u{E73E}';
    pub const FOLDER: char = '\u{E8B7}';
    pub const FOLDER_FILL: char = '\u{E8D5}';
    pub const NEW_FOLDER: char = '\u{E8F4}';
    pub const LINUX: char = '\u{E756}';
    pub const PC: char = '\u{E7F8}';
    pub const EJECT: char = '\u{F847}';
    pub const SPLIT: char = '\u{E8A1}';
    pub const WARNING: char = '\u{E7BA}';
    pub const INFO: char = '\u{E946}';
    pub const LIST: char = '\u{E8FD}';
    pub const GRID: char = '\u{F0E2}';
    pub const SHARE: char = '\u{E72D}';
    pub const ZIP: char = '\u{F012}';
    pub const STORAGE: char = '\u{EDA2}';
    pub const FILTER: char = '\u{E71C}';
    pub const PIN: char = '\u{E718}';
    pub const UNPIN: char = '\u{E77A}';
    pub const FREQUENT: char = '\u{E8D0}';
    pub const SELECT_ALL: char = '\u{E8B3}';
    pub const OPEN: char = '\u{E8E5}';
    pub const PROPERTIES: char = '\u{E946}';
    pub const SERVER: char = '\u{E977}';
    pub const GLOBE: char = '\u{E774}';
    pub const MAP_DRIVE: char = '\u{E8CE}';
    pub const DISCONNECT: char = '\u{E8CD}';
    pub const SIGN_IN: char = '\u{E8D7}';
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub canvas: Color32,
    pub chrome: Color32,
    pub surface: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub line: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub selected: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub folder: Color32,
    pub danger: Color32,
    pub warn: Color32,
    pub compressed: Color32,
    pub encrypted: Color32,
    /// Details-view row height.
    pub row: f32,
    pub side_row: f32,
    pub sidebar: f32,
    pub font: f32,
}

impl Theme {
    pub fn new(dark: bool, density: Density) -> Self {
        let (row, side_row, sidebar, font) = match density {
            Density::Compact => (36.0, 34.0, 218.0, 14.0),
            Density::Comfortable => (46.0, 39.0, 230.0, 15.0),
        };
        if dark {
            Self {
                dark,
                canvas: hex(0x14171d),
                chrome: hex(0x202329),
                surface: hex(0x191c22),
                text: hex(0xe3e6ed),
                muted: hex(0xa0a7b5),
                faint: hex(0x727b8a),
                line: hex(0x2c3038),
                hover: hex(0x262a32),
                pressed: hex(0x30353e),
                selected: hex(0x26374d),
                accent: hex(0x8bbaff),
                accent_soft: hex(0x2c3b50),
                folder: hex(0xe4b553),
                danger: hex(0xff7b72),
                warn: hex(0xe3b341),
                compressed: hex(0x8bbaff),
                encrypted: hex(0x7fd18b),
                row,
                side_row,
                sidebar,
                font,
            }
        } else {
            Self {
                dark,
                canvas: hex(0xeef0f3),
                chrome: hex(0xf5f6f8),
                surface: hex(0xffffff),
                text: hex(0x242832),
                muted: hex(0x687080),
                faint: hex(0x969dab),
                line: hex(0xe8eaee),
                hover: hex(0xf1f3f6),
                pressed: hex(0xe6e9ee),
                selected: hex(0xeaf2fe),
                accent: hex(0x2468c7),
                accent_soft: hex(0xe4edfa),
                folder: hex(0xd59820),
                danger: hex(0xc62828),
                warn: hex(0x9a6700),
                compressed: hex(0x1f5fd1),
                encrypted: hex(0x2e7d32),
                row,
                side_row,
                sidebar,
                font,
            }
        }
    }

    pub fn resolve(choice: ThemeChoice, density: Density) -> Self {
        let dark = match choice {
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
            ThemeChoice::System => system_dark(),
        };
        Self::new(dark, density)
    }

    /// The theme installed by [`Theme::install`] (light compact before that).
    pub fn get(ctx: &egui::Context) -> Self {
        ctx.data(|d| d.get_temp(Id::unique("myproject-theme")))
            .unwrap_or_else(|| Self::new(false, Density::Compact))
    }

    /// Text on an accent-filled background.
    pub fn on_accent(&self) -> Color32 {
        if self.dark {
            hex(0x0f1520)
        } else {
            Color32::WHITE
        }
    }

    pub fn small(&self) -> f32 {
        (self.font - 3.0).max(10.0)
    }

    pub fn label(&self) -> f32 {
        self.font - 1.5
    }

    pub fn install(self, ctx: &egui::Context) {
        let which = if self.dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        };
        let style = self.style(&ctx.style_of(which));
        ctx.set_theme(which);
        ctx.set_style_of(which, style);
        ctx.data_mut(|d| d.insert_temp(Id::unique("myproject-theme"), self));
    }

    fn style(&self, base: &egui::Style) -> egui::Style {
        let mut s = base.clone();
        let mut v = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        let r5 = CornerRadius::same(5);
        v.panel_fill = self.surface;
        v.window_fill = self.surface;
        v.extreme_bg_color = self.surface;
        v.text_edit_bg_color = Some(self.surface);
        v.faint_bg_color = self.hover;
        v.window_stroke = Stroke::new(1.0, self.line);
        v.window_corner_radius = CornerRadius::same(8);
        v.menu_corner_radius = CornerRadius::same(7);
        let shadow = if self.dark { 120 } else { 38 };
        v.window_shadow = Shadow {
            offset: [0, 8],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(shadow),
        };
        v.popup_shadow = Shadow {
            offset: [0, 4],
            blur: 14,
            spread: 0,
            color: Color32::from_black_alpha(shadow),
        };
        v.hyperlink_color = self.accent;
        v.warn_fg_color = self.warn;
        v.error_fg_color = self.danger;
        v.weak_text_color = Some(self.muted);
        v.selection.bg_fill = if self.dark {
            hex(0x35507a)
        } else {
            hex(0xc9dcf7)
        };
        v.selection.stroke = Stroke::new(1.0, self.accent);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = self.surface;
        w.noninteractive.weak_bg_fill = self.chrome;
        w.noninteractive.bg_stroke = Stroke::new(1.0, self.line);
        w.noninteractive.fg_stroke = Stroke::new(1.0, self.text);
        w.noninteractive.corner_radius = r5;
        w.inactive.bg_fill = self.chrome;
        w.inactive.weak_bg_fill = self.chrome;
        w.inactive.bg_stroke = Stroke::new(1.0, self.line);
        w.inactive.fg_stroke = Stroke::new(1.0, self.text);
        w.inactive.corner_radius = r5;
        w.hovered.bg_fill = self.pressed;
        w.hovered.weak_bg_fill = self.pressed;
        w.hovered.bg_stroke = Stroke::new(1.0, self.faint);
        w.hovered.fg_stroke = Stroke::new(1.5, self.text);
        w.hovered.corner_radius = r5;
        w.hovered.expansion = 0.0;
        w.active.bg_fill = self.accent_soft;
        w.active.weak_bg_fill = self.accent_soft;
        w.active.bg_stroke = Stroke::new(1.0, self.accent);
        w.active.fg_stroke = Stroke::new(2.0, self.text);
        w.active.corner_radius = r5;
        w.active.expansion = 0.0;
        w.open.bg_fill = self.hover;
        w.open.weak_bg_fill = self.hover;
        w.open.bg_stroke = Stroke::new(1.0, self.line);
        w.open.fg_stroke = Stroke::new(1.0, self.text);
        w.open.corner_radius = r5;
        s.visuals = v;

        let prop = egui::FontFamily::Proportional;
        s.text_styles = [
            (TextStyle::Small, FontId::new(self.small(), prop.clone())),
            (TextStyle::Body, FontId::new(self.font, prop.clone())),
            (TextStyle::Button, FontId::new(self.label(), prop.clone())),
            (TextStyle::Heading, FontId::new(20.0, fonts::semibold())),
            (
                TextStyle::Monospace,
                FontId::new(self.font - 1.0, egui::FontFamily::Monospace),
            ),
        ]
        .into();
        let sp = &mut s.spacing;
        sp.item_spacing = Vec2::new(8.0, 6.0);
        sp.button_padding = Vec2::new(10.0, 5.0);
        sp.interact_size.y = if self.font > 14.0 { 30.0 } else { 26.0 };
        sp.menu_margin = Margin::same(6);
        sp.window_margin = Margin::same(16);
        sp.icon_width = 16.0;
        sp.icon_width_inner = 9.0;
        sp.icon_spacing = 7.0;
        sp.combo_height = 320.0;
        s.interaction.selectable_labels = false;
        s
    }
}

/// Windows' "Choose your app mode" setting.
pub fn system_dark() -> bool {
    use windows::{
        Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        core::w,
    };
    let mut value = 1u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: the out-pointers reference live locals of the declared size.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    status.is_ok() && value == 0
}

// ---- painting helpers -----------------------------------------------------------------

pub fn icon_font(size: f32) -> FontId {
    FontId::new(size, fonts::icons())
}

pub fn paint_glyph(ui: &Ui, center: Pos2, g: char, size: f32, color: Color32) {
    if g == glyph::FOLDER_FILL {
        paint_folder_glyph(ui, center, size, color);
        return;
    }
    ui.painter()
        .text(center, Align2::CENTER_CENTER, g, icon_font(size), color);
}

/// A filled folder drawn as shapes: the font's folder glyph is too narrow at small sizes.
fn paint_folder_glyph(ui: &Ui, center: Pos2, size: f32, color: Color32) {
    let w = size * 1.1;
    let h = w * 0.78;
    let r = Rect::from_center_size(center, Vec2::new(w, h));
    let rad = (w * 0.1).clamp(1.5, 3.0);
    let k = |c: u8| (c as f32 * 0.75) as u8;
    let back = Color32::from_rgb(k(color.r()), k(color.g()), k(color.b()));
    let tab = Rect::from_min_size(r.min, Vec2::new(w * 0.42, h * 0.3));
    ui.painter().rect_filled(tab, rad, back);
    let body_back = Rect::from_min_max(Pos2::new(r.left(), r.top() + h * 0.12), r.max);
    ui.painter().rect_filled(body_back, rad, back);
    let front = Rect::from_min_max(Pos2::new(r.left(), r.top() + h * 0.26), r.max);
    ui.painter().rect_filled(front, rad, color);
}

/// Single-line text, truncated with an ellipsis to `max_width`.
pub fn galley(ui: &Ui, text: &str, font: FontId, color: Color32, max_width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(max_width.max(0.0));
    ui.painter().layout_job(job)
}

/// Paints truncated text vertically centered in `rect`, left or right aligned.
pub fn paint_text(
    ui: &Ui,
    rect: Rect,
    text: &str,
    font: FontId,
    color: Color32,
    right: bool,
) -> bool {
    let g = galley(ui, text, font, color, rect.width());
    let elided = g.elided;
    let x = if right {
        rect.right() - g.size().x
    } else {
        rect.left()
    };
    let pos = Pos2::new(x, rect.center().y - g.size().y / 2.0);
    ui.painter().galley(pos, g, color);
    elided
}

pub(crate) fn hover_fill(ui: &Ui, rect: Rect, resp: &Response, t: &Theme, radius: u8) {
    if resp.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, radius, t.pressed);
    } else if resp.hovered() {
        ui.painter().rect_filled(rect, radius, t.hover);
    }
}

/// A 32 × 32 borderless icon button (navigation row, command strip).
pub fn icon_button(ui: &mut Ui, g: char, enabled: bool) -> Response {
    icon_button_sized(ui, g, enabled, 32.0, 16.0)
}

pub fn icon_button_sized(ui: &mut Ui, g: char, enabled: bool, side: f32, size: f32) -> Response {
    let t = Theme::get(ui.ctx());
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), sense);
    if enabled {
        hover_fill(ui, rect, &resp, &t, 5);
    }
    let color = if enabled {
        t.text
    } else {
        t.faint.gamma_multiply(0.6)
    };
    paint_glyph(ui, rect.center(), g, size, color);
    resp
}

/// A borderless command with an optional icon, label and drop-down chevron.
pub fn command_button(
    ui: &mut Ui,
    g: Option<char>,
    label: &str,
    chevron: bool,
    on: bool,
    enabled: bool,
) -> Response {
    let t = Theme::get(ui.ctx());
    let font = FontId::proportional(t.label());
    let text_color = if !enabled {
        t.faint.gamma_multiply(0.6)
    } else if on {
        t.accent
    } else {
        t.text
    };
    let lab = galley(ui, label, font, text_color, f32::INFINITY);
    let mut w = 20.0 + lab.size().x;
    if g.is_some() {
        w += 16.0 + if label.is_empty() { 0.0 } else { 7.0 };
    }
    if chevron {
        w += 15.0;
    }
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 31.0), sense);
    if on {
        ui.painter().rect_filled(rect, 5, t.accent_soft);
    } else if enabled {
        hover_fill(ui, rect, &resp, &t, 5);
    }
    let mut x = rect.left() + 10.0;
    if let Some(g) = g {
        paint_glyph(ui, Pos2::new(x + 8.0, rect.center().y), g, 15.0, text_color);
        x += 16.0 + 7.0;
    }
    let y = rect.center().y - lab.size().y / 2.0;
    let lw = lab.size().x;
    ui.painter().galley(Pos2::new(x, y), lab, text_color);
    if chevron {
        paint_glyph(
            ui,
            Pos2::new(x + lw + 11.0, rect.center().y + 1.0),
            glyph::CHEVRON_DOWN,
            8.0,
            t.muted,
        );
    }
    resp
}

/// A thin vertical divider between command groups.
pub fn vsep(ui: &mut Ui) {
    let t = Theme::get(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(15.0, 19.0), Sense::hover());
    ui.painter()
        .vline(rect.center().x, rect.y_range(), Stroke::new(1.0, t.line));
}

/// A sidebar row: icon, label, optional right-aligned badge; the active row gets the accent bar.
pub fn side_item(ui: &mut Ui, g: char, label: &str, active: bool, badge: Option<&str>) -> Response {
    let t = Theme::get(ui.ctx());
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), t.side_row), Sense::click());
    let painter = ui.painter();
    if active {
        painter.rect_filled(rect, 5, t.accent_soft);
        let bar = Rect::from_center_size(
            Pos2::new(rect.left() + 1.5, rect.center().y),
            Vec2::new(3.0, 17.0),
        );
        painter.rect_filled(bar, 2, t.accent);
    } else {
        hover_fill(ui, rect, &resp, &t, 5);
    }
    let (fg, ic) = if active {
        (t.accent, t.accent)
    } else {
        (t.text, t.muted)
    };
    paint_glyph(
        ui,
        Pos2::new(rect.left() + 20.0, rect.center().y),
        g,
        16.0,
        ic,
    );
    let mut right = rect.right() - 10.0;
    if let Some(b) = badge {
        let bg = galley(ui, b, FontId::proportional(t.small() - 0.5), t.muted, 90.0);
        right -= bg.size().x;
        let pos = Pos2::new(right, rect.center().y - bg.size().y / 2.0);
        ui.painter().galley(pos, bg, t.muted);
        right -= 8.0;
    }
    let text_rect = Rect::from_x_y_ranges(rect.left() + 40.0..=right, rect.y_range());
    let elided = paint_text(
        ui,
        text_rect,
        label,
        FontId::proportional(t.font - 0.5),
        fg,
        false,
    );
    if elided {
        resp.on_hover_text(label)
    } else {
        resp
    }
}

/// A collapsible sidebar section heading; returns whether the section is open.
pub fn side_heading(ui: &mut Ui, label: &str) -> bool {
    let t = Theme::get(ui.ctx());
    let id = Id::unique(("side-heading", label));
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(true);
    ui.add_space(14.0);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
    let color = if resp.hovered() { t.text } else { t.muted };
    paint_text(
        ui,
        Rect::from_x_y_ranges(rect.left() + 12.0..=rect.right() - 30.0, rect.y_range()),
        label,
        FontId::new(t.small(), fonts::semibold()),
        color,
        false,
    );
    paint_glyph(
        ui,
        Pos2::new(rect.right() - 16.0, rect.center().y),
        if open {
            glyph::CHEVRON_DOWN
        } else {
            glyph::CHEVRON_RIGHT
        },
        9.0,
        t.faint,
    );
    if resp.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    ui.add_space(2.0);
    open
}

/// A 3 px capacity bar like the mockup's drive rows.
pub fn capacity_bar(ui: &mut Ui, used: f32, indent: f32) {
    let t = Theme::get(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 7.0), Sense::hover());
    let bar = Rect::from_x_y_ranges(
        rect.left() + indent..=rect.right() - 12.0,
        rect.center().y - 1.5..=rect.center().y + 1.5,
    );
    ui.painter().rect_filled(bar, 2, t.line);
    let mut fill = bar;
    fill.set_width(bar.width() * used.clamp(0.0, 1.0));
    let color = if used > 0.9 {
        t.danger
    } else {
        t.muted.gamma_multiply(0.8)
    };
    ui.painter().rect_filled(fill, 2, color);
}

/// Fallback artwork for files before (or without) the shell's icon: a small page with the
/// extension, tinted by file category.
pub fn paint_file_badge(ui: &Ui, rect: Rect, ext: &str, t: &Theme) {
    let color = match ext {
        "pdf" => hex(0xc26060),
        "zip" | "7z" | "rar" | "tar" | "gz" | "xz" | "bz2" | "zst" => hex(0x9a79b9),
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "heic" | "tif"
        | "tiff" => hex(0x479b83),
        "rs" | "c" | "h" | "cpp" | "hpp" | "cs" | "js" | "ts" | "tsx" | "jsx" | "py" | "go"
        | "java" | "json" | "toml" | "yaml" | "yml" | "xml" | "html" | "css" | "sh" | "ps1"
        | "bat" | "cmd" | "sql" => hex(0x648ec6),
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "mp4" | "mkv" | "avi" | "mov" | "webm" => {
            hex(0xc27a3c)
        }
        "exe" | "msi" | "dll" => hex(0x6c7a89),
        _ => t.muted,
    };
    let h = rect.height() * 0.92;
    let page = Rect::from_center_size(rect.center(), Vec2::new(h * 0.76, h));
    let fold = (h * 0.26).round();
    let (l, r, top, b) = (page.left(), page.right(), page.top(), page.bottom());
    let outline = vec![
        Pos2::new(l, top),
        Pos2::new(r - fold, top),
        Pos2::new(r, top + fold),
        Pos2::new(r, b),
        Pos2::new(l, b),
    ];
    let paper = if t.dark {
        hex(0x2b2f36)
    } else {
        Color32::WHITE
    };
    let edge = if t.dark { hex(0x5a606a) } else { hex(0xb9bec6) };
    ui.painter().add(egui::Shape::convex_polygon(
        outline,
        paper,
        Stroke::new(1.0, edge),
    ));
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(r - fold, top),
            Pos2::new(r - fold, top + fold),
            Pos2::new(r, top + fold),
        ],
        edge.gamma_multiply(0.45),
        Stroke::new(1.0, edge),
    ));
    let label: String = ext.chars().take(4).collect::<String>().to_uppercase();
    if !label.is_empty() {
        let fit = page.width() * 0.86 / (label.chars().count() as f32 * 0.66);
        let size = (rect.height() * 0.26).min(fit).clamp(6.0, 15.0);
        ui.painter().text(
            page.center() + Vec2::new(0.0, h * 0.1),
            Align2::CENTER_CENTER,
            label,
            FontId::new(size, fonts::semibold()),
            color,
        );
    } else {
        paint_glyph(
            ui,
            page.center(),
            glyph::DOCUMENT,
            rect.height() * 0.5,
            color,
        );
    }
}

/// Fallback folder artwork: the filled MDL2 folder in the theme's folder color.
pub fn paint_folder(ui: &Ui, rect: Rect, t: &Theme) {
    let w = rect.height().min(rect.width()) * 0.98;
    let h = w * 0.78;
    let r = Rect::from_center_size(rect.center(), Vec2::new(w, h));
    let rad = (w * 0.08).clamp(1.5, 4.0);
    let back = t.folder.gamma_multiply(if t.dark { 0.7 } else { 0.82 });
    let back = Color32::from_rgb(back.r(), back.g(), back.b());
    // Back sheet with the tab.
    let tab = Rect::from_min_size(r.min, Vec2::new(w * 0.42, h * 0.3));
    ui.painter().rect_filled(tab, rad, back);
    let body_back = Rect::from_min_max(Pos2::new(r.left(), r.top() + h * 0.12), r.max);
    ui.painter().rect_filled(body_back, rad, back);
    // Front sheet.
    let front = Rect::from_min_max(Pos2::new(r.left(), r.top() + h * 0.26), r.max);
    ui.painter().rect_filled(front, rad, t.folder);
}
