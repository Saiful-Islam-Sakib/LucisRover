//! Installed-app housekeeping: the versioned install layout (see `myproject-launcher`).

use std::{
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicU32, Ordering},
    },
};

use myproject_launcher::Layout;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The install layout when running from an installed copy (`<root>\app\<version>\`); `None`
/// for a development build or a portable copy.
pub fn layout() -> Option<&'static Layout> {
    static LAYOUT: OnceLock<Option<Layout>> = OnceLock::new();
    LAYOUT
        .get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            Layout::of_app_exe(&exe)
        })
        .as_ref()
}

/// The program to start for a new window: the launcher when installed, so a new window always
/// opens the current version.
pub fn launch_exe() -> std::io::Result<PathBuf> {
    match layout() {
        Some(l) => Ok(l.launcher()),
        None => std::env::current_exe(),
    }
}

/// Called every frame; after the second one, tells the launcher this version starts fine.
pub fn frame_drawn() {
    static FRAMES: AtomicU32 = AtomicU32::new(0);
    if FRAMES.fetch_add(1, Ordering::Relaxed) == 2
        && let Some(l) = layout()
        && !l.is_healthy(VERSION)
    {
        let _ = l.mark_healthy(VERSION);
    }
}
