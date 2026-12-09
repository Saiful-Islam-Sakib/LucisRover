//! Application integration for the feature's bounded state and view outcomes.

use super::{
    state::*,
    view::{self, Act},
};
use crate::{
    app::App,
    checksum::{self, Algo},
    ui::repaint::wake,
};
use std::path::PathBuf;

impl App {
    /// "Checksums…": the selected files, or the files named in a selected checksum list.
    pub(crate) fn open_checksums(&mut self, s: usize) {
        let paths: Vec<PathBuf> = self
            .pane(s)
            .selected_entries()
            .filter(|e| !e.is_dir)
            .map(|e| e.path.clone())
            .collect();
        if paths.is_empty() {
            self.notify("Select one or more files to calculate checksums.");
            return;
        }
        let mut on = [false; 6];
        for a in Algo::ALL {
            on[a.index()] = self
                .preferences
                .settings
                .checksum_algos
                .iter()
                .any(|n| n == a.name());
        }
        if !on.contains(&true) {
            on[Algo::Sha256.index()] = true;
        }
        if let [list] = paths.as_slice()
            && checksum::is_list(list)
        {
            match checksum::read_list(list) {
                Ok(entries) if !entries.is_empty() => {
                    let rows = entries
                        .into_iter()
                        .map(|(p, a, h)| Row::new(p, Some((a, h))))
                        .collect();
                    self.features.checksums = Some(Checksums::new(
                        rows,
                        [false; 6],
                        Some(list.clone()),
                        &wake(&self.ctx),
                    ));
                    return;
                }
                Ok(_) => {}
                Err(e) => {
                    self.notify(format!("Couldn't read the checksum list: {e}"));
                    return;
                }
            }
        }
        let rows = paths.into_iter().map(|p| Row::new(p, None)).collect();
        self.features.checksums = Some(Checksums::new(rows, on, None, &wake(&self.ctx)));
    }

    pub(crate) fn checksums_window(&mut self, ctx: &egui::Context) {
        let Some(c) = &mut self.features.checksums else {
            return;
        };
        let Some(act) = view::show(ctx, c) else {
            return;
        };

        match act {
            Act::Toggle(a) => {
                c.on[a.index()] = !c.on[a.index()];
                if c.list.is_none() {
                    self.preferences.settings.checksum_algos =
                        c.algos().iter().map(|a| a.name().to_owned()).collect();
                }
                c.start(&wake(ctx));
            }
            Act::Cancel => c.cancel(),
            Act::Save(a) => c.save(a),
            Act::CopyAll => {
                ctx.copy_text(c.all_text());
                c.status = Some("Copied".to_owned());
            }
            Act::Close => self.features.checksums = None,
        }
    }
}
