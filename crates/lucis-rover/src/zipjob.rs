//! Compress to ZIP, 7z or tar (plain, gzip, xz, bzip2) and Extract all (ZIP, 7z, tar.*), run as
//! background jobs. Both report progress, honor pause/cancel, remove partial output when
//! cancelled, and undo by recycling what they created.

use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use chrono::{Datelike, Local, Timelike};
use lucis_rover_core::error::{FsError, FsErrorKind};
use lucis_rover_ops::{
    exec::{Control, Progress, Report, StepError},
    names::{UniqueStyle, unique_path},
    platform::{is_dir_link, remove_all},
    step::Step,
};
use serde::{Deserialize, Serialize};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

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
    let (dir, stem) = pack_name(sources)?;
    Some(free_path(&dir, &format!("{stem}.zip"), false))
}

/// The folder an archive of `sources` goes in and the name it gets (without extension).
pub(crate) fn pack_name(sources: &[PathBuf]) -> Option<(PathBuf, String)> {
    let first = sources.first()?;
    let dir = first.parent()?;
    let stem = if first.is_dir() {
        first.file_name()?.to_string_lossy().into_owned()
    } else {
        first.file_stem()?.to_string_lossy().into_owned()
    };
    Some((dir.to_path_buf(), stem))
}

/// `dir\name`, or "name (2)" etc. when that's taken.
fn free_path(dir: &Path, name: &str, is_dir: bool) -> PathBuf {
    let plain = dir.join(name);
    if fs::symlink_metadata(&plain).is_err() {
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
}

impl Run<'_> {
    fn tick(&mut self, force: bool) {
        if force || self.last.elapsed() >= TICK {
            self.last = Instant::now();
            (self.send)(&self.progress);
        }
    }

    fn fail(&mut self, action: &'static str, path: &Path, err: &io::Error) {
        let e = FsError::from_io(path, err);
        self.report.errors.push(StepError {
            action,
            path: path.to_path_buf(),
            kind: e.kind,
            reason: e.reason().to_owned(),
            detail: e.detail,
            holders: Vec::new(),
        });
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

    /// Finishes the report: on cancel or total failure the partial output is removed.
    fn finish(mut self, output: &Path) -> Report {
        let failed = self.report.done == 0 && !self.report.errors.is_empty();
        if self.control.is_cancelled() || failed {
            self.report.cancelled = self.control.is_cancelled();
            self.report.done = 0;
            let _ = remove_all(output);
        } else {
            self.report.done = 1;
            self.report.undoable = true;
            self.report.undo = vec![Step::Trash(vec![output.to_path_buf()])];
            self.report.results = vec![output.to_path_buf()];
        }
        self.tick(true);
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
    let mut stack: Vec<(PathBuf, String)> = sources
        .iter()
        .rev()
        .filter_map(|p| Some((p.clone(), p.file_name()?.to_string_lossy().into_owned())))
        .collect();
    while let Some((path, name)) = stack.pop() {
        if run.control.is_cancelled() {
            break;
        }
        let meta = match fs::symlink_metadata(&path) {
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
            let mut children: Vec<_> = match fs::read_dir(&path) {
                Ok(rd) => rd.filter_map(Result::ok).map(|e| e.path()).collect(),
                Err(e) => {
                    run.fail("read", &path, &e);
                    continue;
                }
            };
            children.sort();
            for child in children.into_iter().rev() {
                let Some(n) = child.file_name() else { continue };
                stack.push((child.clone(), format!("{name}/{}", n.to_string_lossy())));
            }
            items.push(Item {
                path,
                name,
                dir: true,
                size: 0,
                modified,
            });
        } else {
            let size = fs::metadata(&path).map_or(meta.len(), |m| m.len());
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
    let mut run = Run {
        control,
        progress: Progress::default(),
        report: Report::default(),
        last: Instant::now(),
        send,
    };
    let items = gather(&mut run, sources);
    run.progress.bytes_total = items.iter().map(|i| i.size).sum();
    run.progress.steps_total = items.len() as u64;
    run.tick(true);

    let file = match File::create_new(dest) {
        Ok(f) => f,
        Err(e) => {
            run.fail("create", dest, &e);
            run.report.done = 0;
            return run.report;
        }
    };
    let written = match pack.format {
        PackFormat::Zip => write_zip(&mut run, &items, file, dest, pack.level),
        PackFormat::SevenZ => write_7z(&mut run, &items, file, dest, pack),
        tar => write_tar(&mut run, &items, file, dest, tar, pack.level),
    };
    // Some sources may have failed, but an archive with the rest is still useful.
    run.report.done = u64::from(written > 0 || items.is_empty());
    run.report.bytes = run.progress.bytes_done;
    run.finish(dest)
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
    run.tick(false);
}

fn write_zip(run: &mut Run, items: &[Item], file: File, dest: &Path, level: PackLevel) -> u64 {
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
            match File::open(&item.path) {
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
        return 0;
    }
    let flushed = zip
        .finish()
        .map_err(io::Error::other)
        .and_then(|mut w| w.flush());
    if let Err(e) = flushed {
        run.fail("write", dest, &e);
        return 0;
    }
    written
}

fn write_7z(run: &mut Run, items: &[Item], file: File, dest: &Path, pack: &Pack) -> u64 {
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter, encoder_options};
    let mut sz = match ArchiveWriter::new(BufWriter::new(file)) {
        Ok(w) => w,
        Err(e) => {
            run.fail_text("create", dest, e.to_string());
            return 0;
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
        let entry = ArchiveEntry::from_path(&item.path, item.name.clone());
        let result = if item.dir {
            sz.push_archive_entry::<File>(entry, None)
                .map(|_| ())
                .map_err(|e| io::Error::other(e.to_string()))
        } else {
            let file = match File::open(&item.path) {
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
            return 0;
        }
    }
    if run.control.is_cancelled() {
        return 0;
    }
    if let Err(e) = sz.finish().and_then(|mut w| w.flush()) {
        run.fail("write", dest, &e);
        return 0;
    }
    written
}

/// The compression layer under a tar stream.
enum TarSink {
    Plain(BufWriter<File>),
    Gz(flate2::write::GzEncoder<BufWriter<File>>),
    Xz(Box<lzma_rust2::XzWriter<BufWriter<File>>>),
    Bz(bzip2::write::BzEncoder<BufWriter<File>>),
}

impl Write for TarSink {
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

impl TarSink {
    fn new(file: File, format: PackFormat, level: PackLevel) -> io::Result<Self> {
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
    file: File,
    dest: &Path,
    format: PackFormat,
    level: PackLevel,
) -> u64 {
    let sink = match TarSink::new(file, format, level) {
        Ok(s) => s,
        Err(e) => {
            run.fail("create", dest, &e);
            return 0;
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
            let file = match File::open(&item.path) {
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
            return 0;
        }
    }
    if run.control.is_cancelled() {
        return 0;
    }
    if let Err(e) = tar.into_inner().and_then(TarSink::finish) {
        run.fail("write", dest, &e);
        return 0;
    }
    written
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
    let mut run = Run {
        control,
        progress: Progress::default(),
        report: Report::default(),
        last: Instant::now(),
        send,
    };
    run.progress.current = archive.to_path_buf();
    run.tick(true);
    // ZIP and 7z have a directory up front; tar is read through once here.
    let catalog = match crate::archive::catalog(archive, usize::MAX, &|| !control.is_cancelled()) {
        Ok(c) => c,
        Err(reason) => {
            run.fail_text("open", archive, reason);
            return run.report;
        }
    };
    if control.is_cancelled() {
        run.report.cancelled = true;
        return run.report;
    }
    run.progress.steps_total = catalog.entries.len() as u64;
    run.progress.bytes_total = catalog.entries.iter().filter_map(|e| e.size).sum();
    run.tick(true);
    let names: Vec<String> = catalog.entries.into_iter().map(|e| e.name).collect();
    let root = single_root(&names).map(str::to_owned);
    let stem = || {
        let name = archive
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        // "src.tar.gz" -> "src"
        let lower = name.to_ascii_lowercase();
        let cut = [".tar.gz", ".tar.xz", ".tar.bz2", ".tar.zst"]
            .iter()
            .find(|s| lower.ends_with(*s))
            .map_or_else(
                || name.rfind('.').unwrap_or(name.len()),
                |s| name.len() - s.len(),
            );
        let stem = name[..cut].trim_end_matches(['.', ' ']);
        if stem.is_empty() {
            "Extracted".to_owned()
        } else {
            stem.to_owned()
        }
    };
    let folder = root.clone().unwrap_or_else(stem);
    let dest = free_path(archive.parent().unwrap_or(Path::new(".")), &folder, true);
    let dest = dest.as_path();
    if let Err(e) = fs::create_dir(dest) {
        run.fail("create", dest, &e);
        return run.report;
    }
    let mut written = 0u64;
    let mut cancelled = false;
    let walked = crate::archive::walk(archive, &mut |visit| {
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
        let target = name.split('/').fold(dest.to_path_buf(), |p, c| p.join(c));
        run.progress.current = target.clone();
        let Some(reader) = reader else {
            if let Err(e) = fs::create_dir_all(&target) {
                run.fail("create", &target, &e);
            }
            return Next::Continue;
        };
        let result = (|| {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = BufWriter::new(File::create_new(&target)?);
            let done = run.pump(reader, &mut out)?;
            let file = out.into_inner().map_err(|e| e.into_error())?;
            if let Some(t) = entry.modified {
                let _ = file.set_modified(t);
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
    });
    if let Err(reason) = walked
        && !cancelled
    {
        run.fail_text("extract", archive, reason);
    }
    run.report.done = u64::from(written > 0 || names.is_empty());
    run.report.bytes = run.progress.bytes_done;
    run.finish(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("lucis-rover-{tag}-{}", std::process::id()));
            let _ = remove_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = remove_all(&self.0);
        }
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
        assert_eq!(report.undo, vec![Step::Trash(vec![dest.clone()])]);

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
