#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

mod app;
mod build_metadata;
mod commands;
mod crash;
mod features;
mod keymap;
mod platform;
mod services;
mod snapshot;
mod ui;
mod views;

pub(crate) use features::{
    archive::view as archive_ui, basket, bookmarks::view as bookmark_ui, box_search as boxsearch,
    checksum::view as checksum_ui, cloud::view as cloud_ui, compare::view as compare_ui,
    diff::view as diff_ui, disk_management::view as diskmgmt_ui, disk_usage::view as diskusage_ui,
    duplicates::view as dups_ui, health::view as health_ui, jobs, jobs::view as ops_ui,
    network::view as network_ui, pack::view as pack_ui, plugins::view as plugins_ui,
    preview::view as preview_ui, properties::view as props_ui, rename::view as rename_ui,
    search::view as search_ui, search_folders as searchfolders, settings::view as settings_ui,
    storage::view as storage_ui, tags::view as tags_ui, workspaces,
};
pub(crate) use platform::{
    everything, keyhook, media, network, props, win, winhelper, winops, winsearch, winstorage,
};
pub(crate) use services::shell_host as shellmenu;
pub(crate) use services::stores::{bookmarks, session, settings, tags};
pub(crate) use services::{
    archive, checksum, cloud, content_svc, foldersize, git, index_svc, preview, search, tools,
    update, watch, wsl, zipjob,
};
pub(crate) use ui::{accessibility, chrome, fonts, highlight, icons, theme};
pub(crate) use views::{
    details, dragdrop, filelist, navtree, palette, sidebar, terminal, thispc, tips,
};

use std::{io, path::PathBuf};

use eframe::egui;
use settings::RendererChoice;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    win::suppress_critical_error_dialogs();
    crash::install();
    if let Err(error) = update::retain_running_version() {
        win::show_error("Lucis Rover startup paused", &error.to_string());
        return Err(error.into());
    }
    update::before_start();
    if let Some(dir) = platform::dirs::AppDirs::discover().cache {
        // Default detail until settings load; `apply_settings` applies the chosen level.
        lucis_rover_services::logging::init(dir.join("logs"), "LucisRover", Default::default());
    }
    lucis_rover_services::log!(
        LogAlways,
        "Lucis Rover {} started (pid {})",
        env!("CARGO_PKG_VERSION"),
        std::process::id()
    );
    let mut arguments = std::env::args_os().skip(1);
    let mut first = arguments.next();
    if first.as_deref() == Some(std::ffi::OsStr::new(services::instance::ADMIN_WINDOW)) {
        services::instance::mark_admin_window();
        first = arguments.next();
    }
    let new_window = first.as_deref() == Some(std::ffi::OsStr::new(services::instance::NEW_WINDOW));
    if new_window {
        first = arguments.next();
    }
    // Diagnostics for bug reports: `LucisRover --dump-storage out.json`.
    if first.as_deref() == Some(std::ffi::OsStr::new("--dump-storage")) {
        let out = arguments
            .next()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("storage.json"));
        let json = match serde_json::to_string_pretty(&winstorage::snapshot()) {
            Ok(json) => json,
            Err(error) => {
                win::show_error("Storage inventory failed", &error.to_string());
                return Err(error.into());
            }
        };
        if let Err(error) = std::fs::write(lucis_rover_core::path::os_path(&out), json) {
            win::show_error("Storage inventory failed", &error.to_string());
            return Err(error.into());
        }
        return Ok(());
    }
    // The uninstaller stops cloud drives left running after closing (Settings: keep connected).
    if first.as_deref() == Some(std::ffi::OsStr::new("--disconnect-cloud-drives")) {
        let conns = cloud::load()
            .map(|metadata| metadata.connections().to_vec())
            .unwrap_or_default();
        let problems = cloud::stop_left_running(&conns, std::time::Duration::from_secs(60));
        return if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("\n").into())
        };
    }
    // `LucisRover "C:\"` arrives as `C:"` (the backslash escapes the quote); quotes can't be
    // part of a Windows path, so strip them.
    let open = first.map(|a| match a.to_str() {
        Some(s) => {
            let mut s = s.trim_matches('"').to_owned();
            if s.len() == 2 && s.ends_with(':') {
                s.push('\\');
            }
            PathBuf::from(s)
        }
        None => PathBuf::from(a),
    });
    let cwd = std::env::current_dir()?;
    let open = open.map(|p| {
        // Pages (`network`, `\\server`, This PC) aren't filesystem paths.
        let page = p
            .to_str()
            .and_then(|s| lucis_rover_core::path::resolve_input(s, Some(&cwd)).ok())
            .filter(|r| lucis_rover_core::path::is_page(r));
        match page {
            Some(r) => r,
            None => win::long_path(if p.is_absolute() { p } else { cwd.join(p) }),
        }
    });
    let Some(instance) = single_instance(open.as_deref(), new_window) else {
        return Ok(());
    };
    let home = dirs::home_dir()
        .map(win::long_path)
        .unwrap_or_else(|| PathBuf::from(r"C:\"));
    let window_size = crate::snapshot::test_viewport_size()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?
        .unwrap_or([1200.0, 760.0]);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Lucis Rover")
        .with_decorations(false)
        .with_transparent(true)
        .with_inner_size(window_size)
        .with_min_inner_size([640.0, 400.0]);
    if let Some(icon) = ui::app_icon::app_icon() {
        viewport = viewport.with_icon(icon);
    }
    let renderer = renderer();
    let options = eframe::NativeOptions {
        viewport,
        renderer,
        wgpu_options: renderer_config(),
        ..Default::default()
    };
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        eframe::run_native(
            "Lucis Rover",
            options,
            Box::new(move |cc| Ok(Box::new(app::App::new(cc, open, home, instance)))),
        )
    }));
    match run {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => {
            let override_set = std::env::var_os("LUCIS_ROVER_RENDERER").is_some();
            if retry_with_wgpu(renderer, override_set) && relaunch_with_wgpu() {
                lucis_rover_services::log!(
                    Warning,
                    "OpenGL couldn't open the window ({error}); restarted with DirectX 12"
                );
                return Ok(());
            }
            lucis_rover_services::log!(Critical, "Couldn't open the window: {error}");
            win::show_error(
                "Lucis Rover couldn't open its window",
                &format!(
                    "The graphics driver couldn't create the window: {error}\n\nUpdating the \
                     graphics driver may help."
                ),
            );
            Err(error.into())
        }
        Err(_) => {
            crash::report_fatal_panic();
            std::process::exit(101);
        }
    }
}

