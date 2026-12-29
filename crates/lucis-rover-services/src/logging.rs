//! Rolling log files for investigating problems.
//!
//! Each program writes `<App>_<YYYY-MM-DD>.log` in the logs folder, and `<App>_<YYYY-MM-DD>_002.log`
//! and up once a file reaches 10 MB. Logs of earlier months go into
//! `archive\<App>_<YYYY-MM>.zip`; the originals are deleted only after the archive is read back.
//! Archives older than the configured number of months are deleted, and logs plus archives are
//! kept under a total size cap. Below `Verbose`, file paths are replaced with `<path>`.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use serde::{Deserialize, Serialize};

/// How much to log, from least to most, named as in Windows event tracing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
pub enum Level {
    /// Only lines that are always written, such as start and exit.
    LogAlways,
    Critical,
    Error,
    Warning,
    #[default]
    Information,
    Verbose,
}

impl Level {
    pub const ALL: [Level; 6] = [
        Level::LogAlways,
        Level::Critical,
        Level::Error,
        Level::Warning,
        Level::Information,
        Level::Verbose,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Level::LogAlways => "LogAlways",
            Level::Critical => "Critical",
            Level::Error => "Error",
            Level::Warning => "Warning",
            Level::Information => "Information",
            Level::Verbose => "Verbose",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub level: Level,
    /// Archives older than this many months are deleted.
    pub archive_months: u32,
    /// Logs and archives together stay under this many bytes.
    pub total_bytes: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            level: Level::Information,
            archive_months: 12,
            total_bytes: 500 * 1024 * 1024,
        }
    }
}

pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
const ARCHIVE: &str = "archive";

struct Logger {
    dir: PathBuf,
    app: String,
    config: Config,
    max_file: u64,
    file: Option<(String, PathBuf, File)>,
}

impl Logger {
    fn new(dir: PathBuf, app: &str, config: Config, max_file: u64) -> Self {
        Self {
            dir,
            app: app.to_owned(),
            config,
            max_file,
            file: None,
        }
    }

    fn file_name(&self, day: &str, index: u32) -> PathBuf {
        self.dir.join(match index {
            1 => format!("{}_{day}.log", self.app),
            n => format!("{}_{day}_{n:03}.log", self.app),
        })
    }

    /// Today's file with room for `len` more bytes, opening the next number when one is full.
    fn target(&mut self, day: &str, len: u64) -> io::Result<&mut File> {
        let full = |path: &Path| fs::metadata(path).is_ok_and(|m| m.len() + len > self.max_file);
        let current =
            matches!(&self.file, Some((open_day, path, _)) if open_day == day && !full(path));
        if !current {
            fs::create_dir_all(&self.dir)?;
            let mut index = 1;
            // Another process may share the folder, so the disk, not a counter, decides.
            while full(&self.file_name(day, index)) {
                index += 1;
            }
            let path = self.file_name(day, index);
            let file = OpenOptions::new().create(true).append(true).open(&path)?;
            self.file = Some((day.to_owned(), path, file));
        }
        Ok(&mut self.file.as_mut().expect("opened above").2)
    }

    fn write(&mut self, level: Level, source: &str, text: &str) -> io::Result<()> {
        let now = chrono::Local::now();
        let day = now.format("%Y-%m-%d").to_string();
        let text = if self.config.level < Level::Verbose {
            redact_paths(text)
        } else {
            text.to_owned()
        };
        let line = format!(
            "{} [{}] {} {source}: {}\r\n",
            now.format("%Y-%m-%d %H:%M:%S%.3f"),
            level.label(),
            std::process::id(),
            text.replace(['\r', '\n'], " ")
        );
        // One write per line, so lines from several processes don't interleave.
        self.target(&day, line.len() as u64)?
            .write_all(line.as_bytes())
    }
}

