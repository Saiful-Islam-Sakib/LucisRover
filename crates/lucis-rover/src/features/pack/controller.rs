//! Application integration for the feature's bounded state and view outcomes.

use super::{state::PackDialog, view};
use crate::{
    app::App,
    jobs::What,
    zipjob::{Pack, pack_name},
};

impl App {
    pub(crate) fn compress_as(&mut self, s: usize) {
        let sources = self.selected_paths(s);
        let Some((dir, name)) = pack_name(&sources) else {
            self.notify("Select the files or folders to compress.");
            return;
        };
        let Ok(name) = name.into_string() else {
            self.notify(
                "The selected native filename cannot be represented in an archive. Rename it first.",
            );
            return;
        };
        self.features.pack = Some(PackDialog {
            sources,
            dir,
            name,
            pack: Pack {
                format: self.preferences.settings.pack_format,
                level: self.preferences.settings.pack_level,
                password: String::new(),
            },
            show_password: false,
            error: None,
            focus: true,
        });
    }

    pub(crate) fn pack_dialog(&mut self, ctx: &egui::Context) {
        let Some(d) = &mut self.features.pack else {
            return;
        };
        let outcome = view::show(ctx, d);
        if outcome.submit {
            let destination = d.destination();
            d.error = destination.as_ref().err().cloned();
            if let Ok(dest) = destination {
                let Some(d) = self.features.pack.take() else {
                    return;
                };
                self.preferences.settings.pack_format = d.pack.format;
                self.preferences.settings.pack_level = d.pack.level;
                self.spawn_zip(What::Compress {
                    sources: d.sources,
                    dest,
                    pack: d.pack,
                });
                return;
            }
        }
        if outcome.close {
            self.features.pack = None;
        }
    }
}