/// OpenGL isn't always usable: a Hyper-V console session, for one, offers only OpenGL 1.1, and
/// the window then fails to open. A window event loop can't be created twice in one process, so
/// the app starts itself again with DirectX 12, once, unless the renderer was forced for
/// diagnostics with `LUCIS_ROVER_RENDERER`.
fn retry_with_wgpu(renderer: eframe::Renderer, override_set: bool) -> bool {
    matches!(renderer, eframe::Renderer::Glow) && !override_set
}

fn relaunch_with_wgpu() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    // The failed start never served its hand-over pipe and has closed it, so the retry is an
    // ordinary launch: it hands over to a copy started meanwhile, or becomes the one copy.
    let Ok(mut child) = std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env("LUCIS_ROVER_RENDERER", "wgpu")
        .spawn()
    else {
        return false;
    };
    services::update::wait_for_restarted(&mut child);
    true
}

/// Automatic mode keeps OpenGL's lower memory use on ordinary desktops and avoids it in
/// environments where Windows commonly exposes an unusable or software-only OpenGL surface.
/// `LUCIS_ROVER_RENDERER=glow|wgpu` remains an explicit diagnostic/CI override.
fn renderer() -> eframe::Renderer {
    match std::env::var("LUCIS_ROVER_RENDERER").as_deref() {
        Ok("wgpu") => eframe::Renderer::Wgpu,
        Ok("glow") => eframe::Renderer::Glow,
        _ => renderer_for(
            saved_renderer_choice(),
            std::env::var("USERNAME").ok().as_deref(),
            std::env::var("SESSIONNAME").ok().as_deref(),
        ),
    }
}

fn renderer_for(
    choice: RendererChoice,
    username: Option<&str>,
    session_name: Option<&str>,
) -> eframe::Renderer {
    match choice {
        RendererChoice::OpenGl => eframe::Renderer::Glow,
        RendererChoice::DirectX12 => eframe::Renderer::Wgpu,
        RendererChoice::Automatic => {
            let sandbox =
                username.is_some_and(|name| name.eq_ignore_ascii_case("WDAGUtilityAccount"));
            let remote = session_name.is_some_and(|name| {
                name.get(..4)
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case("RDP-"))
            });
            if sandbox || remote {
                eframe::Renderer::Wgpu
            } else {
                eframe::Renderer::Glow
            }
        }
    }
}

