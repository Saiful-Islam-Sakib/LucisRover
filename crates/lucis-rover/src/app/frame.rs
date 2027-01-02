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
        let mut notices = self.services.index.configure(
            self.preferences.settings.index_enabled && !self.features.ops.quitting,
            self.preferences.settings.index_admin,
            &wake,
        );
        notices.extend(self.services.content.configure(
            self.preferences.settings.content_index && !self.features.ops.quitting,
            self.services.index.shared(),
            &self.preferences.settings.content_exclude,
            &wake,
        ));
        if !notices.is_empty() {
            self.notify(notices.join("\n"));
        }
    }

    fn begin_listing_caches(&mut self) {
        let shown = self
            .visible_sides()
            .map(|side| &self.navigation.sides[side]);
        // Every window's listings, so caches keep what each one shows.
        let others = self.windows.sides();
        let panes: Vec<_> = shown
            .chain(others)
            .filter_map(|side| {
                let tab = side.tabs.active();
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
        self.services
            .git
            .observe(panes.iter().map(|(_, pane)| pane));
        let mut notices = self.services.git.begin_frame();
        if self.preferences.settings.git_status
            && crate::tools::ready(&self.services.components.state, crate::tools::Comp::Git)
        {
            let wake = wake(&self.ctx);
            for (_, pane) in &panes {
                if let Err(error) = self.services.git.request(&pane.path, &wake) {
                    notices.push(error);
                }
            }
        }
        self.services.git.end_frame();
        self.services
            .tips
            .observe(panes.iter().map(|(_, pane)| pane));
        notices.extend(self.services.tips.begin_frame());
        self.services
            .snippets
            .observe(panes.iter().map(|(_, pane)| pane));
        notices.extend(self.services.snippets.begin_frame());
        self.features
            .plugins
            .columns
            .observe(panes.iter().map(|(_, pane)| pane));
        notices.extend(self.features.plugins.columns.begin_frame());
        self.services
            .icons
            .observe(panes.iter().map(|(_, pane)| pane));
        for details in &mut self.services.details {
            details.observe(panes.iter().map(|(_, pane)| pane));
        }
        notices.extend(self.services.tree.begin_frame(
            panes.iter().map(|(_, pane)| pane),
            self.preferences.settings.show_hidden,
            self.preferences.settings.show_protected,
            &wake(&self.ctx),
        ));
        if !notices.is_empty() {
            self.notify(notices.join("\n"));
        }
        let columns: Vec<_> = panes
            .into_iter()
            .filter_map(|(columns, pane)| columns.then_some(pane))
            .collect();
        self.services.column_cache.begin_frame(&columns);
    }
}

impl App {
    /// One file-manager window's frame: `window` is `None` for the main window. Returns
    /// whether its visible listings are still loading.
    pub(super) fn window_frame(&mut self, ui: &mut Ui, window: Option<egui::ViewportId>) -> bool {
        let ctx = ui.ctx().clone();
        self.windows.routing.drawing(Some(window.into()));
        crate::chrome::edge_resize(&ctx);
        self.activate_side_under_pointer(&ctx);
        if window.is_none() {
            if ctx.input(|i| i.viewport().focused == Some(true)) {
                self.main_window_focused();
            }
            self.check_close(&ctx);
        }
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
        self.overlay_keys(&ctx);
        self.update_title(&ctx);
        self.navigation.drop_hover = None;
        let t = Theme::get(&ctx);
        crate::theme::paint_wallpaper(&ctx, &t);
        if t.liquid.is_some() {
            self.liquid_layout(ui, &t);
        } else {
            self.classic_layout(ui, &t);
        }
        // A dialog this window's actions just opened stays in this window.
        let open = self.dialogs_open();
        self.windows.routing.dialogs_open(open, None);
        if self.draws_shared(window) {
            self.update_activity(&ctx);
            self.show_overlays(&ctx);
        }
        if self.draws_toast(window) {
            self.toast(&ctx);
        }
        self.update_item_drag(&ctx);
        self.external_drag_badge(&ctx);
        crate::theme::glass_pass(&ctx);
        let loading = self.visible_sides().any(|s| {
            self.pane(s).is_listing()
                || self.navigation.sides[s]
                    .tabs
                    .active()
                    .archive
                    .as_ref()
                    .is_some_and(|archive| archive.loading())
        });
        if loading {
            ctx.request_repaint_after(Duration::from_millis(150));
        } else if self.features.ops.busy() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        self.windows.routing.drawing(None);
        loading
    }
}

impl eframe::App for App {
    /// Transparent so a backdrop material or reduced opacity can show through the panels.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        match crate::update::frame_drawn() {
            Ok(None) => {}
            Ok(Some(notice)) => self.notify(notice),
            Err(issue) => self.services.updater.report_health_issue(issue),
        }
        // After frame_drawn, so the launcher doesn't treat the deliberate crash as a bad version.
        if crate::crash::test_panic_requested() {
            panic!("Deliberate panic requested by LUCIS_ROVER_TEST_PANIC");
        }
        self.poll_configuration();
        let update = self.services.updater.poll();
        if update.failed && (self.features.ops.quitting || self.features.ops.confirm_quit) {
            self.cancel_quit();
        }
        for notice in update.notices {
            self.notify(notice);
        }
        if update.switched {
            self.restart_app();
        }
        let mut notices = self.poll_plugin_work();
        notices.extend(self.features.search.poll());
        self.show_search_results();
        notices.extend(self.poll_properties());
        notices.extend(self.poll_external_launches());
        notices.extend(self.poll_shell());
        notices.extend(self.poll_storage_actions());
        notices.extend(self.features.storage.poll_inventory());
        self.recheck_linux_mounts();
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
        self.watch_devices(&ctx);
        self.pump_queue();
        self.compare_tick();
        self.folder_sizes_tick(&ctx);
        self.cloud_tick();
        self.poll_log_maintenance();
        self.poll_instance();
        self.apply_settings(&ctx);
        self.drive_box_search();
        self.update_tabs();
        self.each_extra_window(|app| {
            app.drive_box_search();
            app.update_tabs();
        });
        self.begin_listing_caches();
        for error in self.services.icons.poll(&ctx) {
            self.notify(error);
        }
        // Dialogs background work opened go to the window that started it.
        let open = self.dialogs_open();
        let asking = self.features.ops.asking_window();
        self.windows.routing.dialogs_open(open, asking);
        let loading = self.window_frame(ui, None);
        self.track_main_window(&ctx);
        self.draw_windows(&ctx);
        self.finish_quit();
        self.services.column_cache.end_frame();
        self.end_details_frame();
        self.services.tips.end_frame();
        let snippet_notices = self.services.snippets.end_frame(&wake(&ctx));
        if !snippet_notices.is_empty() {
            self.notify(snippet_notices.join("\n"));
        }
        let plugin_notices = self.features.plugins.columns.end_frame(&wake(&ctx));
        if !plugin_notices.is_empty() {
            self.notify(plugin_notices.join("\n"));
        }
        for error in self.services.icons.flush(&ctx) {
            self.notify(error);
        }
        self.save_session(false);
        crate::keyhook::discard_keys();
        let busy = loading || self.services.icons.busy() || self.features.preview.loading();
        let scene = if self.presentation.settings_open && self.presentation.settings_about {
            crate::snapshot::Scene::About
        } else if self.presentation.settings_open {
            crate::snapshot::Scene::Settings
        } else if let Some(palette) = &self.presentation.palette {
            match palette.mode() {
                crate::palette::PaletteMode::Commands => crate::snapshot::Scene::Palette,
                crate::palette::PaletteMode::GoTo => crate::snapshot::Scene::GoTo,
            }
        } else if self.features.preview.table_ready() {
            crate::snapshot::Scene::Table
        } else if self.features.preview.rendered_markdown_ready() {
            crate::snapshot::Scene::Markdown
        } else if self.navigation.sides[self.navigation.active]
            .tabs
            .active()
            .archive
            .is_some()
        {
            crate::snapshot::Scene::Archive
        } else if self.navigation.split {
            crate::snapshot::Scene::Dual
        } else {
            crate::snapshot::Scene::Main
        };
        let entries = self.visible_sides().try_fold(0, |total, side| {
            if let Some(archive) = &self.navigation.sides[side].tabs.active().archive {
                return archive.entry_count().map(|count| total + count);
            }
            let pane = self.pane(side);
            matches!(pane.state(), LoadState::Ready { .. }).then(|| total + pane.total())
        });
        if let Some(snapshot) = &mut self.snapshot {
            let viewport = ctx.input(|input| {
                input
                    .viewport()
                    .inner_rect
                    .map(|rect| [rect.width(), rect.height()])
            });
            snapshot.observe(scene, entries, viewport);
            snapshot.observe_dialogs(
                self.windows.routing.dialogs_window() == crate::ui::routing::Window::Main,
            );
        }
        if self.snapshot.as_mut().is_some_and(|s| s.tick(&ctx, busy)) {
            if self.file_diff_dirty() {
                self.features.ops.confirm_quit = true;
            } else {
                self.quit_cancelling_jobs();
            }
            ctx.request_repaint();
        }
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(error) = self
            .presentation
            .input
            .as_mut()
            .and_then(|input| input.take_error())
        {
            self.notify(error);
        }
        crate::keyhook::inject(ctx, raw);
        if let Some(s) = &mut self.snapshot {
            s.inject(raw);
        } else {
            crate::dragdrop::track_external_drag(ctx, raw);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_session(true);
        if self.persistence.pending() {
            eprintln!(
                "App exit bypassed configuration completion; live changes or publication/recovery may remain unconfirmed."
            );
        }
        if self.features.cloud.mounts_running() {
            eprintln!(
                "App exit bypassed cloud process completion; upload completion is unconfirmed and cached data was not removed."
            );
        }
        if self.services.updater.is_busy() {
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
