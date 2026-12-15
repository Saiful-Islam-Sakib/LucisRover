#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

mod app;
mod build_metadata;
mod commands;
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

fn main() -> Result<(), Box<dyn std::error::Error>> {
    win::suppress_critical_error_dialogs();
    if let Err(error) = update::retain_running_version() {
        win::show_error("Lucis Rover startup paused", &error.to_string());
        return Err(error.into());
    }
    update::before_start();
    let mut arguments = std::env::args_os().skip(1);
    let first = arguments.next();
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
    let home = dirs::home_dir()
        .map(win::long_path)
        .unwrap_or_else(|| PathBuf::from(r"C:\"));
    let window_size = crate::snapshot::test_viewport_size()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?
        .unwrap_or([1200.0, 760.0]);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Lucis Rover File Manager")
            .with_decorations(false)
            .with_transparent(true)
            .with_inner_size(window_size)
            .with_min_inner_size([640.0, 400.0]),
        renderer: renderer(),
        wgpu_options: renderer_config(),
        ..Default::default()
    };
    eframe::run_native(
        "Lucis Rover File Manager",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, open, home)))),
    )?;
    Ok(())
}

/// OpenGL (glow) by default: on Direct3D 12 the driver alone commits ~290 MB of private memory,
/// versus ~30 MB with OpenGL. `LUCIS_ROVER_RENDERER=wgpu` switches to the wgpu renderer.
fn renderer() -> eframe::Renderer {
    match std::env::var("LUCIS_ROVER_RENDERER").as_deref() {
        Ok("wgpu") => eframe::Renderer::Wgpu,
        _ => eframe::Renderer::Glow,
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