/// Replaces Windows file paths (`C:\…`, `\\server\…`) with `<path>`.
pub fn redact_paths(text: &str) -> String {
    static PATH: OnceLock<regex::Regex> = OnceLock::new();
    PATH.get_or_init(|| {
        // A path ends at a quote, `<>|(`, a line end or `: ` (where an error reason follows).
        regex::Regex::new(r#"(?:\\\\\?\\)?(?:[A-Za-z]:\\|\\\\[^\\\s"']+\\)(?:[^"'<>|\r\n:(]|:\S)*"#)
            .expect("valid pattern")
    })
    .replace_all(text, "<path>")
    .into_owned()
}

/// The logs folder for programs that don't resolve the app's own folders (the launcher and the
/// elevated helper): `%LOCALAPPDATA%\LucisRover\logs`, or under `LUCIS_ROVER_CONFIG_DIR`.
pub fn default_dir() -> Option<PathBuf> {
    std::env::var_os("LUCIS_ROVER_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("LucisRover"))
        })
        .map(|dir| dir.join("logs"))
}

static LOGGER: OnceLock<Mutex<Logger>> = OnceLock::new();

/// Starts logging for this program, named `app` in file names (`LucisRover`,
/// `LucisRover.Helper`). Later calls are ignored.
pub fn init(dir: PathBuf, app: &str, config: Config) {
    let _ = LOGGER.set(Mutex::new(Logger::new(dir, app, config, MAX_FILE_BYTES)));
}

pub fn set_config(config: Config) {
    if let Some(logger) = LOGGER.get()
        && let Ok(mut logger) = logger.lock()
    {
        logger.config = config;
    }
}

pub fn enabled(level: Level) -> bool {
    LOGGER.get().is_some_and(|logger| {
        logger
            .lock()
            .is_ok_and(|logger| level <= logger.config.level)
    })
}

/// Writes one line; a log that can't be written must never stop the program.
pub fn write(level: Level, source: &str, text: &str) {
    if let Some(logger) = LOGGER.get()
        && let Ok(mut logger) = logger.lock()
        && level <= logger.config.level
    {
        let _ = logger.write(level, source, text);
    }
}

/// `log!(Warning, "Couldn't save {name}: {error}")`
#[macro_export]
macro_rules! log {
    ($level:ident, $($arg:tt)*) => {
        if $crate::logging::enabled($crate::logging::Level::$level) {
            $crate::logging::write(
                $crate::logging::Level::$level,
                module_path!(),
                &format!($($arg)*),
            );
        }
    };
}

/// Archives earlier months, deletes old archives and keeps the total under the cap. Run it from
/// a background task; it reads and writes whole log folders.
pub fn maintain() -> Vec<String> {
    let Some((dir, app, config)) = LOGGER.get().and_then(|logger| {
        logger
            .lock()
            .ok()
            .map(|l| (l.dir.clone(), l.app.clone(), l.config))
    }) else {
        return Vec::new();
    };
    let today = chrono::Local::now().date_naive();
    maintain_folder(
        &dir,
        &app,
        config,
        month_number(&today.format("%Y-%m").to_string()),
    )
}

/// Months since year 0 for `YYYY-MM`.
fn month_number(month: &str) -> Option<u32> {
    let (year, month) = month.split_once('-')?;
    let (year, month): (u32, u32) = (year.parse().ok()?, month.parse().ok()?);
    (1..=12).contains(&month).then_some(year * 12 + month - 1)
}

/// The `YYYY-MM-DD` day of one of `app`'s log files.
fn log_day<'a>(app: &str, name: &'a str) -> Option<&'a str> {
    let rest = name
        .strip_prefix(app)?
        .strip_prefix('_')?
        .strip_suffix(".log")?;
    let day = rest.get(..10)?;
    let suffix = &rest[10..];
    let numbered = suffix.is_empty()
        || suffix
            .strip_prefix('_')
            .is_some_and(|n| n.len() >= 3 && n.bytes().all(|b| b.is_ascii_digit()));
    (numbered && month_number(day.get(..7)?).is_some()).then_some(day)
}

/// The `YYYY-MM` month of one of `app`'s archives.
fn archive_month<'a>(app: &str, name: &'a str) -> Option<&'a str> {
    let rest = name
        .strip_prefix(app)?
        .strip_prefix('_')?
        .strip_suffix(".zip")?;
    let month = rest.get(..7)?;
    month_number(month).map(|_| month)
}

