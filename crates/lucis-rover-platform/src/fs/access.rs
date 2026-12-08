use super::os_path;
use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};

/// Opens an existing file for a consistent read, excluding writers/deletion on Windows.
pub fn open_snapshot(path: &Path) -> io::Result<File> {
    open_existing(path, false)
}

/// Opens an existing file without truncation, excluding other writers/deletion on Windows.
pub fn open_for_update(path: &Path) -> io::Result<File> {
    open_existing(path, true)
}

fn open_existing(path: &Path, write: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(write);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ: readers may continue, but verification and I/O exclude mutations.
        options.share_mode(1);
    }
    options.open(os_path(path))
}
