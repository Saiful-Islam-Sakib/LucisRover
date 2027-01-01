//! Settings pages/appearance.

use super::super::widgets::{
    cards, choice, color_choice, color_picker, optional_toggle, row, row_below, section, shown,
    slider_row, toggle,
};
use crate::settings::{
    AccentSource, Backdrop, Density, FileIcons, FolderTint, GlassLevel, IconSet, Palette,
    RendererChoice, Settings, ThemeChoice, UiFont, Wallpaper,
};
use crate::theme::Theme;
use eframe::egui::{self, FontId, Sense, Stroke, Ui, Vec2};

/// Liquid Glass: preset, wallpaper, material sliders, Clear/Tinted and corner radius.
pub(in crate::features::settings) fn liquid_glass(ui: &mut Ui, s: &mut Settings, t: &Theme) {
    let before = s.glass;
    choice(
        ui,
        t,
        "Glass",
        "Floating translucent panels over a soft wallpaper. Presets set the sliders below; \
         Off is the classic flat look",
        &mut s.glass,
        &[
            (GlassLevel::Off, "Off"),
            (GlassLevel::Subtle, "Subtle"),
            (GlassLevel::Balanced, "Balanced"),
            (GlassLevel::Strong, "Strong"),
            (GlassLevel::Custom, "Custom"),
        ],
    );
    if s.glass != before
        && let Some([tr, fr, rim, sh]) = s.glass.preset()
    {
        s.glass_transparency = tr;
        s.glass_frost = fr;
        s.glass_rim = rim;
        s.glass_shadow = sh;
    }
    if s.glass == GlassLevel::Off {
        return;
    }
    wallpapers(ui, s, t);
    slider_row(
        ui,
        t,
        "Wallpaper brightness",
        "Dim or lighten the colors behind the glass",
        &mut s.wallpaper_brightness,
        30..=150,
        "%",
    );
    let mut custom = false;
    custom |= slider_row(
        ui,
        t,
        "Transparency",
        "How much of the wallpaper shows through panels",
        &mut s.glass_transparency,
        0..=100,
        "%",
    );
    custom |= slider_row(
        ui,
        t,
        "Frost",
        "A milky haze that softens what is behind the glass",
        &mut s.glass_frost,
        0..=100,
        "%",
    );
    custom |= slider_row(
        ui,
        t,
        "Edge highlight",
        "The light catching the rim of each panel",
        &mut s.glass_rim,
        0..=100,
        "%",
    );
    custom |= slider_row(
        ui,
        t,
        "Shadow depth",
        "How far panels seem to float above the wallpaper",
        &mut s.glass_shadow,
        0..=100,
        "%",
    );
    if custom {
        s.glass = GlassLevel::Custom;
    }
    choice(
        ui,
        t,
        "Glass style",
        "Clear shows the wallpaper as it is; Tinted colors the glass, like iOS",
        &mut s.glass_tinted,
        &[(false, "Clear"), (true, "Tinted")],
    );
    if s.glass_tinted {
        row_below(ui, t, "Tint color", "Pick a color or a preset", |ui| {
            color_picker(ui, t, &mut s.glass_tint);
        });
        slider_row(
            ui,
            t,
            "Tint strength",
            "How strongly the glass takes on the tint",
            &mut s.glass_tint_strength,
            0..=100,
            "%",
        );
    }
    slider_row(
        ui,
        t,
        "Corner radius",
        "Rounding of panels and dialogs; buttons and fields use half. Windows 11 uses 8 px",
        &mut s.corner_radius,
        0..=16,
        " px",
    );
}

