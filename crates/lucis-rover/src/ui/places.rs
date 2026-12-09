use super::theme::{Theme, glyph};
use crate::services::places::KnownFolder;
use eframe::egui::{self, Ui};
use std::path::Path;

pub(crate) fn wsl_caption(path: &Path) -> String {
    lucis_rover_core::path::wsl_location(path)
        .map(|(distribution, _)| distribution)
        .unwrap_or_else(|| lucis_rover_core::path::display_path(path))
}

pub(crate) fn known_folder(kind: KnownFolder) -> (&'static str, char) {
    match kind {
        KnownFolder::Home => ("Home", glyph::HOME),
        KnownFolder::Desktop => ("Desktop", glyph::DESKTOP),
        KnownFolder::Documents => ("Documents", glyph::DOCUMENT),
        KnownFolder::Downloads => ("Downloads", glyph::DOWNLOAD),
        KnownFolder::Pictures => ("Pictures", glyph::PICTURE),
        KnownFolder::Music => ("Music", glyph::MUSIC),
        KnownFolder::Videos => ("Videos", glyph::VIDEO),
    }
}

pub(crate) fn error(ui: &mut Ui, detail: &str) -> bool {
    let t = Theme::get(ui.ctx());
    ui.vertical(|ui| {
        ui.add(
            egui::Label::new(
                egui::RichText::new("Couldn't load locations")
                    .size(t.small())
                    .color(ui.visuals().error_fg_color),
            )
            .truncate(),
        )
        .on_hover_text(detail);
        ui.small_button("Retry").clicked()
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unc_wsl_distribution_roots_have_visible_captions() {
        for root in [
            r"\\wsl.localhost\Ubuntu-24.04",
            r"\\wsl.localhost\Ubuntu-24.04\",
            r"\\wsl$\Ubuntu-24.04",
            r"\\?\UNC\WSL.LOCALHOST\Ubuntu-24.04",
        ] {
            assert_eq!(wsl_caption(Path::new(root)), "Ubuntu-24.04", "{root}");
        }
    }
}
