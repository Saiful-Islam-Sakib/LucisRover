//! Font setup. Loading every system font (eframe's `system_fonts`) costs a lot of memory, so the
//! base set is egui's bundled fonts plus Segoe UI / Segoe UI Symbol, and script-specific fallbacks
//! (CJK, Hangul, Indic, Thai…) are loaded only once a name actually needs them.

use std::{path::PathBuf, sync::Arc};

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};

struct Fallback {
    file: &'static str,
    ranges: &'static [(u32, u32)],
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
}

fn font_path(file: &str) -> PathBuf {
    let windir = std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(windir).join("Fonts").join(file)
}

impl Fonts {
    pub fn install(ctx: &egui::Context) -> Self {
        let mut defs = FontDefinitions::default();
        // After egui's primary font, before its emoji fonts: Windows' own glyphs look native.
        for (name, file) in [
            ("segoe-ui", "segoeui.ttf"),
            ("segoe-symbol", "seguisym.ttf"),
        ]
        .into_iter()
        {
            if let Ok(bytes) = std::fs::read(font_path(file)) {
                defs.font_data
                    .insert(name.into(), Arc::new(FontData::from_owned(bytes)));
                let proportional = defs.families.entry(FontFamily::Proportional).or_default();
                if name == "segoe-ui" {
                    proportional.insert(0, name.into());
                } else {
                    proportional.insert(1.min(proportional.len()), name.into());
                }
            }
        }
        ctx.set_fonts(defs.clone());
        Self { defs, tried: 0 }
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
                        for family in [FontFamily::Proportional, FontFamily::Monospace] {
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
