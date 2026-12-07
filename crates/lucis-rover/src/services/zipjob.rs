//! Compress to ZIP, 7z or tar (plain, gzip, xz, bzip2) and Extract all (ZIP, 7z, tar.*), run as
//! background jobs. Both report progress, honor pause/cancel, remove partial output when
//! cancelled, and undo only their confirmed entries, preserving later foreign children.

use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufWriter, Read, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use chrono::{Datelike, Local, Timelike};
use lucis_rover_core::{error::FsErrorKind, tasks::panic_message};
use lucis_rover_ops::{
    exec::{Control, Progress, Report, StepError},
    names::{UniqueStyle, unique_path},
    osfs,
    platform::is_dir_link,
};
use lucis_rover_platform::fs::FileReference;
use serde::{Deserialize, Serialize};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use crate::archive::output::{Outputs, diagnostic};

const CHUNK: usize = 256 * 1024;
const TICK: Duration = Duration::from_millis(80);

/// Already-compressed formats are stored as-is: deflating them wastes time for nothing.
const STORED: &[&str] = &[
    "7z", "aac", "apk", "avif", "bz2", "cab", "docx", "flac", "gif", "gz", "heic", "jar", "jpeg",
    "jpg", "m4a", "mkv", "mov", "mp3", "mp4", "msi", "ogg", "png", "pptx", "rar", "webm", "webp",
    "xlsx", "xz", "zip", "zst",
];

/// Where "Compress to ZIP" puts the archive: next to the first item, named after it.
pub(crate) fn zip_destination(sources: &[PathBuf]) -> Option<PathBuf> {
    let (dir, mut stem) = pack_name(sources)?;
    stem.push(".zip");
    Some(free_path(&dir, &stem, false))
}

/// The folder an archive of `sources` goes in and the name it gets (without extension).
pub(crate) fn pack_name(sources: &[PathBuf]) -> Option<(PathBuf, OsString)> {
    let first = sources.first()?;
    let dir = first.parent()?;
    let stem = if osfs::symlink_metadata(first).is_ok_and(|meta| meta.is_dir()) {
        first.file_name()?.to_owned()
    } else {
        first.file_stem()?.to_owned()
    };
    Some((dir.to_path_buf(), stem))
}

/// `dir\name`, or "name (2)" etc. when that's taken.
fn free_path(dir: &Path, name: &OsStr, is_dir: bool) -> PathBuf {
    let plain = dir.join(name);
    if osfs::symlink_metadata(&plain).is_err() {
        plain
    } else {
        unique_path(dir, name, is_dir, UniqueStyle::Numbered)
    }
}

/// The one folder every entry lives in, if there is one: such archives are extracted without
/// an extra level ("photos.zip" holding "photos\..." gives "photos", not "photos\photos").
fn single_root(names: &[String]) -> Option<&str> {
    let first = names.first()?.split('/').next()?;
    let inside = |n: &String| n.strip_prefix(first).is_some_and(|r| r.starts_with('/'));
    (names.iter().all(|n| n == first || inside(n)) && names.iter().any(inside)).then_some(first)
}

struct Run<'a> {
    control: &'a Control,
    progress: Progress,
    report: Report,
    last: Instant,
    send: &'a mut dyn FnMut(&Progress),
    observer_failed: bool,
}

impl<'a> Run<'a> {
    fn new(control: &'a Control, send: &'a mut dyn FnMut(&Progress)) -> Self {
        Self {
            control,
            progress: Progress::default(),
            report: Report::default(),
            last: Instant::now(),
            send,
            observer_failed: false,
        }
    }

    fn tick(&mut self, force: bool) {
        if !self.observer_failed && (force || self.last.elapsed() >= TICK) {
            self.last = Instant::now();
            if let Err(payload) = catch_unwind(AssertUnwindSafe(|| (self.send)(&self.progress))) {
                self.observer_failed = true;
                self.control.cancel();
                self.report.cancelled = true;
                self.fail_text(
                    "report archive progress for",
                    &self.progress.current.clone(),
                    format!("Archive progress failed: {}", panic_message(payload)),
                );
            }
        }
    }

    fn fail(&mut self, action: &'static str, path: &Path, err: &io::Error) {
        self.report.errors.push(diagnostic(action, path, err));
    }

    fn fail_text(&mut self, action: &'static str, path: &Path, reason: String) {
        self.report.errors.push(StepError {
            action,
            path: path.to_path_buf(),
            kind: FsErrorKind::Other,
            reason,
            detail: String::new(),
            holders: Vec::new(),
        });
    }

    fn attempt<T>(
        &mut self,
        action: &'static str,
        path: &Path,
        work: impl FnOnce(&mut Self) -> T,
    ) -> Option<T> {
        match catch_unwind(AssertUnwindSafe(|| work(self))) {
            Ok(result) => Some(result),
            Err(payload) => {
                self.control.cancel();
                self.report.cancelled = true;
                self.fail_text(
                    action,
                    path,
                    format!("Archive worker failed: {}", panic_message(payload)),
                );
                None
            }
        }
    }

    /// Copies `from` to `to` in chunks. `Ok(false)` means cancelled.
    fn pump(&mut self, from: &mut dyn Read, to: &mut dyn Write) -> io::Result<bool> {
        let mut buf = vec![0; CHUNK];
        loop {
            if !self.control.checkpoint() {
                return Ok(false);
            }
            let n = from.read(&mut buf)?;
            if n == 0 {
                return Ok(true);
            }
            to.write_all(&buf[..n])?;
            self.progress.bytes_done += n as u64;
            self.tick(false);
        }
    }

    /// Cleanup and history use actual creator objects, never recursive pathname deletion.
    fn finish(mut self, outputs: Outputs) -> Report {
        let failed = self.report.done == 0 && !self.report.errors.is_empty();
        outputs.finish(&mut self.report, self.control.is_cancelled() || failed);
        self.tick(true);
        self.report.cancelled = self.control.is_cancelled();
        self.report
    }
}

