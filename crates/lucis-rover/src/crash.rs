//! Crash reports for fatal panics on the UI thread.
//!
//! The panic hook only records the details in memory: a panic that something on the UI thread
//! catches and survives must not leave a report behind. When a panic ends the window, `main`
//! writes the report to `crash-reports` beside the cache and shows a dialog offering to show it.
//! Panics on background threads are caught and reported by their owned tasks, as before.
//! Nothing is sent anywhere.

use std::{
    backtrace::Backtrace,
    path::{Path, PathBuf},
    sync::Mutex,
};

/// Reports kept on disk; older ones are deleted when a new one is written.
const KEEP_REPORTS: usize = 10;

static PENDING: Mutex<Option<String>> = Mutex::new(None);

/// Installs the hook, keeping the default one (which prints to stderr in debug builds).
pub fn install() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        if thread.name() == Some("main") {
            let message = info.payload_as_str().unwrap_or("non-text panic payload");
            let location = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "unknown".into());
            let backtrace = Backtrace::force_capture().to_string();
            lucis_rover_services::log!(Critical, "Panic at {location}: {message}\n{backtrace}");
            if let Ok(mut pending) = PENDING.lock() {
                pending.get_or_insert_with(|| report_text(message, &location, &backtrace));
            }
        }
        default(info);
    }));
}

/// After a fatal UI-thread panic: saves the recorded report and tells the user.
pub fn report_fatal_panic() {
    let Some(text) = PENDING.lock().ok().and_then(|mut pending| pending.take()) else {
        crate::win::show_error(
            "Lucis Rover stopped",
            "Lucis Rover stopped because of an internal error. No details were recorded.",
        );
        return;
    };
    let saved = report_dir()
        .ok_or_else(|| "no folder for application data".to_string())
        .and_then(|dir| save_report(&dir, &text, &stamp()));
    match saved {
        Ok(path) => {
            if crate::win::ask_error("Lucis Rover stopped", &dialog_text(&path))
                && let Err(error) = crate::win::reveal_in_explorer(&path)
            {
                crate::win::show_error(
                    "Couldn't show the crash report",
                    &format!("{error}\n\nThe report is at:\n{}", path.display()),
                );
            }
        }
        Err(error) => crate::win::show_error(
            "Lucis Rover stopped",
            &format!(
                "Lucis Rover stopped because of an internal error. The crash report couldn't be \
                 saved ({error}).\n\n{}",
                first_lines(&text, 12)
            ),
        ),
    }
}

/// For live checks only: `LUCIS_ROVER_TEST_PANIC=1` panics in the first frame.
pub fn test_panic_requested() -> bool {
    std::env::var_os("LUCIS_ROVER_TEST_PANIC").is_some_and(|value| value == "1")
}

fn report_dir() -> Option<PathBuf> {
    crate::platform::dirs::AppDirs::discover()
        .cache
        .map(|dir| dir.join("crash-reports"))
}

fn stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

fn report_text(message: &str, location: &str, backtrace: &str) -> String {
    let windows = crate::platform::system_info::windows_version()
        .unwrap_or_else(|error| format!("unknown ({error})"));
    format!(
        "Lucis Rover crash report\n\
         \n\
         Version: {version} ({arch})\n\
         Build: {build}\n\
         Windows: {windows}\n\
         Time: {time}\n\
         \n\
         Panic on the UI thread: {message}\n\
         Location: {location}\n\
         \n\
         Backtrace:\n{backtrace}\n",
        version = env!("CARGO_PKG_VERSION"),
        arch = std::env::consts::ARCH,
        build = option_env!("LUCIS_ROVER_BUILD_ID")
            .and_then(crate::build_metadata::checked_revision)
            .unwrap_or_else(|| "local".into()),
        time = chrono::Local::now().to_rfc3339(),
    )
}

fn dialog_text(path: &Path) -> String {
    format!(
        "Lucis Rover stopped because of an internal error. File operations that were running \
         may not have finished; check their destinations.\n\n\
         A crash report was saved on this PC (nothing was sent anywhere):\n{}\n\n\
         Attaching it to an issue on the project page helps fix the problem.\n\n\
         Show the report in File Explorer?",
        path.display()
    )
}

fn first_lines(text: &str, count: usize) -> String {
    text.lines().take(count).collect::<Vec<_>>().join("\n")
}

/// Writes `crash-<stamp>.txt` (with a counter if that name exists) and keeps the newest reports.
fn save_report(dir: &Path, text: &str, stamp: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let path = (0..100)
        .map(|n| match n {
            0 => dir.join(format!("crash-{stamp}.txt")),
            n => dir.join(format!("crash-{stamp}-{n}.txt")),
        })
        .find(|path| !path.exists())
        .ok_or_else(|| "too many reports with the same time".to_string())?;
    std::fs::write(&path, text).map_err(|error| format!("{}: {error}", path.display()))?;
    prune(dir, KEEP_REPORTS);
    Ok(path)
}

fn prune(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut reports: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("crash-") && name.ends_with(".txt"))
        })
        .collect();
    // The stamp sorts by time; ties keep the counter order.
    reports.sort();
    let excess = reports.len().saturating_sub(keep);
    for old in &reports[..excess] {
        let _ = std::fs::remove_file(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "lucis-crash-{name}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        ));
        let dir = PathBuf::from(dir.to_string_lossy().replace([' ', ':'], "_"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_report_names_the_version_the_panic_and_where_it_happened() {
        let text = report_text("index out of bounds", "src/views/topbar.rs:12:5", "0: main");
        assert!(text.contains(env!("CARGO_PKG_VERSION")));
        assert!(text.contains("Panic on the UI thread: index out of bounds"));
        assert!(text.contains("Location: src/views/topbar.rs:12:5"));
        assert!(text.contains("Backtrace:\n0: main"));
    }

    #[test]
    fn reports_never_overwrite_each_other_and_only_the_newest_are_kept() {
        let dir = temp_dir("prune");
        let first = save_report(&dir, "one", "20261226-120000").unwrap();
        let second = save_report(&dir, "two", "20261226-120000").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "one");
        std::fs::write(dir.join("notes.txt"), "kept").unwrap();
        for n in 0..KEEP_REPORTS + 3 {
            save_report(&dir, "later", &format!("20261227-1200{n:02}")).unwrap();
        }
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(
            left.iter().filter(|n| n.starts_with("crash-")).count(),
            KEEP_REPORTS
        );
        assert!(!first.exists(), "the oldest report is deleted");
        assert!(left.contains(&"notes.txt".to_string()), "other files stay");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_dialog_says_where_the_report_is_and_that_nothing_was_sent() {
        let text = dialog_text(Path::new(
            r"C:\Users\a\AppData\Local\LucisRover\crash-reports\crash-1.txt",
        ));
        assert!(text.contains(r"crash-reports\crash-1.txt"));
        assert!(text.contains("nothing was sent anywhere"));
        assert!(text.ends_with("Show the report in File Explorer?"));
    }
}
