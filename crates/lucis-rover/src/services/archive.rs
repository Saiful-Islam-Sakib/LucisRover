//! Archive formats: ZIP, 7z, tar (plain, gzip, xz, bzip2, zstd) and single compressed files
//! (`.gz`, `.xz`, `.bz2`, `.zst`). Read-only listing for the archive browser, plus a streaming walk that
//! "Extract all" and "Open" use. Every entry name goes through [`safe_archive_name`], and links
//! and device entries are skipped, so nothing is written outside the destination folder.

use lucis_rover_ops::osfs;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, BufRead, BufReader, Read},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use chrono::{Local, TimeZone};

pub(crate) mod output;
pub(crate) mod provider;
pub(super) mod stream;
mod temporary;
pub(crate) use temporary::extract_one;

/// Most entries the archive browser loads.
pub(crate) const BROWSE_LIMIT: usize = 200_000;
const MAX_ARCHIVE_ITEMS: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Codec {
    Plain,
    Gzip,
    Xz,
    Bzip2,
    Zstd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Zip,
    SevenZ,
    Tar(Codec),
    /// One compressed file, like `notes.txt.gz`.
    Single(Codec),
}

impl Format {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Format::Zip => "ZIP",
            Format::SevenZ => "7z",
            Format::Tar(Codec::Plain) => "tar",
            Format::Tar(Codec::Gzip) => "tar.gz",
            Format::Tar(Codec::Xz) => "tar.xz",
            Format::Tar(Codec::Bzip2) => "tar.bz2",
            Format::Tar(Codec::Zstd) => "tar.zst",
            Format::Single(Codec::Zstd) => "zstd",
            Format::Single(Codec::Gzip) => "gzip",
            Format::Single(Codec::Xz) => "xz",
            Format::Single(Codec::Bzip2) => "bzip2",
            Format::Single(Codec::Plain) => "file",
        }
    }
}

pub(crate) fn format(path: &Path) -> Option<Format> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let tar = path.file_stem().is_some_and(|stem| {
        Path::new(stem)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("tar"))
    });
    Some(match extension.as_str() {
        "zip" => Format::Zip,
        "7z" => Format::SevenZ,
        "tar" => Format::Tar(Codec::Plain),
        "tgz" => Format::Tar(Codec::Gzip),
        "txz" => Format::Tar(Codec::Xz),
        "tbz2" | "tbz" => Format::Tar(Codec::Bzip2),
        "tzst" => Format::Tar(Codec::Zstd),
        "gz" if tar => Format::Tar(Codec::Gzip),
        "xz" if tar => Format::Tar(Codec::Xz),
        "bz2" if tar => Format::Tar(Codec::Bzip2),
        "zst" if tar => Format::Tar(Codec::Zstd),
        "gz" => Format::Single(Codec::Gzip),
        "xz" => Format::Single(Codec::Xz),
        "bz2" => Format::Single(Codec::Bzip2),
        "zst" => Format::Single(Codec::Zstd),
        _ => return None,
    })
}

pub(crate) fn is_supported(path: &Path) -> bool {
    format(path).is_some()
}

