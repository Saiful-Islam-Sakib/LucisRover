//! `LucisRover.exe` in the install folder: starts the chosen app version. If a version has never
//! started before, it waits until its window has drawn; if it dies first, the version is marked
//! bad and the previous one starts instead, so a broken update can't lock the user out.

#![windows_subsystem = "windows"]
#![forbid(unsafe_code)]

use std::{
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

use lucis_rover_launcher::Layout;
use lucis_rover_services::updates::{VersionUse, for_launch};

const WATCH: Duration = Duration::from_secs(45);

fn main() {
    if let Err(error) = run() {
        if std::env::args_os().nth(1).as_deref()
            == Some(std::ffi::OsStr::new("--select-installed-version"))
        {
            eprintln!("Couldn't select the installed app version: {error}");
        } else {
            message(&format!(
                "Couldn't start Lucis Rover:\n\n{error}\n\nApp version metadata was not reset automatically."
            ));
        }
        std::process::exit(1);
    }
}

fn run() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let root = exe
        .parent()
        .ok_or_else(|| std::io::Error::other("The launcher has no installation folder."))?;
    let layout = Layout::new(root);
    let mut arguments = std::env::args_os().skip(1);
    let first = arguments.next();
    // The uninstaller stops cloud drives left running; it waits, and there's no window to see.
    if first.as_deref() == Some(std::ffi::OsStr::new("--disconnect-cloud-drives")) {
        let state = layout.load()?;
        let Some(v) = layout.choose(state.state())? else {
            return Ok(());
        };
        let status = Command::new(layout.version_exe(&v))
            .arg("--disconnect-cloud-drives")
            .status()?;
        return if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "Some cloud drives couldn't be stopped ({status})."
            )))
        };
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--select-installed-version")) {
        let version = match (arguments.next(), arguments.next()) {
            (Some(version), None) => version.into_string().map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "The installed version name must be valid ASCII.",
                )
            })?,
            _ => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "--select-installed-version requires exactly one version name.",
                ));
            }
        };
        return layout.select_installed_version(&version);
    }
    LOG.set(layout.root.join("launcher.log")).ok();
    let _ = std::fs::write(LOG.get().unwrap(), "");
    let mut state = layout.load()?;
    let mut failed: Vec<String> = Vec::new();
    loop {
        let Some(v) = layout.choose(state.state())? else {
            let msg = if failed.is_empty() {
                "Lucis Rover isn't installed correctly: no app version was found.\n\nPlease \
                 reinstall it."
                    .to_owned()
            } else {
                format!(
                    "Lucis Rover {} couldn't start, and there's no other version to go back to.\n\n\
                     Please reinstall it.",
                    failed.join(", ")
                )
            };
            message(&msg);
            std::process::exit(1);
        };
        let usage = for_launch(&layout.root, &v).map_err(|error| {
            std::io::Error::new(error.kind(), format!("Version {v} is in use by retirement or its startup lease is unavailable: {error}. No application was started or marked failed."))
        })?;
        let healthy = layout.is_healthy(&v).map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!("Couldn't inspect startup health for {v}: {error}. No application was started or marked failed."),
            )
        })?;
        log(&format!("starting {v}"));
        let ok = match start(&layout, &v, usage.as_ref()) {
            Ok(child) => healthy || started_ok(&layout, &v, child)?,
            Err(e) => {
                log(&format!("couldn't start {v}: {e}"));
                false
            }
        };
        if ok {
            if !failed.is_empty() {
                message(&format!(
                    "Lucis Rover {} couldn't start, so version {v} was opened instead.\n\nYou can \
                     try the update again from Settings › Updates.",
                    failed.join(", ")
                ));
            }
            return Ok(());
        }
        log(&format!("{v} didn't start; marking it bad"));
        state.mark_failed(&v)?;
        state.save().map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!(
                    "Couldn't confirm failed-version metadata: {error}. Automatic fallback was stopped; inspect versions.json before retrying."
                ),
            )
        })?;
        failed.push(v);
    }
}

fn start(layout: &Layout, v: &str, usage: Option<&VersionUse>) -> std::io::Result<Child> {
    let mut command = Command::new(layout.version_exe(v));
    command
        .args(std::env::args_os().skip(1))
        .env("LUCIS_ROVER_LAUNCHER", layout.launcher());
    match usage {
        Some(usage) => usage.start(&mut command),
        None => command.spawn(),
    }
}

/// Waits for the app's "drew a window" marker. Returns false if the app exited without it.
fn started_ok(layout: &Layout, v: &str, mut child: Child) -> std::io::Result<bool> {
    let acknowledged = || {
        layout.is_healthy(v).map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!("Couldn't confirm startup health for {v}: {error}. The original app may still be running; it was not marked failed."),
            )
        })
    };
    let started = Instant::now();
    while started.elapsed() < WATCH {
        if acknowledged()? {
            return Ok(true);
        }
        if child.try_wait().map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!("Couldn't confirm the original app's exit: {error}. Version {v} was not marked failed."),
            )
        })?.is_some() {
            return acknowledged();
        }
        thread::sleep(Duration::from_millis(200));
    }
    // Still running but slow to draw (a very busy PC): don't second-guess it.
    Ok(true)
}

static LOG: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

fn log(line: &str) {
    use std::io::Write;
    if let Some(p) = LOG.get()
        && let Ok(mut f) = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(p)
    {
        let _ = writeln!(f, "{line}");
    }
}

/// Shows a message box, unless `LUCIS_ROVER_LAUNCHER_QUIET` is set (tests); always logged.
fn message(text: &str) {
    log(text);
    if std::env::var_os("LUCIS_ROVER_LAUNCHER_QUIET").is_some() {
        return;
    }
    lucis_rover_platform::desktop::show_warning("Lucis Rover File Manager", text);
}
