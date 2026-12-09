//! `std::fs` calls that also work for paths Win32 normally can't handle: longer than the legacy
//! limit, or with parts named like devices (`CON`, `nul.txt`) or ending in a dot or space. Paths
//! go through [`os_path`] (the `\\?\` form only when needed); paths handed back (directory
//! entries) keep the caller's form, so they compare and display like every other path.

#![forbid(unsafe_code)]

use std::fs::{self, File, Metadata, OpenOptions, Permissions};
use std::io;
use std::path::{Path, PathBuf};

pub use crate::fs::{open_for_update, open_snapshot, read_bounded};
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