/// One file or folder in an archive. `name` is already made safe: relative, `/`-separated.
#[derive(Debug, Clone)]
pub(crate) struct RawEntry {
    pub name: String,
    pub is_dir: bool,
    /// Unknown for single compressed files.
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

/// Every entry of an archive, read once.
#[derive(Debug, Default)]
pub(crate) struct Catalog {
    pub entries: Vec<RawEntry>,
    /// Unsafe paths, links and device entries.
    pub skipped: usize,
    pub truncated: bool,
}

/// What [`walk_file`] hands to its callback.
pub(crate) enum Visit<'a> {
    Dir(RawEntry),
    File(RawEntry, &'a mut dyn Read),
    /// An entry that was skipped (unsafe path, link or device).
    Skipped,
    /// An entry that couldn't be read; the walk goes on when the format allows it.
    Error(String, String),
}

/// What the callback asks [`walk_file`] to do next.
#[derive(PartialEq, Eq)]
pub(crate) enum Next {
    Continue,
    Stop,
}

fn open(path: &Path) -> Result<File, String> {
    osfs::open(path)
        .and_then(|file| lucis_rover_platform::fs::FileReference::from_file(&file)?.read_snapshot())
        .map_err(|e| format!("Couldn't open {}: {e}", path.display()))
}

fn decoder(codec: Codec, file: File) -> Box<dyn Read> {
    let r = BufReader::with_capacity(256 * 1024, file);
    match codec {
        Codec::Plain => Box::new(r),
        Codec::Gzip => Box::new(flate2::read::MultiGzDecoder::new(r)),
        Codec::Xz => Box::new(lzma_rust2::XzReader::new(r, true)),
        Codec::Bzip2 => Box::new(bzip2::read::MultiBzDecoder::new(r)),
        Codec::Zstd => Box::new(Zstd {
            frame: None,
            input: Some(r),
        }),
    }
}

type ZstdFrame<R> = ruzstd::decoding::StreamingDecoder<R, ruzstd::decoding::FrameDecoder>;

/// zstd files can hold several frames back to back (`zstd -T`, pzstd); this reads them all.
struct Zstd<R: BufRead> {
    frame: Option<ZstdFrame<R>>,
    /// The input between frames.
    input: Option<R>,
}

impl<R: BufRead> Read for Zstd<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if let Some(frame) = &mut self.frame {
                let n = frame.read(buf)?;
                if n > 0 || buf.is_empty() {
                    return Ok(n);
                }
                self.input = self.frame.take().map(ZstdFrame::into_inner);
            }
            let Some(mut input) = self.input.take() else {
                return Ok(0);
            };
            if input.fill_buf()?.is_empty() {
                return Ok(0);
            }
            self.frame = Some(ZstdFrame::new(input).map_err(io::Error::other)?);
        }
    }
}

fn zip_error(e: zip::result::ZipError) -> String {
    match e {
        zip::result::ZipError::UnsupportedArchive(m) if m.contains("assword") => {
            "it's protected with a password".to_owned()
        }
        other => other.to_string(),
    }
}

fn sevenz_error(e: sevenz_rust2::Error) -> String {
    match e {
        sevenz_rust2::Error::PasswordRequired | sevenz_rust2::Error::MaybeBadPassword(_) => {
            "it's protected with a password".to_owned()
        }
        other => other.to_string(),
    }
}

pub(crate) fn zip_time(t: zip::DateTime) -> Option<SystemTime> {
    let local = Local
        .with_ymd_and_hms(
            t.year().into(),
            t.month().into(),
            t.day().into(),
            t.hour().into(),
            t.minute().into(),
            t.second().into(),
        )
        .earliest()?;
    Some(local.into())
}

fn unix_time(secs: u64) -> Option<SystemTime> {
    (secs > 0).then(|| UNIX_EPOCH + Duration::from_secs(secs))
}

/// The name of the one file inside `notes.txt.gz`: the archive name minus its last extension.
fn single_name(path: &Path) -> Result<String, String> {
    path.file_stem()
        .and_then(|name| name.to_str())
        .and_then(safe_archive_name)
        .ok_or_else(|| {
            "The single-file archive's native filename cannot be represented safely; rename it first."
                .to_owned()
        })
}

/// Reads every entry of `path` (headers for ZIP and 7z; the whole stream for tar). Stops after
/// `limit` entries, or as soon as `keep_going` returns false.
pub(crate) fn catalog(
    path: &Path,
    limit: usize,
    keep_going: &dyn Fn() -> bool,
) -> Result<Catalog, String> {
    catalog_file(path, open(path)?, limit, keep_going)
}

