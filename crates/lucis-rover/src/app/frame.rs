//! Eframe input/frame/exit pipeline with unchanged rendering order.

use super::App;
use crate::{services::listing_changes::PaneListing, settings::ViewMode, theme::Theme};
use eframe::egui::{self, Ui};
use lucis_rover_core::{pane::LoadState, path::is_page};
use std::time::Duration;

impl App {
    fn begin_listing_caches(&mut self) {
        let panes: Vec<_> = self
            .visible_sides()
            .filter_map(|side| {
                let tab = self.sides[side].tabs.active();
                let path = tab.pane.current().filter(|path| !is_page(path))?;
                Some((
                    tab.view == ViewMode::Columns,
                    PaneListing {
                        tab: tab.id,
                        generation: tab.pane.listing_generation(),
                        path: path.to_path_buf(),
                    },
                ))
            })
            .collect();
        self.icons.observe(panes.iter().map(|(_, pane)| pane));
        let columns: Vec<_> = panes
            .into_iter()
            .filter_map(|(columns, pane)| columns.then_some(pane))
            .collect();
        self.column_cache.begin_frame(&columns);
    }
}

impl eframe::App for App {
    /// Transparent so a backdrop material or reduced opacity can show through the panels.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        crate::update::frame_drawn();
        if let Some(n) = self.updater.take_notice() {
            self.notify(n);
        }
        crate::chrome::edge_resize(&ctx);
        self.drain_messages();
        self.poll_job_workers();
        self.poll_archive_workers();
        self.drive_box_search();
        self.update_tabs();
        self.activate_side_under_pointer(&ctx);
        self.check_close(&ctx);
        self.handle_drops(&ctx);
        self.external_drag = ctx.input(|i| {
            (!i.raw.hovered_files.is_empty()).then(|| {
                i.raw
                    .hovered_files
                    .iter()
                    .filter_map(|f| f.path.clone())
                    .collect()
            })
        });
        self.watch_devices(&ctx);
        self.pump_queue();
        self.compare_tick();
        self.folder_sizes_tick(&ctx);
        self.cloud_tick();
        if self.ops.modal_open()
            || self.network.modal_open()
            || self.cloud.modal_open()
            || self.plugins.modal_open()
            || self.batch.is_some()
            || self.dups.is_some()
            || self.file_diff.is_some()
            || self.checksums.is_some()
            || self.pack.is_some()
            || self.search_folders.dialog.is_some()
            || self.group_rename.is_some()
            || self.props.is_some()
            || self.compare.as_ref().is_some_and(|c| c.window)
            || self.tag_editor.is_some()
            || self.ws_dialog.is_some()
            || self.shortcut_edit.capturing.is_some()
        {
            // Dialogs own the keyboard.
        } else if self.palette.is_some() {
            self.palette_keys(&ctx);
        } else if self.term_open && self.term_focused {
            // The terminal panel reads the keyboard itself.
        } else {
            self.handle_keys(&ctx);
        }
        self.update_title(&ctx);

        self.apply_settings(&ctx);
        self.begin_listing_caches();
        for error in self.icons.poll(&ctx) {
            self.notify(error);
        }
        self.drop_hover = None;
        let t = Theme::get(&ctx);
        crate::theme::paint_wallpaper(&ctx, &t);
        if t.liquid.is_some() {
            self.liquid_layout(ui, &t);
        } else {
            self.classic_layout(ui, &t);
        }
        self.column_cache.end_frame();
        self.bookmark_popup(&ctx);
        self.settings_window(&ctx);
        self.storage_window(&ctx);
        self.drive_health_window(&ctx);
        self.network_dialogs(&ctx);
        self.cloud_dialogs(&ctx);
        self.plugin_dialogs(&ctx);
        self.batch_rename_window(&ctx);
        self.dups_window(&ctx);
        self.disk_usage_window(&ctx);
        self.compare_window(&ctx);
        self.file_diff_window(&ctx);
        self.checksums_window(&ctx);
        self.pack_dialog(&ctx);
        self.search_folder_dialog(&ctx);
        self.group_rename_dialog(&ctx);
        self.props_window(&ctx);
        self.tag_editor_window(&ctx);
        self.ws_dialog_window(&ctx);
        self.preview_window(&ctx);
        self.archive_window(&ctx);
        self.palette_window(&ctx);
        self.ops_dialogs(&ctx);
        self.finish_quit();
        self.toast(&ctx);
        self.update_item_drag(&ctx);
        self.external_drag_badge(&ctx);
        crate::theme::glass_pass(&ctx);

        let loading = self
            .visible_sides()
            .any(|s| matches!(self.pane(s).state(), LoadState::Loading));
        if loading {
            ctx.request_repaint_after(Duration::from_millis(150));
        } else if self.ops.busy() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        for error in self.icons.flush(&ctx) {
            self.notify(error);
        }
        self.save_session(false);
        if let Some(s) = &mut self.snapshot {
            s.tick(&ctx);
        }
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        crate::keyhook::inject(ctx, raw);
        if let Some(s) = &mut self.snapshot {
            s.inject(raw);
        } else {
            crate::dragdrop::track_external_drag(ctx, raw);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_session(true);
        self.cloud.svc.shutdown();
        if self.restart_on_exit
            && let Err(e) = crate::update::spawn_launcher()
        {
            crate::win::show_error("Lucis Rover couldn't restart", &e.to_string());
        }
    }
}
