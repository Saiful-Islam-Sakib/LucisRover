//! `std::fs` calls that also work for paths Win32 normally can't handle: longer than the legacy
//! limit, or with parts named like devices (`CON`, `nul.txt`) or ending in a dot or space. Paths
//! go through [`os_path`] (the `\\?\` form only when needed); paths handed back (directory
//! entries) keep the caller's form, so they compare and display like every other path.

use std::fs::{self, File, Metadata, OpenOptions, Permissions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub use lucis_rover_core::path::os_path;

/// Drops a `\\?\` prefix from a drive path (as `read_link` returns for junctions).
pub fn plain(p: PathBuf) -> PathBuf {
    lucis_rover_core::path::plain_path(p)
}

pub fn symlink_metadata(p: &Path) -> io::Result<Metadata> {
    fs::symlink_metadata(os_path(p))
}

pub fn metadata(p: &Path) -> io::Result<Metadata> {
    fs::metadata(os_path(p))
}

pub fn create_dir(p: &Path) -> io::Result<()> {
    fs::create_dir(os_path(p))
}

pub fn create_dir_all(p: &Path) -> io::Result<()> {
    fs::create_dir_all(os_path(p))
}

pub fn remove_dir(p: &Path) -> io::Result<()> {
    fs::remove_dir(os_path(p))
}

pub fn remove_file(p: &Path) -> io::Result<()> {
    fs::remove_file(os_path(p))
}

pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(os_path(from), os_path(to))
}

pub fn set_permissions(p: &Path, perms: Permissions) -> io::Result<()> {
    fs::set_permissions(os_path(p), perms)
}

pub fn read_link(p: &Path) -> io::Result<PathBuf> {
    fs::read_link(os_path(p))
}

pub fn open(p: &Path) -> io::Result<File> {
    File::open(os_path(p))
}

/// Opens an existing file for a consistent read, excluding writers/deletion on Windows.
pub fn open_snapshot(p: &Path) -> io::Result<File> {
    open_existing(p, false)
}

/// Opens an existing file without truncation, excluding other writers/deletion on Windows.
pub fn open_for_update(p: &Path) -> io::Result<File> {
    open_existing(p, true)
}

fn open_existing(p: &Path, write: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(write);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ: readers may continue, but verification and I/O exclude mutations.
        options.share_mode(1);
    }
    options.open(os_path(p))
}

/// Reads at most `limit` bytes plus one probe byte, even when earlier metadata is stale.
pub fn read_bounded(reader: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let probe_limit = limit
        .checked_add(1)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Read limit is too large"))?;
    let mut bytes = Vec::new();
    reader.take(probe_limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub fn create(p: &Path) -> io::Result<File> {
    File::create(os_path(p))
}

pub fn create_new(p: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(os_path(p))
}

/// Creates only a new file, excluding other writers/deletion during the copy on Windows.
pub fn create_new_guarded(p: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1);
    }
    options.open(os_path(p))
}

pub fn read(p: &Path) -> io::Result<Vec<u8>> {
    fs::read(os_path(p))
}

pub fn write(p: &Path, data: impl AsRef<[u8]>) -> io::Result<()> {
    fs::write(os_path(p), data)
}

pub fn exists(p: &Path) -> bool {
    symlink_metadata(p).is_ok()
}

pub struct DirEntry {
    inner: fs::DirEntry,
    path: PathBuf,
}

impl DirEntry {
    /// The entry's path under the directory as the caller spelled it.
    pub fn path(&self) -> PathBuf {
        self.path.clone()
    }

    pub fn file_name(&self) -> std::ffi::OsString {
        self.inner.file_name()
    }

    pub fn metadata(&self) -> io::Result<Metadata> {
        self.inner.metadata()
    }

    pub fn file_type(&self) -> io::Result<fs::FileType> {
        self.inner.file_type()
    }
}

pub fn read_dir(dir: &Path) -> io::Result<impl Iterator<Item = io::Result<DirEntry>>> {
    let dir = dir.to_path_buf();
    Ok(fs::read_dir(os_path(&dir))?.map(move |e| {
        e.map(|inner| DirEntry {
            path: dir.join(inner.file_name()),
            inner,
        })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn plain_paths_preserve_non_unicode_drive_and_unc_names() {
        use std::{
            ffi::OsString,
            os::windows::ffi::{OsStrExt, OsStringExt},
        };
        for (extended, normal) in [
            (r"\\?\C:\folder\", r"C:\folder\"),
            (r"\\?\UNC\server\share\", r"\\server\share\"),
        ] {
            let suffix = [0xd800, b'x' as u16];
            let encoded: Vec<_> = extended.encode_utf16().chain(suffix).collect();
            let path = PathBuf::from(OsString::from_wide(&encoded));
            let expected: Vec<_> = normal.encode_utf16().chain(suffix).collect();
            assert_eq!(
                plain(path).as_os_str().encode_wide().collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn special_non_unicode_files_cannot_overwrite_their_lossy_display_aliases() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let temp = crate::testutil::TempDir::new("raw-path");
        let units = [0xd800, b'x' as u16, b'.' as u16];
        let requested = temp.path().join(OsString::from_wide(&units));
        let alias = temp.path().join(String::from_utf16_lossy(&units));
        write(&alias, b"keep alias").unwrap();
        write(&requested, b"native name").unwrap();
        assert_eq!(
            read(&alias).unwrap(),
            b"keep alias",
            "a lossy path overwrote a different file"
        );
        assert_eq!(read(&requested).unwrap(), b"native name");
        let entries: Vec<_> = read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert!(entries.contains(&requested) && entries.contains(&alias));
    }

    #[test]
    fn bounded_reads_do_not_trust_a_files_earlier_size() {
        use std::io::Seek;
        let temp = crate::testutil::TempDir::new("bounded-read");
        let path = temp.path().join("growing");
        write(&path, b"1234").unwrap();
        let mut file = open(&path).unwrap();
        let earlier_size = file.metadata().unwrap().len();
        assert_eq!(read_bounded(&mut file, earlier_size).unwrap(), b"1234");
        file.rewind().unwrap();
        write(&path, b"123456789abcdef").unwrap();
        assert_eq!(read_bounded(&mut file, earlier_size).unwrap(), b"12345");
    }

    #[cfg(windows)]
    #[test]
    fn handles_device_names_trailing_dots_and_long_paths() {
        let t = crate::testutil::TempDir::new("osfs");
        let con = t.path().join("CON");
        create_dir(&con).unwrap();
        let nul = con.join("nul.txt");
        create(&nul).unwrap();
        let dot = t.path().join("dot.");
        rename(&nul, &dot).unwrap();
        assert!(exists(&dot) && !exists(&nul));
        let names: Vec<_> = read_dir(t.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert!(names.contains(&dot) && names.contains(&con));
        let mut deep = t.path().to_path_buf();
        for _ in 0..12 {
            deep.push("a_rather_long_folder_name_to_pass_the_limit");
        }
        create_dir_all(&deep).unwrap();
        assert!(deep.as_os_str().len() > 300 && metadata(&deep).unwrap().is_dir());
        crate::platform::remove_all(t.path()).unwrap();
    }
}
