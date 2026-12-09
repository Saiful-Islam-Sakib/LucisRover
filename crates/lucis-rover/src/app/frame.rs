//! Eframe input/frame/exit pipeline with unchanged rendering order.

use super::App;
use crate::{
    services::listing_changes::PaneListing, settings::ViewMode, theme::Theme, ui::repaint::wake,
};
use eframe::egui::{self, Ui};
use lucis_rover_core::{pane::LoadState, path::is_page};
use std::time::Duration;

impl App {
    fn poll_indexers(&mut self) {
        let wake = wake(&self.ctx);
        let mut notices = self.index.configure(
            self.settings.index_enabled && !self.ops.quitting,
            self.settings.index_admin,
            &wake,
        );
        notices.extend(self.content.configure(
            self.settings.content_index && !self.ops.quitting,
            self.index.shared(),
            &self.settings.content_exclude,
            &wake,
        ));
        if !notices.is_empty() {
            self.notify(notices.join("\n"));
        }
    }

    fn begin_listing_caches(&mut self) {
        let panes: Vec<_> = self
            .visible_sides()
            .filter_map(|side| {
                let tab = self.navigation.sides[side].tabs.active();
                let path = tab.pane.current().filter(|path| !is_page(path))?;
                Some((
                    tab.view == ViewMode::Columns,
                    PaneListing {
                        tab: tab.id,
                        generation: if tab.pane.is_results() {
                            tab.search.listing_generation()
                        } else {
                            tab.pane.listing_generation()
                        },
                        path: path.to_path_buf(),
                    },
                ))
            })
            .collect();
        self.git.observe(panes.iter().map(|(_, pane)| pane));
        let mut notices = self.git.begin_frame();
        if self.settings.git_status {
            let wake = wake(&self.ctx);
            for (_, pane) in &panes {
                if let Err(error) = self.git.request(&pane.path, &wake) {
                    notices.push(error);
                }
            }
        }
        self.git.end_frame();
        self.tips.observe(panes.iter().map(|(_, pane)| pane));
        notices.extend(self.tips.begin_frame());
        self.snippets.observe(panes.iter().map(|(_, pane)| pane));
        notices.extend(self.snippets.begin_frame());
        self.plugins
            .columns
            .observe(panes.iter().map(|(_, pane)| pane));
        notices.extend(self.plugins.columns.begin_frame());
        self.icons.observe(panes.iter().map(|(_, pane)| pane));
        for details in &mut self.details {
            details.observe(panes.iter().map(|(_, pane)| pane));
        }
        notices.extend(self.tree.begin_frame(
            panes.iter().map(|(_, pane)| pane),
            self.settings.show_hidden,
            self.settings.show_protected,
            &wake(&self.ctx),
        ));
        if !notices.is_empty() {
            self.notify(notices.join("\n"));
        }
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
        let update = self.updater.poll();
        if update.failed && (self.ops.quitting || self.ops.confirm_quit) {
            self.cancel_quit();
        }
        for notice in update.notices {
            self.notify(notice);
        }
        if update.switched {
            self.restart_app();
        }
        crate::chrome::edge_resize(&ctx);
        let mut notices = self.poll_plugin_work();
        notices.extend(self.search.poll());
        notices.extend(self.poll_properties());
        notices.extend(self.poll_external_launches());
        notices.extend(self.poll_shell());
        notices.extend(self.poll_storage_actions());
        notices.extend(self.storage.poll_inventory());
        notices.extend(self.poll_drive_health());
        notices.extend(self.poll_network_connections());
        notices.extend(self.poll_network_reads());
        notices.extend(self.poll_components());
        notices.extend(self.poll_terminal());
        notices.extend(self.poll_program_requests());
        if !notices.is_empty() {
            self.notify(notices.join("\n"));
        }
        self.poll_places();
        self.begin_details_frame();
        self.poll_tree_children();
        self.poll_job_workers();
        self.poll_archive_workers();
        self.poll_indexers();
        self.drive_box_search();
        self.update_tabs();
        self.activate_side_under_pointer(&ctx);
        self.check_close(&ctx);
        self.handle_drops(&ctx);
        self.navigation.external_drag = ctx.input(|i| {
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
        self.overlay_keys(&ctx);
        self.update_title(&ctx);

        self.apply_settings(&ctx);
        self.begin_listing_caches();
        for error in self.icons.poll(&ctx) {
            self.notify(error);
        }
        self.navigation.drop_hover = None;
        let t = Theme::get(&ctx);
        crate::theme::paint_wallpaper(&ctx, &t);
        if t.liquid.is_some() {
            self.liquid_layout(ui, &t);
        } else {
            self.classic_layout(ui, &t);
        }
        self.column_cache.end_frame();
        self.end_details_frame();
        self.tips.end_frame();
        let snippet_notices = self.snippets.end_frame(&wake(&ctx));
        if !snippet_notices.is_empty() {
            self.notify(snippet_notices.join("\n"));
        }
        let plugin_notices = self.plugins.columns.end_frame(&wake(&ctx));
        if !plugin_notices.is_empty() {
            self.notify(plugin_notices.join("\n"));
        }
        self.show_overlays(&ctx);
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
        if self.snapshot.as_mut().is_some_and(|s| s.tick(&ctx)) {
            if self.file_diff_dirty() {
                self.ops.confirm_quit = true;
            } else {
                self.quit_cancelling_jobs();
            }
            ctx.request_repaint();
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
        if self.cloud.mounts_running() {
            eprintln!(
                "App exit bypassed cloud process completion; upload completion is unconfirmed and cached data was not removed."
            );
        }
        if self.updater.is_busy() {
            eprintln!(
                "App exit bypassed accepted update completion; update effects are unconfirmed."
            );
        }
        if self.terminal_busy() {
            eprintln!(
                "App exit bypassed terminal completion; owned shell/console cleanup is still pending."
            );
        }
        if self.restart_on_exit
            && let Err(e) = crate::update::spawn_launcher()
        {
            crate::win::show_error("Lucis Rover couldn't restart", &e.to_string());
        }
    }
}
