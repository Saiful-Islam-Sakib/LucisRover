//! Settings pages/plugins.

use super::super::state::filtering;
use super::super::widgets::{plural, section, shown};
use crate::settings::Settings;
use crate::theme::{self, Theme, glyph};
use crate::ui::widgets::plain_switch as switch;
use eframe::egui::{self, Align, Layout, RichText, Ui, Vec2};

pub(in crate::features::settings) fn plugins_page(
    ui: &mut Ui,
    s: &mut Settings,
    t: &Theme,
    plugins: &crate::features::plugins::state::PluginState,
) -> Option<crate::features::plugins::state::PageAction> {
    use crate::features::plugins::state::PageAction;
    let all = &plugins.all;
    let mut action = None;
    if let Some(title) = plugins.action_label() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new(format!("Running {title}")).color(t.muted));
        });
    }
    if let Some(error) = plugins.action_error() {
        crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Warning, error);
    }
    if plugins.discovery_running() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Loading plugins...").color(t.muted));
        });
    }
    if let Some(error) = plugins.management_error() {
        crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Warning, error);
    }
    if let Some(error) = plugins.discovery_error() {
        crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Warning, error);
    }
    let intro = shown(
        ui,
        t,
        "plugins trust sandbox webassembly open plugins folder reload install sample plugins",
    );
    if intro {
        egui::Frame::new()
            .fill(theme::mix(t.card_fill(), t.warn, 0.12))
            .corner_radius(t.card_radius() as u8)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(
                        "Plugins can run programs on your PC, so only turn on plugins you trust. \
                     Previews and columns written in WebAssembly run sandboxed: they can't \
                     touch files, the network or other programs.",
                    )
                    .size(t.small())
                    .color(t.text),
                );
            });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if crate::ui::widgets::ghost_button(
                ui,
                t,
                Some(glyph::FOLDER),
                "Open plugins folder",
                false,
            )
            .clicked()
            {
                action = Some(PageAction::OpenFolder);
            }
            if crate::ui::widgets::ghost_button(ui, t, Some(glyph::REFRESH), "Reload", false)
                .on_hover_text("Look for new or changed plugins")
                .clicked()
            {
                action = Some(PageAction::Reload);
            }
            if crate::ui::widgets::ghost_button(
                ui,
                t,
                Some(glyph::PLUGIN),
                "Install sample plugins",
                false,
            )
            .on_hover_text("Add missing examples without replacing existing plugin entries. Only newly installed samples are enabled.")
            .clicked()
            {
                action = Some(PageAction::InstallSamples);
            }
        });
    }
    section(ui, "INSTALLED", t);
    if all.is_empty()
        && !plugins.discovery_running()
        && plugins.discovery_error().is_none()
        && !filtering()
    {
        ui.label(
            RichText::new(
                "No plugins yet. Put each plugin in its own folder (with a plugin.toml) inside \
                 the plugins folder, or install the samples to see how they work.",
            )
            .size(t.small())
            .color(t.muted),
        );
    }
    for p in all {
        let id = p.id();
        let m = &p.manifest;
        let (name, desc) = match m {
            Some(m) => (format!("{}  {}", m.name, m.version), {
                let mut parts = Vec::new();
                if !m.actions.is_empty() {
                    parts.push(plural(m.actions.len(), "action"));
                }
                if !m.previews.is_empty() {
                    parts.push("previews".to_owned());
                }
                if !m.columns.is_empty() {
                    parts.push(plural(m.columns.len(), "column"));
                }
                let by = if m.author.is_empty() {
                    String::new()
                } else {
                    format!("By {}. ", m.author)
                };
                format!("{}\n{by}Adds: {}", m.description, parts.join(", "))
            }),
            None => (id.clone(), String::new()),
        };
        let error = p.error.clone();
        if !shown(ui, t, &format!("{name} {desc}")) {
            continue;
        }
        let mut on = s.plugins_enabled.contains(&id);
        let was = on;
        egui::Frame::new()
            .fill(t.card_fill())
            .corner_radius(t.card_radius() as u8)
            .inner_margin(egui::Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    theme::paint_glyph(
                        ui,
                        ui.cursor().min + Vec2::new(9.0, 11.0),
                        glyph::PLUGIN,
                        16.0,
                        t.accent,
                    );
                    ui.add_space(28.0);
                    ui.vertical(|ui| {
                        ui.set_max_width((ui.available_width() - 80.0).max(180.0));
                        ui.label(RichText::new(&name).color(t.text).strong());
                        if !desc.is_empty() {
                            ui.label(RichText::new(&desc).size(t.small()).color(t.muted));
                        }
                        if let Some(e) = &error {
                            crate::ui::widgets::message_bar(
                                ui,
                                crate::ui::widgets::Severity::Error,
                                e,
                            );
                        }
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(error.is_none(), |ui| switch(ui, &mut on, t));
                    });
                });
            });
        if on != was {
            if on {
                s.plugins_enabled.push(id);
            } else {
                s.plugins_enabled.retain(|x| *x != id);
            }
        }
    }
    action
}
