//! Font setup. Loading every system font (eframe's `system_fonts`) costs a lot of memory, so the
//! base set is Segoe UI (the Windows UI font) with egui's bundled fonts and Segoe UI Symbol as
//! fallbacks, Segoe UI Semibold for emphasis, and Segoe MDL2 Assets for icons. Script-specific
//! fallbacks (CJK, Hangul, Indic, Thai…) are loaded only once a name actually needs them.

use std::{path::PathBuf, sync::Arc};

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};

use crate::settings::{IconSet, UiFont};

struct Fallback {
    file: &'static str,
    ranges: &'static [(u32, u32)],
}

/// Font family for Segoe MDL2 Assets icon glyphs.
pub fn icons() -> FontFamily {
    FontFamily::Name("icons".into())
}

/// Segoe UI Semibold, for titles and emphasized labels.
pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

const FALLBACKS: &[Fallback] = &[
    Fallback {
        file: "malgun.ttf",
        ranges: &[(0x1100, 0x11FF), (0x3130, 0x318F), (0xAC00, 0xD7AF)],
    },
    Fallback {
        file: "msyh.ttc",
        ranges: &[
            (0x2E80, 0x9FFF),
            (0xF900, 0xFAFF),
            (0xFF00, 0xFFEF),
            (0x20000, 0x3FFFF),
        ],
    },
    Fallback {
        file: "Nirmala.ttc",
        ranges: &[(0x0900, 0x0DFF)],
    },
    Fallback {
        file: "LeelawUI.ttf",
        ranges: &[(0x0E00, 0x0EFF), (0x1780, 0x17FF)],
    },
    Fallback {
        file: "ebrima.ttf",
        ranges: &[(0x1200, 0x139F), (0x07C0, 0x07FF), (0x2D30, 0x2D7F)],
    },
];

pub struct Fonts {
    defs: FontDefinitions,
    /// Bit `i` set once `FALLBACKS[i]` was tried (loaded or missing).
    tried: u32,
    choice: (UiFont, IconSet),
}

fn font_path(file: &str) -> PathBuf {
    let windir = std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(windir).join("Fonts").join(file)
}

/// A regular-weight Nerd Font from the system or per-user font folder, preferring the
/// fixed-width ("Mono") variants.
fn nerd_font() -> Option<PathBuf> {
    let mut dirs = vec![font_path("")];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join(r"Microsoft\Windows\Fonts"));
    }
    let mut found: Vec<PathBuf> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let n = p
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            n.contains("nerdfont") && n.ends_with("-regular.ttf")
        })
        .collect();
    found.sort_by_key(|p| {
        let n = p.to_string_lossy().to_ascii_lowercase();
        (!n.contains("nerdfontmono"), !n.contains("nerdfont-"), n)
    });
    found.into_iter().next()
}

