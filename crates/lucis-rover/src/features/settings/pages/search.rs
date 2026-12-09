//! Settings pages/search.

use super::super::state::filtering;
use super::super::widgets::{row, section, shown, toggle};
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
) -> SearchOutcome {
    let mut outcome = SearchOutcome::default();
    section(ui, "File names", t);
    toggle(
        ui,
        t,
        "Use Windows Search index",
        "Faster contents search in indexed locations",
        &mut s.windows_search,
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
            Phase::Failed(e) => format!("The content index failed: {e}"),
        };
        row(ui, t, "Content index", &status, |ui| {
            if ui.button("Rebuild").clicked() {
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
        if filtering() && !shown(ui, t, "skip these folders exclude") {
            return outcome;
        }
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
        if ui.small_button("Reset to defaults").clicked() {
            s.content_exclude = crate::content_svc::DEFAULT_EXCLUDES
                .iter()
                .map(|x| (*x).to_owned())
                .collect();
        }
    }
    section(ui, "Everything", t);
    let ev = if s.everything_ipc {
        outcome.check_everything = true;
        everything_caption(everything)
    } else {
        "Searches use only our own indexes".to_owned()
    };
    toggle(
        ui,
        t,
        "Use Everything when it's running",
        &ev,
        &mut s.everything_ipc,
    );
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
        let mut result = None;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let theme = Theme::get(ui.ctx());
            result = Some(search(ui, &mut settings, &theme, None, &status));
        });
        output.textures_delta.clear();
        assert!(result.unwrap().check_everything);
        assert_eq!(calls.load(Ordering::Acquire), 0);
        assert!(!status.is_running());
    }
}
