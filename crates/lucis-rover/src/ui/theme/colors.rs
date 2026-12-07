//! Shared colour operations and readable accent adjustment.

use egui::Color32;

pub(super) const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Linear blend from `a` to `b`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

pub(super) fn luminance(c: Color32) -> f32 {
    let f = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
}

/// Lightens (dark theme) or darkens (light theme) an accent until it reads well as text.
pub fn readable_accent(c: Color32, dark: bool) -> Color32 {
    let (target, toward) = if dark {
        (0.30, Color32::WHITE)
    } else {
        (0.20, Color32::BLACK)
    };
    let ok = |c: Color32| {
        if dark {
            luminance(c) >= target
        } else {
            luminance(c) <= target
        }
    };
    let mut t = 0.0;
    let mut out = c;
    while !ok(out) && t < 1.0 {
        t += 0.05;
        out = mix(c, toward, t);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_are_adjusted_for_contrast() {
        let gray = Color32::from_rgb(0x4c, 0x4a, 0x48);
        assert!(luminance(readable_accent(gray, true)) >= 0.30);
        let yellow = Color32::from_rgb(0xff, 0xee, 0x00);
        assert!(luminance(readable_accent(yellow, false)) <= 0.20);
        // Already readable colors are left alone.
        let blue = Color32::from_rgb(0x8b, 0xba, 0xff);
        assert_eq!(readable_accent(blue, true), blue);
    }
}
