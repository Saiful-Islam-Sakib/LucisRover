#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accessibility;
mod app;
mod archive;
mod archive_ui;
mod basket;
mod bookmark_ui;
mod bookmarks;
mod boxsearch;
mod checksum;
mod checksum_ui;
mod chrome;
mod cloud;
mod cloud_ui;
mod columns;
mod commands;
mod compare_ui;
mod components;
mod content_svc;
mod details;
mod diff_ui;
mod diskmgmt_ui;
mod diskusage_ui;
mod dragdrop;
mod dups_ui;
mod everything;
mod filelist;
mod foldersize;
mod fonts;
mod git;
mod health_ui;
mod highlight;
mod icons;
mod index_svc;
mod jobs;
mod keyhook;
mod keymap;
mod media;
mod navtree;
mod network;
mod network_ui;
mod ops_ui;
mod pack_ui;
mod palette;
mod plugins_ui;
mod preview;
mod preview_ui;
mod props;
mod props_ui;
mod rename_ui;
mod search;
mod search_ui;
mod searchfolders;
mod session;
mod settings;
mod settings_ui;
mod shellmenu;
mod side;
mod sidebar;
mod snapshot;
mod storage_ui;
mod tags;
mod tags_ui;
mod terminal;
mod theme;
mod thispc;
mod tips;
mod topbar;
mod update;
mod watch;
mod win;
mod winhelper;
mod winops;
mod winsearch;
mod winstorage;
mod workspaces;
mod wsl;
mod zipjob;

use std::path::PathBuf;

use eframe::egui;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    win::suppress_critical_error_dialogs();
    session::Session::migrate_legacy();
    update::before_start();
    // Diagnostics for bug reports: `LucisRover --dump-storage out.json`.
    if std::env::args().nth(1).as_deref() == Some("--dump-storage") {
        let out = std::env::args()
            .nth(2)
            .unwrap_or_else(|| "storage.json".into());
        let json = match serde_json::to_string_pretty(&winstorage::snapshot()) {
            Ok(json) => json,
            Err(error) => {
                win::show_error("Storage inventory failed", &error.to_string());
                return Err(error.into());
            }
        };
        if let Err(error) = std::fs::write(out, json) {
            win::show_error("Storage inventory failed", &error.to_string());
            return Err(error.into());
        }
        return Ok(());
    }
    // `LucisRover "C:\"` arrives as `C:"` (the backslash escapes the quote); quotes can't be
    // part of a Windows path, so strip them.
    let open = std::env::args_os().nth(1).map(|a| match a.to_str() {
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
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Lucis Rover File Manager")
            .with_decorations(false)
            .with_transparent(true)
            .with_inner_size([1200.0, 760.0])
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