pub(crate) fn catalog_file(
    path: &Path,
    file: File,
    limit: usize,
    keep_going: &dyn Fn() -> bool,
) -> Result<Catalog, String> {
    let format = format(path).ok_or_else(|| "This isn't a supported archive.".to_owned())?;
    let mut cat = Catalog::default();
    if !keep_going() {
        return Ok(cat);
    }
    let push = |cat: &mut Catalog, e: RawEntry| {
        if cat.entries.len() >= limit {
            cat.truncated = true;
            false
        } else {
            cat.entries.push(e);
            keep_going()
        }
    };
    match format {
        Format::Zip => {
            let mut zip = zip::ZipArchive::new(file)
                .map_err(|e| format!("Couldn't read ZIP archive {}: {e}", path.display()))?;
            for i in 0..zip.len() {
                if !keep_going() {
                    break;
                }
                let f = zip.by_index_raw(i).map_err(zip_error)?;
                let Some(name) = safe_archive_name(f.name()) else {
                    cat.skipped += 1;
                    continue;
                };
                let entry = RawEntry {
                    name,
                    is_dir: f.is_dir(),
                    size: (!f.is_dir()).then_some(f.size()),
                    modified: f.last_modified().and_then(zip_time),
                };
                if !push(&mut cat, entry) {
                    break;
                }
            }
        }
        Format::SevenZ => {
            let reader = sevenz_rust2::ArchiveReader::new(
                BufReader::new(file),
                sevenz_rust2::Password::empty(),
            )
            .map_err(|e| format!("Couldn't read 7z archive: {}", sevenz_error(e)))?;
            for f in &reader.archive().files {
                if !keep_going() {
                    break;
                }
                if f.is_anti_item() {
                    continue;
                }
                let Some(name) = safe_archive_name(f.name()) else {
                    cat.skipped += 1;
                    continue;
                };
                let entry = RawEntry {
                    name,
                    is_dir: f.is_directory(),
                    size: (!f.is_directory()).then_some(f.size()),
                    modified: f
                        .has_last_modified_date
                        .then(|| f.last_modified_date().into()),
                };
                if !push(&mut cat, entry) {
                    break;
                }
            }
        }
        Format::Tar(codec) => {
            let mut tar = tar::Archive::new(decoder(codec, file));
            let entries = tar
                .entries()
                .map_err(|e| format!("Couldn't read tar archive: {e}"))?;
            for entry in entries {
                if !keep_going() {
                    break;
                }
                let entry = entry.map_err(|e| format!("Couldn't read tar archive: {e}"))?;
                match tar_entry(&entry) {
                    TarKind::Entry(e) => {
                        if !push(&mut cat, e) {
                            break;
                        }
                    }
                    TarKind::Meta => {}
                    TarKind::Skipped => cat.skipped += 1,
                }
            }
        }
        Format::Single(_) => cat.entries.push(RawEntry {
            name: single_name(path)?,
            is_dir: false,
            size: None,
            modified: file.metadata().and_then(|m| m.modified()).ok(),
        }),
    }
    Ok(cat)
}

enum TarKind {
    Entry(RawEntry),
    /// PAX/GNU metadata records: not files.
    Meta,
    Skipped,
}

fn tar_entry<R: Read>(entry: &tar::Entry<R>) -> TarKind {
    use tar::EntryType as T;
    let raw = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
    let kind = entry.header().entry_type();
    let is_dir = match kind {
        T::Regular | T::Continuous => false,
        T::Directory => true,
        T::XGlobalHeader | T::XHeader | T::GNULongName | T::GNULongLink => return TarKind::Meta,
        _ => return TarKind::Skipped,
    };
    let Some(name) = safe_archive_name(&raw) else {
        return TarKind::Skipped;
    };
    TarKind::Entry(RawEntry {
        name,
        is_dir,
        size: (!is_dir).then(|| entry.size()),
        modified: entry.header().mtime().ok().and_then(unix_time),
    })
}