fn zip_time(t: SystemTime) -> Option<zip::DateTime> {
    let t: chrono::DateTime<Local> = t.into();
    zip::DateTime::from_date_and_time(
        u16::try_from(t.year()).ok()?,
        t.month() as u8,
        t.day() as u8,
        t.hour() as u8,
        t.minute() as u8,
        t.second() as u8,
    )
    .ok()
}

/// One file or folder to put in the archive.
struct Item {
    path: PathBuf,
    name: String,
    dir: bool,
    size: u64,
    modified: Option<SystemTime>,
}

/// Lists everything under the sources. Links to folders are skipped, like Explorer does.
fn gather(run: &mut Run, sources: &[PathBuf]) -> Vec<Item> {
    let mut items = Vec::new();
    let mut stack = Vec::new();
    for path in sources.iter().rev() {
        match path.file_name().and_then(OsStr::to_str) {
            Some(name) => stack.push((path.clone(), name.to_owned())),
            None => run.fail_text(
                "compress",
                path,
                "This native filename cannot be represented in the archive; rename it first."
                    .to_owned(),
            ),
        }
    }
    while let Some((path, name)) = stack.pop() {
        if run.control.is_cancelled() {
            break;
        }
        let meta = match osfs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                run.fail("read", &path, &e);
                continue;
            }
        };
        if is_dir_link(&meta) {
            continue;
        }
        let modified = meta.modified().ok();
        if meta.is_dir() {
            let mut children = match osfs::read_dir(&path) {
                Ok(rd) => {
                    let mut children = Vec::new();
                    for child in rd {
                        match child {
                            Ok(child) => children.push(child.path()),
                            Err(error) => run.fail("read", &path, &error),
                        }
                    }
                    children
                }
                Err(e) => {
                    run.fail("read", &path, &e);
                    continue;
                }
            };
            children.sort();
            for child in children.into_iter().rev() {
                match child.file_name().and_then(OsStr::to_str) {
                    Some(n) => stack.push((child.clone(), format!("{name}/{n}"))),
                    None => run.fail_text(
                        "compress",
                        &child,
                        "This native filename cannot be represented in the archive; rename it first."
                            .to_owned(),
                    ),
                }
            }
            items.push(Item {
                path,
                name,
                dir: true,
                size: 0,
                modified,
            });
        } else {
            let size = osfs::metadata(&path).map_or(meta.len(), |m| m.len());
            items.push(Item {
                path,
                name,
                dir: false,
                size,
                modified,
            });
        }
    }
    items
}

/// Archive formats "Compress to…" can write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) enum PackFormat {
    #[default]
    Zip,
    SevenZ,
    Tar,
    TarGz,
    TarXz,
    TarBz2,
}

impl PackFormat {
    pub const ALL: [Self; 6] = [
        Self::Zip,
        Self::SevenZ,
        Self::Tar,
        Self::TarGz,
        Self::TarXz,
        Self::TarBz2,
    ];

    pub fn ext(self) -> &'static str {
        match self {
            Self::Zip => ".zip",
            Self::SevenZ => ".7z",
            Self::Tar => ".tar",
            Self::TarGz => ".tar.gz",
            Self::TarXz => ".tar.xz",
            Self::TarBz2 => ".tar.bz2",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Zip => "ZIP — opens everywhere",
            Self::SevenZ => "7z — smallest, can be encrypted",
            Self::Tar => "tar — no compression",
            Self::TarGz => "tar.gz — Linux standard",
            Self::TarXz => "tar.xz — small, slower",
            Self::TarBz2 => "tar.bz2",
        }
    }

    /// The format whose extension `name` ends with.
    pub fn of_name(name: &str) -> Option<Self> {
        let lower = name.to_ascii_lowercase();
        // Longest first, so "x.tar.gz" isn't taken for plain tar.
        let mut all = Self::ALL;
        all.sort_by_key(|f| std::cmp::Reverse(f.ext().len()));
        all.into_iter().find(|f| lower.ends_with(f.ext()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) enum PackLevel {
    Fast,
    #[default]
    Normal,
    Best,
}

impl PackLevel {
    /// The 0–9 level most compressors understand.
    fn number(self) -> u32 {
        match self {
            Self::Fast => 1,
            Self::Normal => 6,
            Self::Best => 9,
        }
    }
}

/// How to compress: format, level and (7z only) a password.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Pack {
    pub format: PackFormat,
    pub level: PackLevel,
    pub password: String,
}

impl std::fmt::Debug for Pack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pack")
            .field("format", &self.format)
            .field("level", &self.level)
            .field("encrypted", &!self.password.is_empty())
            .finish()
    }
}

/// Reads a source file for an archive writer, counting progress and stopping on cancel.
struct Counted<'r, 'a> {
    file: File,
    run: &'r mut Run<'a>,
}

impl Read for Counted<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.run.control.checkpoint() {
            // Not `Interrupted`: readers retry that one.
            return Err(io::Error::other("cancelled"));
        }
        let n = self.file.read(buf)?;
        self.run.progress.bytes_done += n as u64;
        self.run.tick(false);
        Ok(n)
    }
}

