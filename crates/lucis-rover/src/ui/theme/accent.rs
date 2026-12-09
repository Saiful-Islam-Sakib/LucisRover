//! Presentation conversion over read-only native appearance discovery.
#![forbid(unsafe_code)]

use egui::Color32;

pub use lucis_rover_platform::appearance::system_dark;

pub fn windows_accent() -> Option<Color32> {
    lucis_rover_platform::appearance::windows_accent().map(|[r, g, b]| Color32::from_rgb(r, g, b))
}
