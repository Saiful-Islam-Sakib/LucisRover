//! Settings pages/search.

use super::super::state::filtering;
use super::super::widgets::{choice, number_row, optional_toggle, row, section, shown, toggle};
use crate::settings::Settings;
use crate::theme::Theme;
use eframe::egui::{self, RichText, Ui};

#[derive(Default)]
pub(in crate::features::settings) struct SearchOutcome {
    pub rebuild: bool,
    pub check_everything: bool,
}

pub(in crate::features::settings) fn search(
    ui: &mut Ui,
    s: &mut Settings,
    t: &Theme,
    content: Option<&crate::content_svc::Shared>,
    everything: &crate::tools::EverythingStatus,
    components: &crate::tools::State,
) -> SearchOutcome {
    let mut outcome = SearchOutcome::default();
    section(ui, "File names", t);
    let windows_search = components.windows_search.as_ref();
    let windows_search_available = windows_search.is_some_and(Result::is_ok);
    let windows_search_desc = match windows_search {
        Some(Ok(true)) => "Faster contents search in indexed locations",
        Some(Ok(false)) => {
            "The Windows Search service is stopped; search can fall back to local scanning"
        }
        Some(Err(_)) => "Windows Search could not be verified; see Settings › Components",
        None => "Checking the Windows Search service…",
    };
    optional_toggle(
        ui,
        t,
        "Use Windows Search index",
        windows_search_desc,
        &mut s.windows_search,
        windows_search_available,
        "Windows Search isn't available. Check it in Settings › Components.",
    );
    toggle(
        ui,
        t,
        "Instant file name index",
        "Index all fixed drives for as-you-type search (Ctrl+Shift+F)",
        &mut s.index_enabled,
    );
    if s.index_enabled {
        toggle(
            ui,
            t,
            "Fast first index (administrator)",
            "Read the NTFS file table once; asks for permission",
            &mut s.index_admin,
        );
    }
    section(ui, "File contents", t);
    toggle(
        ui,
        t,
        "Index document contents",
        "Text, Office, PDF, RTF and HTML files, for content:word searches",
        &mut s.content_index,
    );
    if s.content_index && !s.index_enabled && !filtering() {
        ui.label(
            RichText::new("Needs the instant file name index above.")
                .size(t.small())
                .color(t.warn),
        );
    }
    if let Some(c) = content {
        use crate::content_svc::Phase;
        use std::sync::atomic::Ordering::Relaxed;
        let docs = crate::boxsearch::thousands(c.docs.load(Relaxed) as usize);
        let status = match c.phase() {
            Phase::Starting => "Starting…".to_owned(),
            Phase::Waiting => "Waiting for the file name index…".to_owned(),
            Phase::Indexing => {
                let (d, q) = (c.done.load(Relaxed), c.queued.load(Relaxed));
                match c.current() {
                    Ok(current) => format!(
                        "Reading {} of {} files · {docs} documents indexed\n{}",
                        crate::boxsearch::thousands(d),
                        crate::boxsearch::thousands(q),
                        current
                    ),
                    Err(error) => format!("The content index failed: {error}"),
                }
            }
            Phase::Ready => format!("{docs} documents indexed; changes are picked up live"),
            Phase::Partial(error) => format!(
                "{docs} documents indexed; unavailable files are retried every 10 seconds.\n{error}"
            ),
            Phase::Elsewhere => {
                format!(
                    "{docs} documents indexed; another Lucis Rover window keeps them up to date"
                )
            }
            Phase::Failed(e) => format!("The content index failed: {e}"),
        };
        row(ui, t, "Content index", &status, |ui| {
            if ui
                .add(crate::ui::widgets::icon_text(
                    crate::theme::glyph::REFRESH,
                    "Rebuild",
                ))
                .clicked()
            {
                outcome.rebuild = true;
            }
        });
    }
    if s.content_index {
        row(
            ui,
            t,
            "Skip these folders",
            "One per line: a name skips it anywhere; a path (?: = any drive) skips that folder",
            |_| {},
        );
        // While filtering, the editor shows only when it matches; later sections still do.
        if !filtering() || shown(ui, t, "skip these folders exclude") {
            let mut text = s.content_exclude.join("\n");
            let edit = ui.add(
                egui::TextEdit::multiline(&mut text)
                    .desired_rows(6)
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Monospace),
            );
            if edit.changed() {
                s.content_exclude = text.split('\n').map(str::to_owned).collect();
            }
            if ui
                .add(
                    crate::ui::widgets::icon_text(crate::theme::glyph::UNDO, "Reset to defaults")
                        .small(),
                )
                .clicked()
            {
                s.content_exclude = crate::content_svc::DEFAULT_EXCLUDES
                    .iter()
                    .map(|x| (*x).to_owned())
                    .collect();
            }
        }
    }
    section(ui, "Everything", t);
    let available = crate::tools::ready(components, crate::tools::Comp::Everything);
    let ev = if !available {
        match crate::tools::presence(
            components.info.get(&crate::tools::Comp::Everything),
            components.detected,
        ) {
            crate::tools::Presence::Unknown => "Checking component availability…".to_owned(),
            crate::tools::Presence::Missing => {
                "Not installed; you can add it in Settings › Components".to_owned()
            }
            crate::tools::Presence::Failed(error) => {
                format!("Couldn't verify installation: {error}")
            }
            crate::tools::Presence::Installed => "Installed".to_owned(),
        }
    } else if s.everything_ipc {
        outcome.check_everything = true;
        everything_caption(everything)
    } else {
        "Searches use only our own indexes".to_owned()
    };
    optional_toggle(
        ui,
        t,
        "Use Everything when it's running",
        &ev,
        &mut s.everything_ipc,
        available,
        "Install or recheck Everything in Settings › Components.",
    );
    section(ui, "Search in files", t);
    choice(
        ui,
        t,
        "Open results in",
        "Where Search in files shows what it finds",
        &mut s.files_search_new_tab,
        &[(false, "Current tab"), (true, "New tab")],
    );
    section(ui, "Result limits", t);
    number_row(
        ui,
        t,
        "Search box",
        "Most results a search from the search box shows",
        &mut s.box_search_limit,
    );
    number_row(
        ui,
        t,
        "Search in files",
        "Most results Search in files finds",
        &mut s.files_search_limit,
    );
    if !filtering() {
        ui.label(
            RichText::new("0 means no limit. Large searches use more memory.")
                .size(t.small())
                .color(t.muted),
        );
    }
    outcome
}

