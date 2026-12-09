//! `LucisRover.exe` in the install folder: starts the chosen app version. If a version has never
//! started before, it waits until its window has drawn; if it dies first, the version is marked
//! bad and the previous one starts instead, so a broken update can't lock the user out.

#![windows_subsystem = "windows"]

use std::{
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

use lucis_rover_launcher::Layout;

const WATCH: Duration = Duration::from_secs(45);

fn main() {
    if let Err(error) = run() {
        message(&format!(
            "Couldn't start Lucis Rover:\n\n{error}\n\nApp version metadata was not reset automatically."
        ));
        std::process::exit(1);
    }
}

fn run() -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let root = exe
        .parent()
        .ok_or_else(|| std::io::Error::other("The launcher has no installation folder."))?;
    let layout = Layout::new(root);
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
        log(&format!("starting {v}"));
        let ok = match start(&layout, &v) {
            Ok(child) => layout.is_healthy(&v) || started_ok(&layout, &v, child),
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

fn start(layout: &Layout, v: &str) -> std::io::Result<Child> {
    Command::new(layout.version_exe(v))
        .args(std::env::args_os().skip(1))
        .env("LUCIS_ROVER_LAUNCHER", layout.launcher())
        .spawn()
}

/// Waits for the app's "drew a window" marker. Returns false if the app exited without it.
fn started_ok(layout: &Layout, v: &str, mut child: Child) -> bool {
    let started = Instant::now();
    while started.elapsed() < WATCH {
        if layout.is_healthy(v) {
            return true;
        }
        if let Ok(Some(_)) = child.try_wait() {
            return layout.is_healthy(v);
        }
        thread::sleep(Duration::from_millis(200));
    }
    // Still running but slow to draw (a very busy PC): don't second-guess it.
    true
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
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
    }
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (t, c) = (wide(text), wide("Lucis Rover File Manager"));
    // MB_OK | MB_ICONWARNING
    unsafe {
        MessageBoxW(0, t.as_ptr(), c.as_ptr(), 0x30);
    }
}