impl Fonts {
    pub fn install(ctx: &egui::Context) -> Self {
        let mut defs = FontDefinitions::default();
        let mut load = |name: &str, file: &str| match std::fs::read(font_path(file)) {
            Ok(bytes) => {
                defs.font_data
                    .insert(name.into(), Arc::new(FontData::from_owned(bytes)));
                true
            }
            Err(_) => false,
        };
        let ui = load("segoe-ui", "segoeui.ttf");
        let symbol = load("segoe-symbol", "seguisym.ttf");
        let semi = load("segoe-semibold", "seguisb.ttf");
        let mdl2 = load("segoe-mdl2", "segmdl2.ttf");
        // A real console font for the terminal (Windows 11 ships Cascadia; Consolas otherwise).
        let mono_font = ["CascadiaMono.ttf", "consola.ttf"]
            .into_iter()
            .find(|f| load("console-mono", f));
        // An installed Nerd Font supplies the powerline/icon glyphs that shell prompts use.
        let nerd = nerd_font()
            .and_then(|p| std::fs::read(p).ok())
            .map(|bytes| {
                defs.font_data
                    .insert("nerd-mono".into(), Arc::new(FontData::from_owned(bytes)));
            });
        let base = defs
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();
        let prop = defs.families.entry(FontFamily::Proportional).or_default();
        if ui {
            prop.insert(0, "segoe-ui".into());
        }
        if symbol {
            prop.insert(prop.len().min(2), "segoe-symbol".into());
        }
        let prop = prop.clone();
        if mono_font.is_some() {
            defs.families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, "console-mono".into());
        }
        if nerd.is_some() {
            let mono = defs.families.entry(FontFamily::Monospace).or_default();
            let at = usize::from(mono_font.is_some()).min(mono.len());
            mono.insert(at, "nerd-mono".into());
        }
        if symbol || ui {
            let mono = defs.families.entry(FontFamily::Monospace).or_default();
            for name in ["segoe-ui", "segoe-symbol"] {
                if prop.iter().any(|p| p == name) {
                    mono.push(name.into());
                }
            }
        }
        let mut semi_list = if semi {
            vec!["segoe-semibold".to_owned()]
        } else {
            Vec::new()
        };
        semi_list.extend(prop.iter().cloned());
        defs.families.insert(semibold(), semi_list);
        // Icon glyphs live in the private-use area; text fallbacks keep labels readable if the
        // icon font is missing (Windows 7/8 without MDL2).
        let mut icon_list = if mdl2 {
            vec!["segoe-mdl2".to_owned()]
        } else {
            Vec::new()
        };
        icon_list.extend(base);
        defs.families.insert(icons(), icon_list);
        ctx.set_fonts(defs.clone());
        Self {
            defs,
            tried: 0,
            choice: (UiFont::SegoeUi, IconSet::Classic),
        }
    }

    /// Switches the interface font and icon glyph set, falling back to Segoe UI / MDL2 when a
    /// font file is missing.
    pub fn set_choice(&mut self, ctx: &egui::Context, font: UiFont, icons: IconSet) {
        if self.choice == (font, icons) {
            return;
        }
        self.choice = (font, icons);
        let (regular, semi) = font.files();
        let icon_file = match icons {
            IconSet::Classic => "segmdl2.ttf",
            IconSet::Fluent => "SegoeIcons.ttf",
        };
        for (name, file, fallback) in [
            ("segoe-ui", regular, "segoeui.ttf"),
            ("segoe-semibold", semi, "seguisb.ttf"),
            ("segoe-mdl2", icon_file, "segmdl2.ttf"),
        ] {
            let bytes =
                std::fs::read(font_path(file)).or_else(|_| std::fs::read(font_path(fallback)));
            if let Ok(b) = bytes {
                self.defs
                    .font_data
                    .insert(name.into(), Arc::new(FontData::from_owned(b)));
            }
        }
        ctx.set_fonts(self.defs.clone());
    }

    /// Loads any script fallback `text` needs. Cheap for text that needs nothing new.
    pub fn ensure(&mut self, ctx: &egui::Context, text: &str) {
        if text.is_ascii() {
            return;
        }
        let mut changed = false;
        for c in text.chars() {
            let c = c as u32;
            if c < 0x0700 {
                continue;
            }
            for (i, fb) in FALLBACKS.iter().enumerate() {
                if self.tried & (1 << i) == 0
                    && fb.ranges.iter().any(|&(a, b)| (a..=b).contains(&c))
                {
                    self.tried |= 1 << i;
                    if let Ok(bytes) = std::fs::read(font_path(fb.file)) {
                        self.defs
                            .font_data
                            .insert(fb.file.into(), Arc::new(FontData::from_owned(bytes)));
                        for family in [FontFamily::Proportional, FontFamily::Monospace, semibold()]
                        {
                            self.defs
                                .families
                                .entry(family)
                                .or_default()
                                .push(fb.file.into());
                        }
                        changed = true;
                    }
                }
            }
        }
        if changed {
            ctx.set_fonts(self.defs.clone());
        }
    }
}