/// Wallpaper swatches for Liquid Glass: the gradient with a small glass card on it.
pub(in crate::features::settings) fn wallpapers(ui: &mut Ui, s: &mut Settings, t: &Theme) {
    row(ui, t, "Wallpaper", "The colors behind the glass", |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        for w in Wallpaper::ALL {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(64.0, 44.0), Sense::click());
            let mut mesh = egui::Mesh::default();
            let n = 8;
            for j in 0..=n {
                for i in 0..=n {
                    let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
                    mesh.colored_vertex(
                        egui::pos2(
                            rect.left() + u * rect.width(),
                            rect.top() + v * rect.height(),
                        ),
                        crate::theme::wallpaper_shade(
                            w,
                            t.dark,
                            s.wallpaper_brightness as f32 / 100.0,
                            u,
                            v,
                        ),
                    );
                }
            }
            for j in 0..n {
                for i in 0..n {
                    let a = (j * (n + 1) + i) as u32;
                    let b = (n + 1) as u32;
                    mesh.add_triangle(a, a + 1, a + b);
                    mesh.add_triangle(a + 1, a + b + 1, a + b);
                }
            }
            let p = ui.painter().with_clip_rect(rect);
            p.add(egui::Shape::mesh(mesh));
            let stroke = if s.wallpaper == w {
                Stroke::new(2.0, t.accent)
            } else if resp.hovered() {
                Stroke::new(1.0, t.faint)
            } else {
                Stroke::new(1.0, t.line)
            };
            ui.painter()
                .rect_stroke(rect, 8, stroke, egui::StrokeKind::Outside);
            if resp
                .on_hover_text(w.label())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                s.wallpaper = w;
            }
        }
    });
}

/// Color-scheme swatches: a miniature window in each scheme's colors.
pub(in crate::features::settings) fn palettes(ui: &mut Ui, s: &mut Settings, t: &Theme) {
    let names: Vec<&str> = Palette::ALL.iter().map(|p| p.label()).collect();
    if !shown(ui, t, &format!("color scheme palette {}", names.join(" "))) {
        return;
    }
    let per_row = 4;
    let gap = 10.0;
    let w = ((ui.available_width() - gap * (per_row as f32 - 1.0)) / per_row as f32).max(90.0);
    for chunk in Palette::ALL.chunks(per_row) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &p in chunk {
                let pt = Theme::build(crate::theme::Look {
                    dark: t.dark,
                    density: Density::Compact,
                    palette: p,
                    accent: None,
                    folder: FolderTint::Classic,
                    opacity: 1.0,
                    gloss: s.gloss as f32 / 100.0,
                    backdrop: false,
                    simple_icons: false,
                    glass: crate::settings::GlassLevel::Off,
                    wallpaper: Default::default(),
                    tuning: Default::default(),
                });
                let sel = s.palette == p;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 86.0), Sense::click());
                let stroke = if sel {
                    Stroke::new(2.0, t.accent)
                } else if resp.hovered() {
                    Stroke::new(1.0, t.faint)
                } else {
                    Stroke::new(1.0, t.line)
                };
                let preview = egui::Rect::from_min_max(
                    rect.min + Vec2::splat(6.0),
                    egui::pos2(rect.right() - 6.0, rect.bottom() - 26.0),
                );
                let p_ = ui.painter();
                p_.rect_filled(rect, 8, t.card_fill());
                p_.rect_filled(preview, 5, pt.surface);
                let side = egui::Rect::from_min_max(
                    preview.min,
                    egui::pos2(preview.left() + preview.width() * 0.32, preview.bottom()),
                );
                p_.rect_filled(
                    side,
                    egui::CornerRadius {
                        nw: 5,
                        sw: 5,
                        ne: 0,
                        se: 0,
                    },
                    pt.chrome,
                );
                for i in 0..3 {
                    let y = preview.top() + 10.0 + i as f32 * 11.0;
                    let x0 = side.right() + 8.0;
                    let color = if i == 0 { pt.selected } else { pt.hover };
                    p_.rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(x0 - 3.0, y - 4.0),
                            egui::pos2(preview.right() - 6.0, y + 4.0),
                        ),
                        2,
                        color,
                    );
                    p_.rect_filled(
                        egui::Rect::from_min_size(egui::pos2(x0, y - 1.5), Vec2::new(24.0, 3.0)),
                        1,
                        pt.text.gamma_multiply(0.6),
                    );
                }
                p_.circle_filled(
                    egui::pos2(side.left() + 9.0, side.top() + 10.0),
                    3.5,
                    pt.accent,
                );
                p_.rect_filled(
                    egui::Rect::from_min_size(
                        egui::pos2(side.left() + 6.0, side.top() + 20.0),
                        Vec2::new(side.width() - 12.0, 3.0),
                    ),
                    1,
                    pt.muted.gamma_multiply(0.7),
                );
                p_.text(
                    egui::pos2(rect.left() + 10.0, rect.bottom() - 13.0),
                    egui::Align2::LEFT_CENTER,
                    p.label(),
                    FontId::proportional(t.small() + 0.5),
                    if sel { t.accent } else { t.text },
                );
                p_.rect_stroke(rect, 8, stroke, egui::StrokeKind::Inside);
                if resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    s.palette = p;
                }
            }
        });
        ui.add_space(4.0);
    }
}