/// Packs `sources` (siblings) into a new archive at `dest`.
pub(crate) fn compress(
    sources: &[PathBuf],
    dest: &Path,
    pack: &Pack,
    control: &Control,
    send: &mut dyn FnMut(&Progress),
) -> Report {
    let mut run = Run::new(control, send);
    run.progress.current = dest.to_path_buf();
    let items = gather(&mut run, sources);
    run.progress.bytes_total = items.iter().map(|i| i.size).sum();
    run.progress.steps_total = items.len() as u64;
    run.tick(true);
    if control.is_cancelled() || (items.is_empty() && !run.report.errors.is_empty()) {
        run.report.cancelled = control.is_cancelled();
        return run.report;
    }
    let mut outputs = match Outputs::file(dest) {
        Ok(outputs) => outputs,
        Err(e) => {
            run.fail("create", dest, &e);
            run.report.done = 0;
            return run.report;
        }
    };
    let written = run.attempt("compress", dest, |run| {
        let file = outputs.file_mut(0);
        match pack.format {
            PackFormat::Zip => write_zip(run, &items, file, dest, pack.level),
            PackFormat::SevenZ => write_7z(run, &items, file, dest, pack),
            tar => write_tar(run, &items, file, dest, tar, pack.level),
        }
    });
    let complete = written
        .flatten()
        .is_some_and(|written| written > 0 || items.is_empty());
    if complete {
        outputs.complete(0);
    }
    run.report.done = u64::from(complete);
    run.report.bytes = run.progress.bytes_done;
    run.finish(outputs)
}

/// Bookkeeping after one item: an error is reported and its bytes counted as done.
fn item_done(run: &mut Run, item: &Item, result: io::Result<()>, written: &mut u64) {
    match result {
        Ok(()) => *written += 1,
        Err(_) if run.control.is_cancelled() => {}
        Err(e) => {
            run.fail("compress", &item.path, &e);
            run.progress.bytes_done += item.size;
        }
    }
    run.progress.steps_done += 1;
    if run.progress.steps_done < run.progress.steps_total {
        run.tick(false);
    }
}

fn write_zip(
    run: &mut Run,
    items: &[Item],
    file: &mut File,
    dest: &Path,
    level: PackLevel,
) -> Option<u64> {
    let mut zip = ZipWriter::new(BufWriter::new(file));
    let mut written = 0u64;
    for item in items {
        if run.control.is_cancelled() {
            break;
        }
        run.progress.current = item.path.clone();
        let method = stored_or_deflated(&item.path);
        let mut options = SimpleFileOptions::default()
            .compression_method(method)
            .large_file(item.size >= u32::MAX as u64);
        if method == CompressionMethod::Deflated {
            options = options.compression_level(Some(i64::from(level.number())));
        }
        if let Some(t) = item.modified.and_then(zip_time) {
            options = options.last_modified_time(t);
        }
        let result = if item.dir {
            zip.add_directory(format!("{}/", item.name), options)
                .map_err(io::Error::other)
        } else {
            match osfs::open_snapshot(&item.path) {
                Ok(mut src) => match zip.start_file(item.name.as_str(), options) {
                    Ok(()) => run.pump(&mut src, &mut zip).map(|_| ()),
                    Err(e) => Err(io::Error::other(e)),
                },
                Err(e) => Err(e),
            }
        };
        item_done(run, item, result, &mut written);
    }
    if run.control.is_cancelled() {
        return None;
    }
    let flushed = zip
        .finish()
        .map_err(io::Error::other)
        .and_then(|mut w| w.flush());
    if let Err(e) = flushed {
        run.fail("write", dest, &e);
        return None;
    }
    Some(written)
}

fn write_7z(
    run: &mut Run,
    items: &[Item],
    file: &mut File,
    dest: &Path,
    pack: &Pack,
) -> Option<u64> {
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter, encoder_options};
    let mut sz = match ArchiveWriter::new(BufWriter::new(file)) {
        Ok(w) => w,
        Err(e) => {
            run.fail_text("create", dest, e.to_string());
            return None;
        }
    };
    let lzma2 = encoder_options::Lzma2Options::from_level(pack.level.number()).into();
    if pack.password.is_empty() {
        sz.set_content_methods(vec![lzma2]);
    } else {
        // File names are encrypted too (the writer's default).
        let aes = encoder_options::AesEncoderOptions::new(pack.password.as_str().into());
        sz.set_content_methods(vec![aes.into(), lzma2]);
    }
    let mut written = 0u64;
    for item in items {
        if run.control.is_cancelled() {
            break;
        }
        run.progress.current = item.path.clone();
        let entry = ArchiveEntry::from_path(osfs::os_path(&item.path), item.name.clone());
        let result = if item.dir {
            sz.push_archive_entry::<File>(entry, None)
                .map(|_| ())
                .map_err(|e| io::Error::other(e.to_string()))
        } else {
            let file = match osfs::open_snapshot(&item.path) {
                Ok(f) => f,
                Err(e) => {
                    item_done(run, item, Err(e), &mut written);
                    continue;
                }
            };
            sz.push_archive_entry(
                entry,
                Some(Counted {
                    file,
                    run: &mut *run,
                }),
            )
            .map(|_| ())
            .map_err(|e| io::Error::other(e.to_string()))
        };
        let failed = result.is_err();
        item_done(run, item, result, &mut written);
        // The archive can't skip a half-written entry.
        if failed {
            return None;
        }
    }
    if run.control.is_cancelled() {
        return None;
    }
    if let Err(e) = sz.finish().and_then(|mut w| w.flush()) {
        run.fail("write", dest, &e);
        return None;
    }
    Some(written)
}

/// The compression layer under a tar stream.
enum TarSink<'a> {
    Plain(BufWriter<&'a mut File>),
    Gz(flate2::write::GzEncoder<BufWriter<&'a mut File>>),
    Xz(Box<lzma_rust2::XzWriter<BufWriter<&'a mut File>>>),
    Bz(bzip2::write::BzEncoder<BufWriter<&'a mut File>>),
}

impl Write for TarSink<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(w) => w.write(buf),
            Self::Gz(w) => w.write(buf),
            Self::Xz(w) => w.write(buf),
            Self::Bz(w) => w.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(w) => w.flush(),
            Self::Gz(w) => w.flush(),
            Self::Xz(w) => w.flush(),
            Self::Bz(w) => w.flush(),
        }
    }
}

