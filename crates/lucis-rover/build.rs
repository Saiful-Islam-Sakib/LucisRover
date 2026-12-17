//! Embeds the application icon and a Windows manifest that opts in to paths longer than 260
//! characters (it takes effect once the system-wide LongPathsEnabled switch is on).
#[path = "src/build_metadata.rs"]
mod build_metadata;
#[path = "../../build-support/windows_icon.rs"]
mod windows_icon;

fn main() {
    println!("cargo:rerun-if-env-changed=LUCIS_ROVER_BUILD_ID");
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../build-support/windows_icon.rs");
    emit_build_identity();
    windows_icon::embed();
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        use embed_manifest::manifest::{DpiAwareness, Setting};
        embed_manifest::embed_manifest(
            embed_manifest::new_manifest("LucisRover.FileManager")
                .long_path_aware(Setting::Enabled)
                .dpi_awareness(DpiAwareness::PerMonitorV2),
        )
        .expect("embed the Windows manifest");
    }
}

fn emit_build_identity() {
    let manifest = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("Cargo provides CARGO_MANIFEST_DIR"),
    );
    if let Some(head) = git_head_path(&manifest) {
        println!("cargo:rerun-if-changed={}", head.display());
    }

    let build_id = std::env::var("LUCIS_ROVER_BUILD_ID")
        .ok()
        .and_then(|value| build_metadata::checked_revision(&value))
        .or_else(|| {
            std::env::var("GITHUB_SHA")
                .ok()
                .and_then(|value| build_metadata::checked_revision(&value))
        })
        .or_else(|| git_revision(&manifest));
    if let Some(build_id) = build_id {
        println!("cargo:rustc-env=LUCIS_ROVER_BUILD_ID={build_id}");
    }
    if let Ok(architecture) = std::env::var("CARGO_CFG_TARGET_ARCH") {
        println!("cargo:rustc-env=LUCIS_ROVER_TARGET_ARCH={architecture}");
    }
}

fn git_head_path(manifest: &std::path::Path) -> Option<std::path::PathBuf> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--git-path", "HEAD"])
        .current_dir(manifest)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let path = std::path::PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
    Some(if path.is_absolute() {
        path
    } else {
        manifest.join(path)
    })
}

fn git_revision(manifest: &std::path::Path) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(manifest)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    build_metadata::checked_revision(&String::from_utf8(output.stdout).ok()?)
}