fn saved_renderer_choice() -> RendererChoice {
    saved_settings().map_or(RendererChoice::Automatic, |settings| settings.renderer)
}

/// Settings read before the window exists; `None` when missing or unreadable.
fn saved_settings() -> Option<settings::Settings> {
    let path = crate::platform::dirs::AppDirs::discover()
        .config?
        .join("settings.json");
    if std::fs::metadata(&path).ok()?.len() > 4 * 1024 * 1024 {
        return None;
    }
    serde_json::from_slice(&std::fs::read(&path).ok()?).ok()
}

/// `None` when the running window took `open` and this copy should exit; otherwise the
/// hand-over pipe this window serves, if it is the first.
fn single_instance(
    open: Option<&std::path::Path>,
    new_window: bool,
) -> Option<Option<lucis_rover_platform::pipe::Server>> {
    use services::instance::{self, HandOver};
    // Smoke-test screenshots each run their own copy.
    if std::env::var_os("LUCIS_ROVER_SNAPSHOT").is_some() {
        return Some(None);
    }
    let name = instance::pipe_name();
    // The open window decides tab or window from its live setting.
    let hand_over = || {
        if new_window {
            return HandOver::NoWindow;
        }
        match instance::hand_over(&name, open) {
            Ok(outcome) => outcome,
            Err(error) => {
                lucis_rover_services::log!(
                    Warning,
                    "Couldn't reach the open window, so this one opens separately: {error}"
                );
                HandOver::NoWindow
            }
        }
    };
    match hand_over() {
        HandOver::Delivered => {
            lucis_rover_services::log!(Information, "Handed the launch to the open window");
            return None;
        }
        HandOver::NoWindow => {}
    }
    match instance::claim(&name) {
        Some(server) => Some(Some(server)),
        // Another copy started at the same moment and claimed it first.
        None if hand_over() == HandOver::Delivered => None,
        None => Some(None),
    }
}

/// wgpu fallback: prefers Direct3D 12 on the integrated GPU: some Intel Vulkan drivers crash during device creation,
/// and a file manager doesn't need the discrete GPU. `WGPU_BACKEND` / `WGPU_POWER_PREF` still override.
fn renderer_config() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew, wgpu};
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    if wgpu::Backends::from_env().is_none() {
        setup.instance_descriptor.backends = wgpu::Backends::DX12;
    }
    if wgpu::PowerPreference::from_env().is_none() {
        setup.power_preference = wgpu::PowerPreference::LowPower;
    }
    WgpuConfiguration {
        wgpu_setup: WgpuSetup::CreateNew(setup),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_opengl_window_that_fails_retries_once_with_directx_unless_forced() {
        assert!(retry_with_wgpu(eframe::Renderer::Glow, false));
        assert!(
            !retry_with_wgpu(eframe::Renderer::Glow, true),
            "a forced renderer is kept"
        );
        assert!(
            !retry_with_wgpu(eframe::Renderer::Wgpu, false),
            "DirectX doesn't retry itself"
        );
    }

    #[test]
    fn automatic_renderer_avoids_opengl_in_sandbox_and_remote_sessions() {
        assert_eq!(
            renderer_for(RendererChoice::Automatic, Some("WDAGUtilityAccount"), None),
            eframe::Renderer::Wgpu
        );
        assert_eq!(
            renderer_for(RendererChoice::Automatic, Some("user"), Some("RDP-Tcp#4")),
            eframe::Renderer::Wgpu
        );
        assert_eq!(
            renderer_for(RendererChoice::Automatic, Some("user"), Some("Console")),
            eframe::Renderer::Glow
        );
    }

    #[test]
    fn explicit_renderer_choice_wins_over_environment_detection() {
        assert_eq!(
            renderer_for(
                RendererChoice::OpenGl,
                Some("WDAGUtilityAccount"),
                Some("RDP-Tcp#4")
            ),
            eframe::Renderer::Glow
        );
        assert_eq!(
            renderer_for(RendererChoice::DirectX12, Some("user"), Some("Console")),
            eframe::Renderer::Wgpu
        );
    }
}