impl<'a> TarSink<'a> {
    fn new(file: &'a mut File, format: PackFormat, level: PackLevel) -> io::Result<Self> {
        let out = BufWriter::new(file);
        let n = level.number();
        Ok(match format {
            PackFormat::TarGz => Self::Gz(flate2::write::GzEncoder::new(
                out,
                flate2::Compression::new(n),
            )),
            PackFormat::TarXz => Self::Xz(Box::new(lzma_rust2::XzWriter::new(
                out,
                lzma_rust2::XzOptions::with_preset(n),
            )?)),
            PackFormat::TarBz2 => Self::Bz(bzip2::write::BzEncoder::new(
                out,
                bzip2::Compression::new(n),
            )),
            _ => Self::Plain(out),
        })
    }

    /// Ends the compressed stream and flushes the file.
    fn finish(self) -> io::Result<()> {
        let mut out = match self {
            Self::Plain(w) => w,
            Self::Gz(w) => w.finish()?,
            Self::Xz(w) => w.finish()?,
            Self::Bz(w) => w.finish()?,
        };
        out.flush()
    }
}

fn write_tar(
    run: &mut Run,
    items: &[Item],
    file: &mut File,
    dest: &Path,
    format: PackFormat,
    level: PackLevel,
) -> Option<u64> {
    let sink = match TarSink::new(file, format, level) {
        Ok(s) => s,
        Err(e) => {
            run.fail("create", dest, &e);
            return None;
        }
    };
    let mut tar = tar::Builder::new(sink);
    let mut written = 0u64;
    for item in items {
        if run.control.is_cancelled() {
            break;
        }
        run.progress.current = item.path.clone();
        let mut header = tar::Header::new_gnu();
        let mtime = item
            .modified
            .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        header.set_mtime(mtime);
        let result = if item.dir {
            header.set_entry_type(tar::EntryType::Directory);
            header.set_mode(0o755);
            header.set_size(0);
            tar.append_data(&mut header, format!("{}/", item.name), io::empty())
        } else {
            header.set_entry_type(tar::EntryType::Regular);
            header.set_mode(0o644);
            header.set_size(item.size);
            let file = match osfs::open_snapshot(&item.path) {
                Ok(f) => f,
                Err(e) => {
                    item_done(run, item, Err(e), &mut written);
                    continue;
                }
            };
            tar.append_data(
                &mut header,
                &item.name,
                Counted {
                    file,
                    run: &mut *run,
                },
            )
        };
        let failed = result.is_err();
        item_done(run, item, result, &mut written);
        // A half-written entry leaves the stream unusable.
        if failed {
            return None;
        }
    }
    if run.control.is_cancelled() {
        return None;
    }
    if let Err(e) = tar.into_inner().and_then(TarSink::finish) {
        run.fail("write", dest, &e);
        return None;
    }
    Some(written)
}
fn stored_or_deflated(path: &Path) -> CompressionMethod {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if STORED.contains(&ext.as_str()) {
        CompressionMethod::Stored
    } else {
        CompressionMethod::Deflated
    }
}

