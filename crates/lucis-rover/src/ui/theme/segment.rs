//! Colours that tell partitions apart in a disk's bar and its table. Each is dark enough for
//! the bar's white labels in both themes.
use eframe::egui::Color32;

const COLORS: [u32; 8] = [
    0x2F6FD0, // blue
    0x8A4FC7, // purple
    0x0F7A65, // teal
    0xC2410C, // orange
    0xB0306A, // magenta
    0x4A7A1E, // green
    0x9A6A00, // ochre
    0x3B5BA5, // indigo
];

/// The colour of the `index`th partition on a disk; neighbours always differ.
pub(crate) fn color(index: usize) -> Color32 {
    let v = COLORS[index % COLORS.len()];
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{colors::contrast, contrast::TEXT};

    #[test]
    fn neighbours_differ_and_white_labels_stay_readable() {
        for i in 0..COLORS.len() {
            assert_ne!(color(i), color(i + 1));
            assert!(contrast(Color32::WHITE, color(i)) >= TEXT, "colour {i}");
        }
    }
}