// ---- pages ----------------------------------------------------------------------------

pub(in crate::features::settings) fn appearance(
    ui: &mut Ui,
    s: &mut Settings,
    t: &Theme,
    backdrop_active: bool,
    components: &crate::tools::State,
    wsl_ready: bool,
    wsl_status: &str,
) {
    section(ui, "Theme", t);
    cards(
        ui,
        t,
        &mut s.theme,
        &[
            (ThemeChoice::System, "System", "Follow Windows"),
            (ThemeChoice::Light, "Light", "Bright surfaces"),
            (ThemeChoice::Dark, "Dark", "Easy on the eyes"),
        ],
    );
    section(ui, "Color scheme", t);
    palettes(ui, s, t);
    section(ui, "Colors", t);
    // Each circle shows the colour it stands for in the current color scheme.
    let scheme = |folder| {
        Theme::build(crate::theme::Look {
            dark: t.dark,
            density: Density::Compact,
            palette: s.palette,
            accent: None,
            folder,
            opacity: 1.0,
            gloss: 0.0,
            backdrop: false,
            simple_icons: false,
            glass: GlassLevel::Off,
            wallpaper: Default::default(),
            tuning: Default::default(),
        })
    };
    let (classic, neutral) = (scheme(FolderTint::Classic), scheme(FolderTint::Neutral));
    let windows = Theme::accent_of(s, AccentSource::Windows);
    let windows_label = if windows.is_some() {
        "Windows accent"
    } else {
        "Windows accent (not available)"
    };
    let custom = Theme::accent_of(s, AccentSource::Custom).unwrap_or(t.accent);
    color_choice(
        ui,
        t,
        "Accent color",
        "Highlights, selection and the active item",
        &mut s.accent,
        &[
            (AccentSource::Palette, classic.accent, "From color scheme"),
            (
                AccentSource::Windows,
                windows.unwrap_or(t.faint),
                windows_label,
            ),
            (AccentSource::Custom, custom, "Custom"),
        ],
    );
    if s.accent == AccentSource::Custom {
        row_below(ui, t, "Custom accent", "Pick a color or a preset", |ui| {
            color_picker(ui, t, &mut s.accent_color);
        });
    }
    color_choice(
        ui,
        t,
        "Folder color",
        "Color of folder icons",
        &mut s.folder_tint,
        &[
            (FolderTint::Classic, classic.folder, "Classic yellow"),
            (FolderTint::Accent, t.accent, "Accent color"),
            (FolderTint::Neutral, neutral.folder, "Neutral gray"),
        ],
    );
    section(ui, "Liquid Glass", t);
    liquid_glass(ui, s, t);
    section(ui, "Window", t);
    choice(
        ui,
        t,
        "Backdrop material",
        if s.backdrop != Backdrop::None && !backdrop_active {
            "Not available: needs Windows 11 version 22H2 or later"
        } else {
            "Let the desktop's colors tint the tab bar and sidebar (Windows 11)"
        },
        &mut s.backdrop,
        &[
            (Backdrop::None, "None"),
            (Backdrop::Mica, "Mica"),
            (Backdrop::MicaAlt, "Mica Alt"),
            (Backdrop::Acrylic, "Acrylic"),
        ],
    );
    choice(
        ui,
        t,
        "Graphics renderer",
        "Automatic uses low-memory OpenGL normally and DirectX 12 in Windows Sandbox or Remote Desktop; applies after restart",
        &mut s.renderer,
        &[
            (RendererChoice::Automatic, "Automatic"),
            (RendererChoice::OpenGl, "OpenGL"),
            (RendererChoice::DirectX12, "DirectX 12"),
        ],
    );
    row(
        ui,
        t,
        "Background opacity",
        "See the desktop or backdrop through the window; text stays solid",
        |ui| {
            crate::ui::widgets::slider(ui, t, &mut s.opacity, 50..=100, |v| format!("{v}%"));
        },
    );
    row(
        ui,
        t,
        "Gloss",
        "Glass menus and popups plus a sheen on selections, buttons and tabs; 0% is matte",
        |ui| {
            crate::ui::widgets::slider(ui, t, &mut s.gloss, 0..=100, |v| format!("{v}%"));
        },
    );
    section(ui, "Text and icons", t);
    let fonts: Vec<(UiFont, &str)> = UiFont::ALL.iter().map(|f| (*f, f.label())).collect();
    choice(ui, t, "Font", "Interface font", &mut s.font, &fonts);
    choice(
        ui,
        t,
        "Interface scale",
        "Make the whole interface larger or smaller",
        &mut s.ui_scale,
        &[
            (80, "80%"),
            (90, "90%"),
            (100, "100%"),
            (110, "110%"),
            (125, "125%"),
            (150, "150%"),
            (175, "175%"),
        ],
    );
    cards(
        ui,
        t,
        &mut s.density,
        &[
            (Density::Compact, "Compact", "More rows on screen"),
            (
                Density::Comfortable,
                "Comfortable",
                "Larger targets and text",
            ),
        ],
    );
    choice(
        ui,
        t,
        "Toolbar icons",
        "Glyph style for commands and the sidebar",
        &mut s.icon_set,
        &[
            (IconSet::Classic, "Classic (MDL2)"),
            (IconSet::Fluent, "Fluent (Windows 11)"),
        ],
    );
    choice(
        ui,
        t,
        "File icons",
        "Simple icons look uniform; thumbnails still show",
        &mut s.file_icons,
        &[
            (FileIcons::System, "Windows icons"),
            (FileIcons::Simple, "Simple"),
        ],
    );
    section(ui, "Panes", t);
    toggle(
        ui,
        t,
        "Details pane",
        "Show metadata and a preview of the selected item on the right (Alt+Shift+P)",
        &mut s.details_pane,
    );
    toggle(
        ui,
        t,
        "Full path in title bar",
        "Show the whole folder path in the window title",
        &mut s.full_path_title,
    );
    toggle(
        ui,
        t,
        "Drive letter before name",
        "Show \"C: Windows\" instead of \"Windows (C:)\" in the sidebar",
        &mut s.drive_letter_first,
    );
    section(ui, "Sidebar", t);
    toggle(
        ui,
        t,
        "Bookmarks",
        "Folders and files you saved with the star (Ctrl+D)",
        &mut s.side_bookmarks,
    );
    toggle(
        ui,
        t,
        "Quick access",
        "Home, Desktop, Documents and the other user folders",
        &mut s.side_quick,
    );
    toggle(
        ui,
        t,
        "Frequent",
        "Folders you open often (stops tracking visits when off)",
        &mut s.frequent_folders,
    );
    toggle(
        ui,
        t,
        "Recent",
        "Folders you opened recently",
        &mut s.side_recent,
    );
    toggle(ui, t, "Tags", "Colour and custom tags", &mut s.side_tags);
    let cloud_ready = crate::tools::Comp::CLOUD
        .into_iter()
        .all(|component| crate::tools::ready(components, component));
    toggle(
        ui,
        t,
        "Cloud sidebar section",
        "Show configured cloud connections in the sidebar",
        &mut s.side_cloud,
    );
    optional_toggle(
        ui,
        t,
        "Cloud connections",
        "Allow new connections and startup auto-connect; existing mounts stay connected when off",
        &mut s.cloud_enabled,
        cloud_ready,
        "Install or recheck rclone and WinFsp in Settings › Components.",
    );
    toggle(
        ui,
        t,
        "Keep cloud drives connected after closing",
        "Drives stay available to other programs and keep uploading; Lucis Rover takes them back when it starts. Off: closing disconnects them first.",
        &mut s.cloud_keep_connected,
    );
    toggle(
        ui,
        t,
        "Workspaces",
        "Saved sets of tabs (shown once you save one)",
        &mut s.side_workspaces,
    );
    let linux_ready = crate::tools::ready(components, crate::tools::Comp::Wsl) && wsl_ready;
    optional_toggle(
        ui,
        t,
        "Linux",
        "Show detected WSL distributions in the sidebar only",
        &mut s.side_linux,
        linux_ready,
        wsl_status,
    );
}