/// Unpacks `archive` (any [`crate::archive::Format`]) into a new folder next to it, named after
/// the archive (or after its single top-level folder). Unsafe names, links and devices are skipped.
pub(crate) fn extract(
    archive: &Path,
    control: &Control,
    send: &mut dyn FnMut(&Progress),
) -> Report {
    let mut run = Run::new(control, send);
    run.progress.current = archive.to_path_buf();
    run.tick(true);
    if control.is_cancelled() {
        run.report.cancelled = true;
        return run.report;
    }
    // ZIP and 7z have a directory up front; tar is read through once here.
    let source = match FileReference::open_snapshot(archive) {
        Ok(source) => source,
        Err(error) => {
            run.fail("open", archive, &error);
            return run.report;
        }
    };
    let catalog = match run.attempt("read", archive, |_| {
        source
            .read_snapshot()
            .map_err(|error| error.to_string())
            .and_then(|file| {
                crate::archive::catalog_file(archive, file, usize::MAX, &|| !control.is_cancelled())
            })
    }) {
        Some(Ok(catalog)) => catalog,
        Some(Err(reason)) => {
            run.fail_text("open", archive, reason);
            return run.report;
        }
        None => return run.report,
    };
    if control.is_cancelled() {
        run.report.cancelled = true;
        return run.report;
    }
    run.progress.steps_total = catalog.entries.len() as u64;
    run.progress.bytes_total = catalog.entries.iter().filter_map(|e| e.size).sum();
    run.tick(true);
    if control.is_cancelled() {
        run.report.cancelled = true;
        return run.report;
    }
    let names: Vec<String> = catalog.entries.into_iter().map(|e| e.name).collect();
    let root = single_root(&names).map(str::to_owned);
    let stem = archive.file_stem().unwrap_or(OsStr::new("Extracted"));
    let stem = if Path::new(stem)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("tar"))
        && matches!(
            crate::archive::format(archive),
            Some(crate::archive::Format::Tar(_))
        ) {
        Path::new(stem).file_stem().unwrap_or(stem)
    } else {
        stem
    };
    let folder = root.as_deref().map_or(stem, OsStr::new);
    let dest = free_path(archive.parent().unwrap_or(Path::new(".")), folder, true);
    let mut outputs = match Outputs::directory(&dest) {
        Ok(outputs) => outputs,
        Err(error) => {
            run.fail("create", &dest, &error);
            return run.report;
        }
    };
    run.progress.current = dest.clone();
    run.tick(true);
    let mut written = 0u64;
    let mut cancelled = false;
    let walked = run.attempt("extract", archive, |run| {
        let file = source.read_snapshot().map_err(|error| error.to_string())?;
        crate::archive::walk_file(archive, file, &mut |visit| {
            use crate::archive::{Next, Visit};
            if !run.control.checkpoint() {
                cancelled = true;
                return Next::Stop;
            }
            let (entry, reader) = match visit {
                Visit::Skipped => {
                    run.report.skipped += 1;
                    return Next::Continue;
                }
                Visit::Error(name, reason) => {
                    run.fail_text("extract", &archive.join(name), reason);
                    return Next::Continue;
                }
                Visit::Dir(e) => (e, None),
                Visit::File(e, r) => (e, Some(r)),
            };
            run.progress.steps_done += 1;
            let mut name = entry.name;
            if let Some(root) = &root {
                match name
                    .strip_prefix(root.as_str())
                    .and_then(|r| r.strip_prefix('/'))
                {
                    Some(rest) => name = rest.to_owned(),
                    // The root folder's own entry.
                    None => return Next::Continue,
                }
            }
            let target = name.split('/').fold(dest.clone(), |p, c| p.join(c));
            run.progress.current = target.clone();
            let Some(reader) = reader else {
                match outputs.create_directory(&name) {
                    Ok(_) => written += 1,
                    Err(error) => run.fail("create", &target, &error),
                }
                return Next::Continue;
            };
            let result = (|| {
                let index = outputs.create_file(&name)?;
                let mut out = BufWriter::new(outputs.file_mut(index));
                let done = run.pump(reader, &mut out)?;
                let file = out.into_inner().map_err(|e| e.into_error())?;
                if let Some(t) = entry.modified
                    && let Err(error) = file.set_modified(t)
                {
                    run.report.warnings.push(diagnostic(
                        "set the extracted timestamp on",
                        &target,
                        &error,
                    ));
                }
                if done {
                    outputs.complete(index);
                }
                Ok::<bool, io::Error>(done)
            })();
            match result {
                Ok(true) => {
                    written += 1;
                    Next::Continue
                }
                Ok(false) => {
                    cancelled = true;
                    Next::Stop
                }
                Err(e) => {
                    run.fail("extract", &target, &e);
                    run.progress.bytes_done += entry.size.unwrap_or(0);
                    Next::Continue
                }
            }
        })
    });
    if let Some(Err(reason)) = walked
        && !cancelled
    {
        run.fail_text("extract", archive, reason);
    }
    run.report.done = u64::from(written > 0 || names.is_empty());
    run.report.bytes = run.progress.bytes_done;
    run.finish(outputs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lucis_rover_core::tasks::CancelToken;
    use lucis_rover_ops::{
        exec::{self, Conflict, ErrorChoice, Observer, Options, Resolution},
        platform::remove_all,
        platform::{Platform, RestoreReceipt, TrashError, TrashReceipt, TrashResult},
        step::{OwnedFile, Step, Ticket},
    };
    use lucis_rover_platform::fs::{FileIdentity, FileReference};
    use std::{
        cell::Cell,
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let stamp = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "lucis-rover-{tag}-{}-{stamp}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            if let Err(error) = remove_all(&self.0) {
                eprintln!(
                    "Owned archive fixture cleanup failed at {}: {error}",
                    self.0.display()
                );
            }
        }
    }

    struct Bin {
        directory: PathBuf,
        next: Cell<u64>,
    }

    impl Bin {
        fn new(parent: &Path) -> Self {
            let directory = parent.join("owned-bin");
            fs::create_dir(&directory).unwrap();
            Self {
                directory,
                next: Cell::new(0),
            }
        }

        fn recycle(
            &self,
            paths: Vec<(PathBuf, Option<FileIdentity>)>,
            cancel: &CancelToken,
        ) -> TrashResult {
            let mut receipts = Vec::new();
            for (path, expected) in paths {
                let result = (|| {
                    if cancel.is_cancelled() {
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                    }
                    let reference = FileReference::open(&path)?;
                    if expected.is_some_and(|expected| expected != reference.identity()) {
                        return Err(io::Error::other("the confirmed output was replaced"));
                    }
                    self.next.set(self.next.get() + 1);
                    let handle = self.directory.join(self.next.get().to_string());
                    reference.move_at_no_replace(&path, &handle)?;
                    Ok(Ticket {
                        original: path.clone(),
                        handle,
                    })
                })();
                match result {
                    Ok(ticket) => receipts.push(TrashReceipt {
                        requested: path,
                        ticket,
                        complete: true,
                    }),
                    Err(error) => {
                        let mut error = TrashError::new(path, error);
                        error.receipts = receipts;
                        return Err(error);
                    }
                }
            }
            Ok(receipts)
        }
    }

    impl Platform for Bin {
        fn trash(&self, paths: &[PathBuf], cancel: &CancelToken) -> TrashResult {
            self.recycle(paths.iter().map(|p| (p.clone(), None)).collect(), cancel)
        }

        fn trash_owned(&self, files: &[OwnedFile], cancel: &CancelToken) -> TrashResult {
            self.recycle(
                files
                    .iter()
                    .map(|f| (f.path.clone(), Some(f.identity)))
                    .collect(),
                cancel,
            )
        }

        fn restore(&self, ticket: &Ticket, destination: &Path) -> io::Result<RestoreReceipt> {
            let reference = FileReference::open(&ticket.handle)?;
            reference.move_at_no_replace(&ticket.handle, destination)?;
            Ok(RestoreReceipt {
                destination: Some(reference.identity()),
                cleanup_error: None,
            })
        }
    }

    struct SkipErrors;

    impl Observer for SkipErrors {
        fn progress(&mut self, _: &Progress) {}
        fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
            (Resolution::KeepBoth, false)
        }
        fn error(&mut self, _: &StepError) -> ErrorChoice {
            ErrorChoice::Skip
        }
    }

    fn history(steps: Vec<Step>, bin: &Bin) -> Report {
        exec::execute(
            steps,
            bin,
            Options::default(),
            &Control::default(),
            &mut SkipErrors,
        )
    }

    #[test]
    fn cancelled_compression_never_removes_a_replacement_destination() {
        let tmp = TempDir::new("archive-cancel-replacement");
        let source = tmp.path().join("source.bin");
        fs::write(&source, vec![7; CHUNK * 2]).unwrap();
        let dest = tmp.path().join("output.zip");
        let moved = tmp.path().join("moved-output.zip");
        let control = Control::default();
        let mut replaced = false;
        let report = compress(
            std::slice::from_ref(&source),
            &dest,
            &Pack::default(),
            &control,
            &mut |p| {
                if p.bytes_done == 0 {
                    std::thread::sleep(TICK + Duration::from_millis(10));
                } else if !replaced {
                    fs::rename(&dest, &moved).unwrap();
                    fs::write(&dest, b"foreign archive").unwrap();
                    replaced = true;
                    control.cancel();
                }
            },
        );
        assert!(replaced && report.cancelled);
        assert_eq!(fs::read(&dest).unwrap(), b"foreign archive");
        assert!(
            !moved.exists(),
            "owned partial output should have been cleaned by handle"
        );
        assert_eq!(fs::read(source).unwrap(), vec![7; CHUNK * 2]);
    }

    #[test]
    fn cancelled_extraction_preserves_foreign_children_and_replacement_roots() {
        for replace_root in [false, true] {
            let tmp = TempDir::new("archive-extract-foreign");
            let archive = tmp.path().join("input.zip");
            let mut zip = ZipWriter::new(File::create(&archive).unwrap());
            zip.start_file("item.bin", SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&vec![9; CHUNK * 2]).unwrap();
            zip.finish().unwrap();
            let root = tmp.path().join("input");
            let moved = tmp.path().join("moved-input");
            let control = Control::default();
            let mut injected = false;
            let report = extract(&archive, &control, &mut |p| {
                if !injected
                    && if replace_root {
                        p.current == root
                    } else {
                        p.bytes_done > 0
                    }
                {
                    if replace_root {
                        fs::rename(&root, &moved).unwrap();
                        fs::create_dir(&root).unwrap();
                    }
                    fs::write(root.join("foreign.txt"), b"foreign bytes").unwrap();
                    injected = true;
                    control.cancel();
                } else if p.bytes_done == 0 {
                    std::thread::sleep(TICK + Duration::from_millis(10));
                }
            });
            assert!(injected && report.cancelled);
            assert_eq!(
                fs::read(root.join("foreign.txt")).unwrap(),
                b"foreign bytes"
            );
            assert!(!root.join("item.bin").exists());
            if replace_root {
                assert!(!moved.exists());
            } else {
                assert!(
                    !report.warnings.is_empty(),
                    "retained foreign contents must be reported"
                );
            }
        }
    }

    #[test]
    fn extraction_keeps_creating_in_its_actual_root_after_path_replacement() {
        let tmp = TempDir::new("archive-root-replacement");
        let archive = tmp.path().join("input.zip");
        let mut zip = ZipWriter::new(File::create(&archive).unwrap());
        zip.start_file("inner/item.txt", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"owned bytes").unwrap();
        zip.add_directory("empty/", SimpleFileOptions::default())
            .unwrap();
        zip.finish().unwrap();
        let root = tmp.path().join("input");
        let moved = tmp.path().join("moved-input");
        let mut injected = false;
        let report = extract(&archive, &Control::default(), &mut |progress| {
            if !injected && progress.current == root {
                fs::rename(&root, &moved).unwrap();
                fs::create_dir(&root).unwrap();
                fs::create_dir(root.join("inner")).unwrap();
                fs::write(root.join("inner").join("item.txt"), b"foreign bytes").unwrap();
                injected = true;
            }
        });
        assert!(injected && report.irreversible && !report.undoable);
        assert!(!report.warnings.is_empty() && !report.uncertain_paths.is_empty());
        assert_eq!(
            fs::read(root.join("inner").join("item.txt")).unwrap(),
            b"foreign bytes"
        );
        assert_eq!(
            fs::read(moved.join("inner").join("item.txt")).unwrap(),
            b"owned bytes"
        );
        assert!(moved.join("empty").is_dir());
        assert!(!root.join("empty").exists());
    }

    #[test]
    fn codec_panic_cleans_only_creator_objects_and_retains_foreign_children() {
        let tmp = TempDir::new("archive-codec-panic");
        let root = tmp.path().join("output");
        let mut outputs = Outputs::directory(&root).unwrap();
        let mut send = |_: &Progress| {};
        let control = Control::default();
        let mut run = Run::new(&control, &mut send);
        let outcome: Option<()> = run.attempt("extract", &root, |_| {
            let file = outputs.create_file("inner/item").unwrap();
            outputs.file_mut(file).write_all(b"partial bytes").unwrap();
            fs::write(root.join("inner").join("foreign"), b"foreign bytes").unwrap();
            panic!("codec failed after writing");
        });
        assert!(outcome.is_none());
        let report = run.finish(outputs);
        assert!(report.cancelled && report.undoable && !report.irreversible);
        assert!(!report.errors.is_empty() && !report.warnings.is_empty());
        assert!(!root.join("inner").join("item").exists());
        assert_eq!(
            fs::read(root.join("inner").join("foreign")).unwrap(),
            b"foreign bytes"
        );
        let undone = history(report.undo, &Bin::new(tmp.path()));
        assert!(undone.errors.is_empty(), "{:?}", undone.errors);
        assert_eq!(
            fs::read(root.join("inner").join("foreign")).unwrap(),
            b"foreign bytes"
        );
    }

    #[test]
    fn extraction_holds_the_same_archive_snapshot_through_catalog_and_walk() {
        let tmp = TempDir::new("archive-source-snapshot");
        let source = tmp.path().join("item.txt");
        fs::write(&source, b"snapshot bytes").unwrap();
        let archive = tmp.path().join("input.zip");
        let packed = compress(
            &[source],
            &archive,
            &Pack::default(),
            &Control::default(),
            &mut |_| {},
        );
        assert!(packed.errors.is_empty());
        let mut attempted = false;
        let report = extract(&archive, &Control::default(), &mut |progress| {
            if progress.steps_total > 0 && !attempted {
                assert!(fs::rename(&archive, tmp.path().join("old.zip")).is_err());
                assert!(fs::write(&archive, b"replacement archive").is_err());
                attempted = true;
            }
        });
        assert!(attempted && report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(
            fs::read(report.results[0].join("item.txt")).unwrap(),
            b"snapshot bytes"
        );
    }

    #[test]
    fn native_archive_paths_survive_without_lossy_aliases() {
        use std::os::windows::ffi::OsStringExt;
        let tmp = TempDir::new("archive-native-names");
        let native = OsString::from_wide(&[0xd800, b'x' as u16, b'.' as u16, b' ' as u16]);
        let folder = tmp.path().join(&native);
        osfs::create_dir(&folder).unwrap();
        let source = folder.join("item.txt");
        osfs::write(&source, b"native bytes").unwrap();
        for (index, format) in PackFormat::ALL.into_iter().enumerate() {
            let mut name = native.clone();
            name.push(format.ext());
            let archive = tmp.path().join(name);
            let packed = compress(
                std::slice::from_ref(&source),
                &archive,
                &Pack {
                    format,
                    ..Pack::default()
                },
                &Control::default(),
                &mut |_| {},
            );
            assert!(packed.errors.is_empty(), "{format:?}: {:?}", packed.errors);
            let extracted = extract(&archive, &Control::default(), &mut |_| {});
            assert!(
                extracted.errors.is_empty(),
                "{format:?}: {:?}",
                extracted.errors
            );
            let mut expected = native.clone();
            expected.push(format!(" ({})", index + 2));
            assert_eq!(extracted.results, vec![tmp.path().join(expected)]);
            assert_eq!(
                osfs::read(&extracted.results[0].join("item.txt")).unwrap(),
                b"native bytes"
            );
        }
        assert!(
            osfs::symlink_metadata(&tmp.path().join(native.to_string_lossy().as_ref())).is_err()
        );

        let source = tmp.path().join(&native);
        let destination = zip_destination(std::slice::from_ref(&source)).unwrap();
        let rejected = compress(
            &[source],
            &destination,
            &Pack::default(),
            &Control::default(),
            &mut |_| {},
        );
        assert!(!rejected.errors.is_empty() && rejected.done == 0);
        assert!(!destination.exists());
        let mut name = native.clone();
        name.push(".zip");
        assert!(
            osfs::metadata(&tmp.path().join(name)).is_ok(),
            "an existing native archive was modified"
        );
        let mut name = native;
        name.push(".gz");
        let single = tmp.path().join(name);
        osfs::write(&single, crate::archive::tests::gzip(b"single bytes")).unwrap();
        let rejected = extract(&single, &Control::default(), &mut |_| {});
        assert!(!rejected.errors.is_empty() && rejected.results.is_empty());
    }

    #[test]
    fn final_archive_progress_panic_retains_the_completed_output_and_inverse() {
        let tmp = TempDir::new("archive-final-panic");
        let source = tmp.path().join("source.txt");
        fs::write(&source, b"source bytes").unwrap();
        let dest = tmp.path().join("output.zip");
        let mut panicked = false;
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            compress(
                &[source],
                &dest,
                &Pack::default(),
                &Control::default(),
                &mut |p| {
                    if p.steps_total != 0 && p.steps_done == p.steps_total && !panicked {
                        panicked = true;
                        panic!("archive progress failed");
                    }
                },
            )
        }));
        assert!(outcome.is_ok(), "the completed archive outcome was dropped");
        let report = outcome.unwrap();
        assert!(panicked && report.cancelled && report.undoable && !report.irreversible);
        assert_eq!(report.done, 1);
        assert!(!report.errors.is_empty());
        let mut zip = zip::ZipArchive::new(File::open(&dest).unwrap()).unwrap();
        let mut bytes = Vec::new();
        zip.by_name("source.txt")
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, b"source bytes");
        drop(zip);
        let undone = history(report.undo, &Bin::new(tmp.path()));
        assert!(undone.errors.is_empty(), "{:?}", undone.errors);
        assert!(!dest.exists());
    }

    #[test]
    fn extracted_output_undo_redo_preserves_later_foreign_children() {
        let tmp = TempDir::new("archive-owned-history");
        let archive = tmp.path().join("input.zip");
        let mut zip = ZipWriter::new(File::create(&archive).unwrap());
        zip.start_file("inner/item.txt", SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"owned bytes").unwrap();
        zip.add_directory("empty/", SimpleFileOptions::default())
            .unwrap();
        zip.finish().unwrap();
        let report = extract(&archive, &Control::default(), &mut |_| {});
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let root = report.results[0].clone();
        fs::write(root.join("inner").join("foreign.txt"), b"later bytes").unwrap();
        let bin = Bin::new(tmp.path());
        let undo: Vec<Step> =
            serde_json::from_str(&serde_json::to_string(&report.undo).unwrap()).unwrap();
        let undone = history(undo, &bin);
        assert!(undone.errors.is_empty(), "{:?}", undone.errors);
        assert_eq!(
            fs::read(root.join("inner").join("foreign.txt")).unwrap(),
            b"later bytes"
        );
        assert!(!root.join("inner").join("item.txt").exists());
        let redone = history(undone.undo, &bin);
        assert!(redone.errors.is_empty(), "{:?}", redone.errors);
        assert_eq!(
            fs::read(root.join("inner").join("item.txt")).unwrap(),
            b"owned bytes"
        );
        assert_eq!(
            fs::read(root.join("inner").join("foreign.txt")).unwrap(),
            b"later bytes"
        );
        assert!(root.join("empty").is_dir());
    }

    #[test]
    fn compress_then_extract_round_trips_a_folder() {
        let tmp = TempDir::new("zipjob");
        let src = tmp.path().join("photos");
        fs::create_dir_all(src.join("inner")).unwrap();
        fs::write(src.join("a.txt"), "hello").unwrap();
        fs::write(src.join("inner").join("b.jpg"), vec![7u8; 300_000]).unwrap();

        let control = Control::default();
        let dest = zip_destination(std::slice::from_ref(&src)).unwrap();
        assert_eq!(dest, tmp.path().join("photos.zip"));
        let report = compress(
            std::slice::from_ref(&src),
            &dest,
            &Pack::default(),
            &control,
            &mut |_| {},
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.results, vec![dest.clone()]);
        let bin = Bin::new(tmp.path());
        let undo = history(report.undo, &bin);
        assert!(undo.errors.is_empty(), "{:?}", undo.errors);
        assert!(!dest.exists());
        let redo = history(undo.undo, &bin);
        assert!(redo.errors.is_empty(), "{:?}", redo.errors);
        assert!(dest.exists());

        // Everything is inside "photos/", so it's extracted without an extra level.
        let report = extract(&dest, &control, &mut |_| {});
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let root = tmp.path().join("photos (2)");
        assert_eq!(report.results, vec![root.clone()]);
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "hello");
        assert_eq!(
            fs::read(root.join("inner").join("b.jpg")).unwrap().len(),
            300_000
        );
    }

    #[test]
    fn extract_skips_paths_that_escape_the_folder() {
        let tmp = TempDir::new("zipjob-evil");
        let archive = tmp.path().join("evil.zip");
        let mut zip = ZipWriter::new(File::create(&archive).unwrap());
        let o = SimpleFileOptions::default();
        zip.start_file("../escape.txt", o).unwrap();
        zip.write_all(b"x").unwrap();
        zip.start_file("ok.txt", o).unwrap();
        zip.write_all(b"y").unwrap();
        zip.finish().unwrap();

        let out = tmp.path().join("evil");
        let report = extract(&archive, &Control::default(), &mut |_| {});
        assert_eq!(report.skipped, 1);
        assert!(out.join("ok.txt").exists());
        assert!(!tmp.path().join("escape.txt").exists());
    }

    #[test]
    fn extracts_tar_gz_into_a_folder_named_after_it() {
        use crate::archive::tests::{gzip, sample_tar};
        let tmp = TempDir::new("zipjob-tgz");
        let archive = tmp.path().join("src.tar.gz");
        fs::write(&archive, gzip(&sample_tar())).unwrap();
        let report = extract(&archive, &Control::default(), &mut |_| {});
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        // The unsafe "../outside.txt" and the symlink are skipped.
        assert_eq!(report.skipped, 2);
        // Everything lives in "docs/", so that's the folder.
        let root = tmp.path().join("docs");
        assert_eq!(report.results, vec![root.clone()]);
        assert_eq!(
            fs::read_to_string(root.join("readme.txt")).unwrap(),
            "read me"
        );
        assert!(!tmp.path().join("outside.txt").exists());
    }

    #[test]
    fn single_root_needs_every_entry_inside_one_folder() {
        let v = |names: &[&str]| names.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(single_root(&v(&["a", "a/x.txt", "a/b/y"])), Some("a"));
        assert_eq!(single_root(&v(&["a/x.txt", "ab/y"])), None);
        assert_eq!(single_root(&v(&["x.txt"])), None);
        assert_eq!(single_root(&v(&["a/x.txt", "readme"])), None);
    }

    #[test]
    fn every_format_round_trips_through_extract() {
        let tmp = TempDir::new("zipjob-formats");
        let src = tmp.path().join("docs");
        fs::create_dir_all(src.join("inner")).unwrap();
        fs::write(src.join("a.txt"), "hello").unwrap();
        fs::write(src.join("inner").join("b.bin"), vec![3u8; 70_000]).unwrap();
        fs::create_dir_all(src.join("empty")).unwrap();
        for format in PackFormat::ALL {
            let dest = tmp.path().join(format!("docs{}", format.ext()));
            let pack = Pack {
                format,
                level: PackLevel::Fast,
                password: String::new(),
            };
            let control = Control::default();
            let report = compress(
                std::slice::from_ref(&src),
                &dest,
                &pack,
                &control,
                &mut |_| {},
            );
            assert!(report.errors.is_empty(), "{format:?}: {:?}", report.errors);
            assert_eq!(report.results, vec![dest.clone()]);
            assert!(crate::archive::format(&dest).is_some(), "{format:?}");

            let report = extract(&dest, &control, &mut |_| {});
            assert!(report.errors.is_empty(), "{format:?}: {:?}", report.errors);
            let root = report.results[0].clone();
            assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "hello");
            assert_eq!(fs::read(root.join("inner/b.bin")).unwrap().len(), 70_000);
            assert!(root.join("empty").is_dir(), "{format:?}");
            remove_all(&root).unwrap();
        }
    }

    #[test]
    fn encrypted_7z_needs_the_password() {
        let tmp = TempDir::new("zipjob-7zaes");
        let src = tmp.path().join("secret.txt");
        fs::write(&src, "top secret").unwrap();
        let dest = tmp.path().join("secret.7z");
        let pack = Pack {
            format: PackFormat::SevenZ,
            level: PackLevel::Normal,
            password: "hunter2".into(),
        };
        let report = compress(&[src], &dest, &pack, &Control::default(), &mut |_| {});
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert!(sevenz_rust2::ArchiveReader::open(&dest, sevenz_rust2::Password::empty()).is_err());
        let mut reader =
            sevenz_rust2::ArchiveReader::open(&dest, sevenz_rust2::Password::from("hunter2"))
                .unwrap();
        let data = reader.read_file("secret.txt").unwrap();
        assert_eq!(data, b"top secret");
    }

    #[test]
    fn cancelled_compress_leaves_nothing_behind() {
        let tmp = TempDir::new("zipjob-cancel");
        let src = tmp.path().join("a.txt");
        fs::write(&src, "data").unwrap();
        let dest = tmp.path().join("a.zip");
        let control = Control::default();
        control.cancel();
        let report = compress(&[src], &dest, &Pack::default(), &control, &mut |_| {});
        assert!(report.cancelled);
        assert!(!dest.exists());
    }
}
