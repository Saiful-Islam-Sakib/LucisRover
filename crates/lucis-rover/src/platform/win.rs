//! Application launch-target selection over the shared Windows environment adapter.

#![forbid(unsafe_code)]

use std::path::Path;

pub use lucis_rover_platform::desktop::*;

/// Starts another window of this app as administrator, opened to `folder`.
pub fn relaunch_elevated(folder: Option<&Path>) -> Result<bool, String> {
    let exe = crate::update::launch_exe().map_err(|e| format!("Couldn't find the app: {e}"))?;
    lucis_rover_platform::desktop::relaunch_elevated(
        &exe,
        Some(std::ffi::OsStr::new(
            crate::services::instance::ADMIN_WINDOW,
        )),
        folder,
    )
}
