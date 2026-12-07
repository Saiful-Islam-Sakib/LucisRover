use super::theme::{Theme, glyph};
use crate::services::places::KnownFolder;
use eframe::egui::{self, Ui};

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