fn everything_caption(status: &crate::tools::EverythingStatus) -> String {
    let known = if status.checked {
        match &status.info {
            Some(info) if info.db_loaded => format!("Connected to Everything {}", info.version),
            Some(info) => format!("Everything {} is loading its database", info.version),
            None => "Everything isn't running; our own indexes are used".to_owned(),
        }
    } else {
        "Checking Everything...".to_owned()
    };
    match &status.error {
        Some(error) if status.checked => format!("{error}\nLast known status: {known}"),
        Some(error) => error.clone(),
        None => known,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn filtering_reaches_the_sections_after_the_content_index_folders() {
        use super::super::super::state::{filter_begin, filter_end, filter_page};
        let ctx = egui::Context::default();
        let mut settings = Settings {
            content_index: true,
            ..Default::default()
        };
        let status = crate::tools::EverythingStatus::default();
        let components = crate::tools::State::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let theme = Theme::get(ui.ctx());
            filter_begin("result limits");
            filter_page("Search");
            search(ui, &mut settings, &theme, None, &status, &components);
        });
        output.textures_delta.clear();
        assert_eq!(filter_end(), 2, "both Result limits rows");
    }

    #[test]
    fn rendering_requests_cached_status_without_starting_native_work() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let status = crate::tools::EverythingStatus::with_read(Arc::new(move |_| {
            seen.fetch_add(1, Ordering::AcqRel);
            panic!("Settings rendering invoked native status work");
        }));
        let ctx = egui::Context::default();
        let mut settings = Settings {
            everything_ipc: true,
            index_enabled: false,
            content_index: false,
            ..Default::default()
        };
        let components = crate::tools::State {
            detected: true,
            info: std::collections::HashMap::from([(
                crate::tools::Comp::Everything,
                crate::tools::Info {
                    path: Some(std::path::PathBuf::from("Everything.exe")),
                    ..Default::default()
                },
            )]),
            ..Default::default()
        };
        let mut result = None;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let theme = Theme::get(ui.ctx());
            result = Some(search(
                ui,
                &mut settings,
                &theme,
                None,
                &status,
                &components,
            ));
        });
        output.textures_delta.clear();
        assert!(result.unwrap().check_everything);
        assert_eq!(calls.load(Ordering::Acquire), 0);
        assert!(!status.is_running());
    }

    #[test]
    fn unavailable_optional_sources_preserve_preferences_and_skip_native_reads() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let status = crate::tools::EverythingStatus::with_read(Arc::new(move |_| {
            seen.fetch_add(1, Ordering::AcqRel);
            panic!("Unavailable Everything must not be queried");
        }));
        let ctx = egui::Context::default();
        let mut settings = Settings {
            windows_search: true,
            everything_ipc: true,
            index_enabled: false,
            content_index: false,
            ..Default::default()
        };
        let components = crate::tools::State {
            detected: true,
            windows_search: Some(Err("service not found".into())),
            ..Default::default()
        };
        let mut result = None;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let theme = Theme::get(ui.ctx());
            result = Some(search(
                ui,
                &mut settings,
                &theme,
                None,
                &status,
                &components,
            ));
        });
        output.textures_delta.clear();
        assert!(!result.unwrap().check_everything);
        assert!(settings.windows_search && settings.everything_ipc);
        assert_eq!(calls.load(Ordering::Acquire), 0);
    }
}
