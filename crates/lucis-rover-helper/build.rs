//! Embeds the application icon (shown on the UAC prompt) and a Windows manifest that opts in to
//! paths longer than 260 characters (it takes effect once the system-wide LongPathsEnabled switch
//! is on).
#[path = "../../build-support/windows_icon.rs"]
mod windows_icon;

fn main() {
    windows_icon::embed();
    println!("cargo:rerun-if-changed=../../build-support/windows_icon.rs");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        use embed_manifest::manifest::{DpiAwareness, Setting};
        embed_manifest::embed_manifest(
            embed_manifest::new_manifest("LucisRover.FileManager")
                .long_path_aware(Setting::Enabled)
                .dpi_awareness(DpiAwareness::PerMonitorV2),
        )
        .expect("embed the Windows manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
