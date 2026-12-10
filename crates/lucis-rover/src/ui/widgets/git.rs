use egui::{Color32, Ui};
use lucis_rover_services::git::GitStatus;

use crate::theme::Theme;

fn color(status: GitStatus, t: &Theme) -> Color32 {
    let (dark, light) = match status {
        GitStatus::Modified => (0xE2C08D, 0x895503),
        GitStatus::Added => (0x81B88B, 0x587C0C),
        GitStatus::Untracked => (0x73C991, 0x007100),
        GitStatus::Deleted | GitStatus::Conflict => (0xE4676B, 0xAD0707),
        GitStatus::Renamed => (0x6CB6FF, 0x0062C4),
        GitStatus::Ignored => return t.faint,
    };
    let v: u32 = if t.dark { dark } else { light };
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Paints a status badge right-aligned at `right`; returns the width used. Folders get a dot,
/// files a letter; ignored items get nothing (their names are dimmed instead).
pub(crate) fn git_badge(
    ui: &Ui,
    right: f32,
    y: f32,
    st: Option<GitStatus>,
    is_dir: bool,
    t: &Theme,
) -> f32 {
    let Some(st) = st.filter(|s| *s != GitStatus::Ignored) else {
        return 0.0;
    };
    let c = color(st, t);
    if is_dir {
        return super::badge_dot(ui, right, y, 3.0, c.gamma_multiply(0.9));
    }
    super::letter_badge(ui, right, y, st.letter(), c, t)
}
