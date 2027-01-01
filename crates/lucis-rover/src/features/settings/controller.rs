//! Settings controller.

use super::{
    state::UpdateAction,
    view::{self, ShortcutEdit},
};
use crate::app::App;
use std::sync::OnceLock;

static WINDOWS_VERSION: OnceLock<Result<String, String>> = OnceLock::new();
static BUILD_ID: OnceLock<Option<String>> = OnceLock::new();

impl App {
    pub(in crate::features::settings) fn update_page_action(&mut self, a: UpdateAction) {
        let source = crate::update::Source::from_settings(&self.preferences.settings);
        let installed = crate::update::layout().is_some();
        let result = match a {
            UpdateAction::Check => self.services.updater.check(source, false, false),
            UpdateAction::Install => self.services.updater.check(source, true, false),
            UpdateAction::Everything => {
                let result = self.services.updater.check(source, installed, false);
                if self.services.updater.state.restore_issue.is_none() {
                    self.component_action(crate::tools::Action::UpdateAll);
                }
                result
            }
            UpdateAction::Restart => {
                self.restart_app();
                return;
            }
            UpdateAction::Switch(version, restore) => {
                self.services.updater.switch(version, restore)
            }
            UpdateAction::ResolveRestore(retry) => self.services.updater.resolve_restore(retry),
        };
        if let Err(error) = result {
            self.notify(error);
        }
    }
}

impl App {
    pub(crate) fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.presentation.settings_open {
            self.presentation.shortcut_edit = ShortcutEdit::default();
            self.services.components.request_everything_status(false);
            return;
        }

        if !self.services.components.state.detection_requested
            && !self.services.components.state.detected
        {
            self.component_action(crate::tools::Action::Detect);
        }
        let shells = self.terminal_shells();
        let content = self.services.content.shared().cloned();
        let wsl_snapshot = self
            .services
            .places
            .snapshot()
            .map(|snapshot| snapshot.wsl.as_slice());
        let wsl_runtime = crate::tools::presence(
            self.services
                .components
                .state
                .info
                .get(&crate::tools::Comp::Wsl),
            self.services.components.state.detected,
        );
        let (wsl_ready, wsl_status) =
            wsl_readiness(wsl_snapshot, self.services.places.error(), &wsl_runtime);
        let windows_version =
            WINDOWS_VERSION.get_or_init(crate::platform::system_info::windows_version);
        let build_id = BUILD_ID.get_or_init(|| {
            option_env!("LUCIS_ROVER_BUILD_ID").and_then(crate::build_metadata::checked_revision)
        });
        let env = view::Env {
            plugins: &self.features.plugins,
            components: &self.services.components.state,
            shells,
            everything: &self.services.components.everything_status,
            wsl_ready,
            wsl_status,
            updater: &self.services.updater,
            content: content.as_deref(),
            backdrop_active: self.backdrop_active(),
            windows_version,
            build_id: build_id.as_deref(),
            architecture: option_env!("LUCIS_ROVER_TARGET_ARCH").unwrap_or(std::env::consts::ARCH),
        };
        let outcome = view::show(
            ctx,
            &mut self.preferences.settings,
            &mut self.presentation.shortcut_edit,
            env,
        );
        self.presentation.settings_open = outcome.open;
        self.presentation.settings_about = outcome.about_page;
        if outcome.rebuild_content {
            self.services.content.rebuild();
        }
        if let Some(a) = outcome.plugin {
            self.plugin_page_action(a);
        }
        if let Some(a) = outcome.update {
            self.update_page_action(a);
        }
        if let Some(action) = outcome.component {
            self.component_action(action);
        }
        if outcome.open_logs
            && let Some(dir) = crate::platform::dirs::AppDirs::discover().cache
        {
            let logs = dir.join("logs");
            if let Err(error) = std::fs::create_dir_all(&logs) {
                self.notify(format!("Couldn't open the logs folder: {error}"));
            } else {
                self.presentation.settings_open = false;
                let side = self.navigation.active;
                self.open_folder(side, logs);
            }
        }
        if let Some(summary) = outcome.about_copy {
            match crate::winops::set_clipboard_text(&summary) {
                Ok(()) => self.notify("The reviewed system-information preview was copied."),
                Err(error) => self.notify(error),
            }
        }
        self.services.components.request_everything_status(
            outcome.check_everything
                && self.presentation.settings_open
                && self.preferences.settings.everything_ipc,
        );
        if self.preferences.settings != outcome.before {
            self.apply_settings(ctx);
            // A new default view applies to tabs that don't have a remembered view yet.
            if self.preferences.settings.default_view != outcome.before.default_view {
                for side in &mut self.navigation.sides {
                    for tab in side.tabs.iter_mut() {
                        tab.view = self.preferences.settings.default_view;
                    }
                }
            }
        }
    }
}

fn wsl_readiness(
    distros: Option<&[std::path::PathBuf]>,
    error: Option<&str>,
    runtime: &crate::tools::Presence,
) -> (bool, String) {
    match runtime {
        crate::tools::Presence::Unknown => {
            return (false, "Checking the WSL runtime…".into());
        }
        crate::tools::Presence::Missing => {
            return (
                false,
                "WSL runtime isn't installed. Install it in Settings › Components, then configure a distribution.".into(),
            );
        }
        crate::tools::Presence::Failed(error) => {
            return (false, format!("Couldn't verify the WSL runtime: {error}"));
        }
        crate::tools::Presence::Installed => {}
    }
    if let Some(distros) = distros {
        if distros.is_empty() {
            return (
                false,
                "WSL runtime is installed, but no Linux distribution was detected. Install one explicitly, then recheck components.".into(),
            );
        }
        let names = distros
            .iter()
            .filter_map(|path| path.file_name().map(|name| name.to_string_lossy()))
            .map(|name| name.into_owned())
            .collect::<Vec<_>>()
            .join(", ");
        return (
            true,
            format!("Detected {} Linux distribution(s): {names}", distros.len()),
        );
    }
    if let Some(error) = error {
        return (
            false,
            format!("Couldn't inspect Linux distributions: {error}"),
        );
    }
    (false, "Checking for Linux distributions…".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn wsl_status_distinguishes_checking_empty_distributions_and_errors() {
        use crate::tools::Presence;
        assert_eq!(
            wsl_readiness(None, None, &Presence::Unknown),
            (false, "Checking the WSL runtime…".into())
        );
        let (ready, empty) = wsl_readiness(Some(&[]), None, &Presence::Installed);
        assert!(!ready);
        assert!(empty.contains("no Linux distribution was detected"));
        let (ready, detected) = wsl_readiness(
            Some(&[PathBuf::from("Ubuntu"), PathBuf::from("Debian")]),
            None,
            &Presence::Installed,
        );
        assert!(ready);
        assert!(detected.contains("Ubuntu, Debian"));
        assert_eq!(
            wsl_readiness(Some(&[]), None, &Presence::Missing),
            (
                false,
                "WSL runtime isn't installed. Install it in Settings › Components, then configure a distribution."
                    .into()
            )
        );
        assert!(!wsl_readiness(Some(&[PathBuf::from("Ubuntu")]), None, &Presence::Missing).0);
        assert_eq!(
            wsl_readiness(None, None, &Presence::Failed("probe unavailable".into())),
            (
                false,
                "Couldn't verify the WSL runtime: probe unavailable".into()
            )
        );
        assert_eq!(
            wsl_readiness(None, Some("injected discovery error"), &Presence::Installed),
            (
                false,
                "Couldn't inspect Linux distributions: injected discovery error".into()
            )
        );
    }
}