/// Streams every entry of the opened archive through `each`, in archive order.
pub(crate) fn walk_file(
    path: &Path,
    file: File,
    each: &mut dyn FnMut(Visit) -> Next,
) -> Result<(), String> {
    let format = format(path).ok_or_else(|| "This isn't a supported archive.".to_owned())?;
    match format {
        Format::Zip => {
            let mut zip = zip::ZipArchive::new(file)
                .map_err(|e| format!("Couldn't read ZIP archive: {e}"))?;
            for i in 0..zip.len() {
                let name = zip
                    .by_index_raw(i)
                    .map_or_else(|_| format!("#{i}"), |f| f.name().to_owned());
                let mut f = match zip.by_index(i) {
                    Ok(f) => f,
                    Err(e) => {
                        if each(Visit::Error(name, zip_error(e))) == Next::Stop {
                            break;
                        }
                        continue;
                    }
                };
                let Some(name) = safe_archive_name(f.name()) else {
                    if each(Visit::Skipped) == Next::Stop {
                        break;
                    }
                    continue;
                };
                let entry = RawEntry {
                    name,
                    is_dir: f.is_dir(),
                    size: Some(f.size()),
                    modified: f.last_modified().and_then(zip_time),
                };
                let next = if entry.is_dir {
                    each(Visit::Dir(entry))
                } else {
                    each(Visit::File(entry, &mut f))
                };
                if next == Next::Stop {
                    break;
                }
            }
        }
        Format::SevenZ => {
            let mut reader = sevenz_rust2::ArchiveReader::new(
                BufReader::new(file),
                sevenz_rust2::Password::empty(),
            )
            .map_err(|e| format!("Couldn't read 7z archive: {}", sevenz_error(e)))?;
            reader
                .for_each_entries_with_decision(|f, r| {
                    use sevenz_rust2::EntryDecision as D;
                    if f.is_anti_item() {
                        return Ok(D::Continue);
                    }
                    let next = match safe_archive_name(f.name()) {
                        None => each(Visit::Skipped),
                        Some(name) => {
                            let entry = RawEntry {
                                name,
                                is_dir: f.is_directory(),
                                size: Some(f.size()),
                                modified: f
                                    .has_last_modified_date
                                    .then(|| f.last_modified_date().into()),
                            };
                            if entry.is_dir {
                                each(Visit::Dir(entry))
                            } else {
                                each(Visit::File(entry, r))
                            }
                        }
                    };
                    Ok(if next == Next::Stop {
                        D::Stop
                    } else {
                        D::Continue
                    })
                })
                .map_err(sevenz_error)?;
        }
        Format::Tar(codec) => {
            let mut tar = tar::Archive::new(decoder(codec, file));
            let entries = tar.entries().map_err(|e| e.to_string())?;
            for entry in entries {
                let mut entry = entry.map_err(|e| e.to_string())?;
                let next = match tar_entry(&entry) {
                    TarKind::Meta => Next::Continue,
                    TarKind::Skipped => each(Visit::Skipped),
                    TarKind::Entry(e) if e.is_dir => each(Visit::Dir(e)),
                    TarKind::Entry(e) => each(Visit::File(e, &mut entry)),
                };
                if next == Next::Stop {
                    break;
                }
            }
        }
        Format::Single(codec) => {
            let entry = RawEntry {
                name: single_name(path)?,
                is_dir: false,
                size: None,
                modified: file.metadata().and_then(|m| m.modified()).ok(),
            };
            each(Visit::File(entry, &mut decoder(codec, file)));
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub(crate) struct ArchiveEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
}

#[derive(Debug)]
pub(crate) struct ArchiveListing {
    pub entries: Vec<ArchiveEntry>,
    pub truncated: bool,
}

/// The direct children of folder `prefix` (`""` for the root, else `"a/b/"`).
pub(crate) fn children(catalog: &Catalog, prefix: &str) -> ArchiveListing {
    let prefix = prefix.trim_matches('/');
    let mut children = BTreeMap::<String, ArchiveEntry>::new();
    let mut truncated = false;
    for entry in &catalog.entries {
        let relative = if prefix.is_empty() {
            entry.name.as_str()
        } else if let Some(r) = entry
            .name
            .strip_prefix(prefix)
            .and_then(|s| s.strip_prefix('/'))
        {
            r
        } else {
            continue;
        };
        let (name, nested) = relative
            .split_once('/')
            .map_or((relative, false), |(name, _)| (name, true));
        let is_dir = nested || entry.is_dir;
        if !children.contains_key(name) && children.len() >= MAX_ARCHIVE_ITEMS {
            truncated = true;
            continue;
        }
        let child = children
            .entry(name.to_owned())
            .or_insert_with(|| ArchiveEntry {
                name: name.to_owned(),
                is_dir,
                size: if is_dir { None } else { entry.size },
            });
        if is_dir {
            child.is_dir = true;
            child.size = None;
        }
    }
    // Folders first, like the file list.
    let mut entries: Vec<_> = children.into_values().collect();
    entries.sort_by_key(|e| !e.is_dir);
    ArchiveListing { entries, truncated }
}

/// Characters Windows doesn't allow in names. `:` also matters for safety: `C:` or `a:b` would
/// reach another drive or an alternate data stream.
const BAD_CHARS: &[char] = &['<', '>', ':', '"', '|', '?', '*'];

/// Makes an archive entry name safe to join onto a destination folder: `/`-separated, relative,
/// with no empty, `.`, `..` or Windows-invalid parts. `None` if it can't be.
pub(crate) fn safe_archive_name(raw_name: &str) -> Option<String> {
    let normalized = raw_name.replace('\\', "/");
    let normalized = normalized.strip_prefix("./").unwrap_or(&normalized);
    let relative = normalized.trim_end_matches('/');
    let bad_part = |c: &str| {
        c.is_empty()
            || c == "."
            || c == ".."
            // Windows drops trailing dots and spaces, so ".. " would mean "..".
            || c.ends_with('.')
            || c.ends_with(' ')
            || c.chars().any(|ch| ch.is_control() || BAD_CHARS.contains(&ch))
    };
    if normalized.starts_with('/') || relative.is_empty() || relative.split('/').any(bad_part) {
        None
    } else {
        Some(relative.to_owned())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::{io::Write, path::PathBuf};

    pub(crate) struct Temp(pub PathBuf);

    impl Temp {
        pub(crate) fn new(tag: &str) -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let p = std::env::temp_dir().join(format!(
                "lucis-rover-{tag}-{}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            std::fs::create_dir(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A tar holding `docs/readme.txt`, an unsafe `../outside.txt` and a symlink.
    pub(crate) fn sample_tar() -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(7);
        h.set_mode(0o644);
        h.set_entry_type(tar::EntryType::Regular);
        b.append_data(&mut h, "docs/readme.txt", &b"read me"[..])
            .unwrap();
        // `append_data` refuses "..", so write the name straight into the header.
        let mut h = tar::Header::new_old();
        h.as_old_mut().name[..14].copy_from_slice(b"../outside.txt");
        h.set_size(1);
        h.set_entry_type(tar::EntryType::Regular);
        h.set_cksum();
        b.append(&h, &b"x"[..]).unwrap();
        let mut h = tar::Header::new_gnu();
        h.set_size(0);
        h.set_entry_type(tar::EntryType::Symlink);
        b.append_link(&mut h, "link", "C:\\Windows").unwrap();
        b.into_inner().unwrap()
    }

    pub(crate) fn gzip(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn detects_formats_by_name() {
        let f = |n: &str| format(Path::new(n));
        assert_eq!(f("backup.ZIP"), Some(Format::Zip));
        assert_eq!(f("a.7z"), Some(Format::SevenZ));
        assert_eq!(f("src.tar.gz"), Some(Format::Tar(Codec::Gzip)));
        assert_eq!(f("src.TGZ"), Some(Format::Tar(Codec::Gzip)));
        assert_eq!(f("src.tar.xz"), Some(Format::Tar(Codec::Xz)));
        assert_eq!(f("src.tbz2"), Some(Format::Tar(Codec::Bzip2)));
        assert_eq!(f("src.tar.zst"), Some(Format::Tar(Codec::Zstd)));
        assert_eq!(f("db.sql.zst"), Some(Format::Single(Codec::Zstd)));
        assert_eq!(f("log.txt.gz"), Some(Format::Single(Codec::Gzip)));
        assert_eq!(f("zip"), None);
        assert_eq!(f(".gz"), None);
        assert_eq!(f("photo.jpg"), None);
    }

    #[test]
    fn rejects_names_that_escape_or_are_invalid_on_windows() {
        for bad in [
            "../x",
            "a/../../x",
            "/etc/passwd",
            "\\x",
            "C:/x",
            "C:x",
            "a/b:c",
            ".. /x",
            "a/../b",
            "x.",
            "",
        ] {
            assert_eq!(safe_archive_name(bad), None, "{bad:?}");
        }
        assert_eq!(safe_archive_name("./a\\b/").as_deref(), Some("a/b"));
        assert_eq!(safe_archive_name("a/.hidden").as_deref(), Some("a/.hidden"));
    }

    #[test]
    fn lists_zip_folders_first_and_skips_traversal_paths() {
        let t = Temp::new("archive-zip");
        let path = t.0.join("sample.zip");
        let mut w = zip::ZipWriter::new(File::create(&path).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        w.start_file("z.txt", o).unwrap();
        w.start_file("docs/readme.txt", o).unwrap();
        w.write_all(b"read me").unwrap();
        w.start_file("../outside.txt", o).unwrap();
        w.finish().unwrap();

        let cat = catalog(&path, BROWSE_LIMIT, &|| true).unwrap();
        assert_eq!(cat.skipped, 1);
        let root = children(&cat, "");
        let names: Vec<_> = root.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["docs", "z.txt"]);
        assert!(root.entries[0].is_dir);
        let nested = children(&cat, "docs/");
        assert_eq!(nested.entries[0].name, "readme.txt");
        assert_eq!(nested.entries[0].size, Some(7));
    }

    #[test]
    fn cancelled_catalogs_do_not_walk_unsafe_entries_or_single_file_metadata() {
        let temp = Temp::new("archive-catalog-cancel");
        let zip_path = temp.0.join("unsafe.zip");
        let mut zip = zip::ZipWriter::new(File::create(&zip_path).unwrap());
        for index in 0..20 {
            zip.start_file(
                format!("../unsafe-{index}"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        }
        zip.finish().unwrap();
        let gzip_path = temp.0.join("notes.txt.gz");
        std::fs::write(&gzip_path, gzip(b"archive bytes")).unwrap();
        for path in [zip_path, gzip_path] {
            let result = catalog(&path, BROWSE_LIMIT, &|| false).unwrap();
            assert!(result.entries.is_empty() && result.skipped == 0);
        }
    }

    #[test]
    fn lists_tar_gz_and_skips_links_and_unsafe_names() {
        let t = Temp::new("archive-tgz");
        let path = t.0.join("src.tar.gz");
        std::fs::write(&path, gzip(&sample_tar())).unwrap();
        let cat = catalog(&path, BROWSE_LIMIT, &|| true).unwrap();
        assert_eq!(cat.skipped, 2);
        assert_eq!(cat.entries.len(), 1);
        assert_eq!(cat.entries[0].name, "docs/readme.txt");
        let file = extract_one(&path, "docs/readme.txt", &t.0, &|| true).unwrap();
        assert_eq!(std::fs::read(file.path()).unwrap(), b"read me");
    }

    #[test]
    fn reads_tar_xz_bz2_and_zst() {
        let t = Temp::new("archive-xzbz");
        let tar = sample_tar();
        let mut xz =
            lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::default()).unwrap();
        xz.write_all(&tar).unwrap();
        let mut bz = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
        bz.write_all(&tar).unwrap();
        // Two zstd frames back to back, as multithreaded zstd writes them.
        let half = tar.len() / 2;
        let level = ruzstd::encoding::CompressionLevel::Fastest;
        let mut zst = ruzstd::encoding::compress_to_vec(&tar[..half], level);
        zst.extend(ruzstd::encoding::compress_to_vec(&tar[half..], level));
        for (name, data) in [
            ("a.tar.xz", xz.finish().unwrap()),
            ("a.tbz2", bz.finish().unwrap()),
            ("a.tar.zst", zst),
        ] {
            let path = t.0.join(name);
            std::fs::write(&path, data).unwrap();
            let cat = catalog(&path, BROWSE_LIMIT, &|| true).unwrap();
            assert_eq!(cat.entries.len(), 1, "{name}");
            assert_eq!(cat.entries[0].size, Some(7), "{name}");
        }
    }

    #[test]
    fn single_gzip_file_is_one_entry() {
        let t = Temp::new("archive-gz");
        let path = t.0.join("notes.txt.gz");
        std::fs::write(&path, gzip(b"hello")).unwrap();
        let cat = catalog(&path, BROWSE_LIMIT, &|| true).unwrap();
        assert_eq!(cat.entries.len(), 1);
        assert_eq!(cat.entries[0].name, "notes.txt");
        let file = extract_one(&path, "notes.txt", &t.0, &|| true).unwrap();
        assert_eq!(std::fs::read(file.path()).unwrap(), b"hello");
    }

    #[test]
    fn opening_the_same_archive_entry_never_overwrites_an_earlier_copy() {
        let temp = Temp::new("archive-open-unique");
        let archive = temp.0.join("notes.txt.gz");
        std::fs::write(&archive, gzip(b"archive bytes")).unwrap();
        let dir = temp.0.join("open");
        std::fs::create_dir(&dir).unwrap();
        let extracted = extract_one(&archive, "notes.txt", &dir, &|| true).unwrap();
        let first = extracted.path().to_path_buf();
        extracted
            .open_with(|path| {
                std::fs::write(path, b"edited outside the archive")
                    .map_err(|error| error.to_string())
            })
            .unwrap();
        let second = extract_one(&archive, "notes.txt", &dir, &|| true).unwrap();
        assert_eq!(
            std::fs::read(&first).unwrap(),
            b"edited outside the archive"
        );
        assert_ne!(first, second.path());
        assert_eq!(std::fs::read(second.path()).unwrap(), b"archive bytes");
    }

    #[test]
    fn failed_single_file_extraction_removes_only_its_partial_output() {
        let temp = Temp::new("archive-open-partial");
        let archive = temp.0.join("notes.txt.gz");
        let mut bytes = gzip(b"partial output");
        bytes.truncate(bytes.len() - 4);
        std::fs::write(&archive, bytes).unwrap();
        let dir = temp.0.join("open");
        std::fs::create_dir(&dir).unwrap();
        let foreign = dir.join("foreign.txt");
        std::fs::write(&foreign, b"foreign bytes").unwrap();
        assert!(extract_one(&archive, "notes.txt", &dir, &|| true).is_err());
        assert_eq!(std::fs::read(&foreign).unwrap(), b"foreign bytes");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn reads_7z_archives() {
        let t = Temp::new("archive-7z");
        let src = t.0.join("src");
        std::fs::create_dir_all(src.join("inner")).unwrap();
        std::fs::write(src.join("inner").join("a.txt"), "seven").unwrap();
        let path = t.0.join("a.7z");
        sevenz_rust2::compress_to_path(&src, &path).unwrap();
        let cat = catalog(&path, BROWSE_LIMIT, &|| true).unwrap();
        assert!(cat.entries.iter().any(|e| e.name == "inner/a.txt"));
        let file = extract_one(&path, "inner/a.txt", &t.0, &|| true).unwrap();
        assert_eq!(std::fs::read_to_string(file.path()).unwrap(), "seven");
    }
}