fn maintain_folder(dir: &Path, app: &str, config: Config, current: Option<u32>) -> Vec<String> {
    let mut problems = Vec::new();
    let Some(current) = current else {
        return problems;
    };
    let archive_dir = dir.join(ARCHIVE);
    let names = |dir: &Path| -> Vec<String> {
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect()
    };
    // Earlier months' logs, by month.
    let mut months: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for name in names(dir) {
        if let Some(day) = log_day(app, &name)
            && month_number(&day[..7]).is_some_and(|month| month < current)
        {
            months.entry(day[..7].to_owned()).or_default().push(name);
        }
    }
    for (month, mut files) in months {
        files.sort();
        if let Err(error) = archive_month_files(dir, &archive_dir, app, &month, &files) {
            problems.push(format!("Couldn't archive the logs of {month}: {error}"));
        }
    }
    // Archives past their age.
    for name in names(&archive_dir) {
        if let Some(month) = archive_month(app, &name).and_then(month_number)
            && current.saturating_sub(month) >= config.archive_months.max(1)
            && let Err(error) = fs::remove_file(archive_dir.join(&name))
        {
            problems.push(format!(
                "Couldn't delete the old log archive {name}: {error}"
            ));
        }
    }
    // The total cap: oldest archives first, then oldest logs; today's files stay.
    let today_prefix = names(dir)
        .iter()
        .filter_map(|name| log_day(app, name))
        .max()
        .map(str::to_owned);
    let mut files: Vec<(String, PathBuf, u64)> = names(&archive_dir)
        .into_iter()
        .filter(|name| archive_month(app, name).is_some())
        .map(|name| (format!("0{name}"), archive_dir.join(&name), 0))
        .chain(
            names(dir)
                .into_iter()
                .filter(|name| {
                    log_day(app, name).is_some_and(|day| Some(day) != today_prefix.as_deref())
                })
                .map(|name| (format!("1{name}"), dir.join(&name), 0)),
        )
        .collect();
    for file in &mut files {
        file.2 = fs::metadata(&file.1).map_or(0, |m| m.len());
    }
    files.sort();
    let today_bytes: u64 = names(dir)
        .iter()
        .filter(|name| {
            log_day(app, name).is_some() && log_day(app, name) == today_prefix.as_deref()
        })
        .map(|name| fs::metadata(dir.join(name)).map_or(0, |m| m.len()))
        .sum();
    let mut total = today_bytes + files.iter().map(|f| f.2).sum::<u64>();
    for (_, path, size) in files {
        if total <= config.total_bytes {
            break;
        }
        match fs::remove_file(&path) {
            Ok(()) => total -= size,
            Err(error) => problems.push(format!(
                "Couldn't delete {} to keep logs under their size limit: {error}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )),
        }
    }
    problems
}

/// Zips one month of logs, reads the archive back, then deletes the originals.
fn archive_month_files(
    dir: &Path,
    archive_dir: &Path,
    app: &str,
    month: &str,
    files: &[String],
) -> Result<(), String> {
    fs::create_dir_all(archive_dir).map_err(|e| e.to_string())?;
    let mut index = 1;
    let target = loop {
        let name = match index {
            1 => format!("{app}_{month}.zip"),
            n => format!("{app}_{month}_{n:03}.zip"),
        };
        let path = archive_dir.join(name);
        if !path.exists() {
            break path;
        }
        index += 1;
    };
    let partial = target.with_extension("zip.partial");
    let result = (|| -> Result<(), String> {
        let mut zip = zip::ZipWriter::new(File::create(&partial).map_err(|e| e.to_string())?);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for name in files {
            zip.start_file(name.as_str(), options)
                .map_err(|e| e.to_string())?;
            let mut source = File::open(dir.join(name)).map_err(|e| e.to_string())?;
            io::copy(&mut source, &mut zip).map_err(|e| e.to_string())?;
        }
        zip.finish()
            .map_err(|e| e.to_string())?
            .sync_all()
            .map_err(|e| e.to_string())?;
        let mut check = zip::ZipArchive::new(File::open(&partial).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        for name in files {
            let stored = check.by_name(name).map_err(|e| e.to_string())?.size();
            let original = fs::metadata(dir.join(name))
                .map_err(|e| e.to_string())?
                .len();
            if stored != original {
                return Err(format!("{name} didn't archive completely"));
            }
        }
        fs::rename(&partial, &target).map_err(|e| e.to_string())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&partial);
        return Err(error);
    }
    for name in files {
        fs::remove_file(dir.join(name)).map_err(|e| format!("{name}: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(
            format!(
                "lucis-logs-{name}-{}-{:?}",
                std::process::id(),
                std::time::SystemTime::now()
            )
            .replace([':', ' '], "_"),
        );
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_full_file_continues_in_a_numbered_one_and_levels_filter() {
        let dir = temp("roll");
        let mut logger = Logger::new(dir.clone(), "App", Config::default(), 200);
        for i in 0..6 {
            logger
                .write(
                    Level::Error,
                    "test",
                    &format!("line {i} {}", "x".repeat(40)),
                )
                .unwrap();
        }
        let day = chrono::Local::now().format("%Y-%m-%d").to_string();
        assert!(dir.join(format!("App_{day}.log")).is_file());
        assert!(dir.join(format!("App_{day}_002.log")).is_file());
        for entry in fs::read_dir(&dir).unwrap() {
            assert!(entry.unwrap().metadata().unwrap().len() <= 200);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn paths_are_hidden_below_verbose() {
        assert_eq!(
            redact_paths(r"Couldn't copy C:\Users\a\b.txt to \\srv\share\x: denied"),
            "Couldn't copy <path>: denied"
        );
        assert_eq!(redact_paths("no path here"), "no path here");
        let dir = temp("redact");
        let mut logger = Logger::new(dir.clone(), "App", Config::default(), MAX_FILE_BYTES);
        logger
            .write(Level::Error, "t", r"open C:\secret\file.txt")
            .unwrap();
        logger.config.level = Level::Verbose;
        logger
            .write(Level::Error, "t", r"open C:\secret\file.txt")
            .unwrap();
        let text: String = fs::read_dir(&dir)
            .unwrap()
            .map(|e| fs::read_to_string(e.unwrap().path()).unwrap())
            .collect();
        assert_eq!(text.matches("<path>").count(), 1);
        assert_eq!(text.matches(r"C:\secret").count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn earlier_months_are_zipped_old_archives_go_and_the_cap_holds() {
        let dir = temp("archive");
        for name in [
            "App_2026-10-03.log",
            "App_2026-10-03_002.log",
            "App_2026-11-30.log",
            "App_2026-12-01.log",
            "Other_2026-10-01.log",
            "App_notes.log",
        ] {
            fs::write(dir.join(name), "some log text\r\n").unwrap();
        }
        fs::create_dir_all(dir.join(ARCHIVE)).unwrap();
        fs::write(dir.join(ARCHIVE).join("App_2025-12.zip"), "old").unwrap();
        fs::write(dir.join(ARCHIVE).join("App_2026-01.zip"), "kept").unwrap();
        let config = Config {
            archive_months: 12,
            ..Config::default()
        };
        let problems = maintain_folder(&dir, "App", config, month_number("2026-12"));
        assert!(problems.is_empty(), "{problems:?}");
        let archive = dir.join(ARCHIVE);
        let october =
            zip::ZipArchive::new(File::open(archive.join("App_2026-10.zip")).unwrap()).unwrap();
        assert_eq!(october.len(), 2);
        assert!(archive.join("App_2026-11.zip").is_file());
        assert!(!archive.join("App_2025-12.zip").exists(), "a year old");
        assert!(archive.join("App_2026-01.zip").is_file(), "11 months old");
        assert!(!dir.join("App_2026-10-03.log").exists());
        assert!(dir.join("App_2026-12-01.log").is_file(), "this month stays");
        assert!(
            dir.join("Other_2026-10-01.log").is_file(),
            "another program's log"
        );
        assert!(dir.join("App_notes.log").is_file(), "not a log name");
        // A tiny cap removes archives first and keeps the newest day's log.
        let tiny = Config {
            total_bytes: 1,
            ..config
        };
        maintain_folder(&dir, "App", tiny, month_number("2026-12"));
        assert!(fs::read_dir(&archive).unwrap().next().is_none());
        assert!(dir.join("App_2026-12-01.log").is_file());
        fs::remove_dir_all(dir).unwrap();
    }
}
