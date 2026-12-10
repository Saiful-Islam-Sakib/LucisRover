use super::{FileIdentity, FileReference};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Seek},
    os::unix::fs::MetadataExt,
    path::Path,
};

fn reference(file: File) -> io::Result<FileReference> {
    let metadata = file.metadata()?;
    let mut id = [0; 16];
    id[..8].copy_from_slice(&metadata.ino().to_le_bytes());
    Ok(FileReference {
        file,
        identity: FileIdentity {
            volume: metadata.dev(),
            file: id,
        },
    })
}

pub fn link_count(file: &File) -> io::Result<u64> {
    Ok(file.metadata()?.nlink())
}

impl FileReference {
    pub fn from_file(file: &File) -> io::Result<Self> {
        reference(file.try_clone()?)
    }

    pub fn from_file_guarded_read(file: &File) -> io::Result<Self> {
        Self::from_file(file)
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        reference(File::open(path)?)
    }

    pub fn open_source(path: &Path) -> io::Result<Self> {
        Self::open(path)
    }

    pub fn open_snapshot(path: &Path) -> io::Result<Self> {
        Self::open(path)
    }

    pub fn read_snapshot(&self) -> io::Result<File> {
        let mut reader = self.file.try_clone()?;
        reader.rewind()?;
        Ok(reader)
    }

    pub fn matches_path(&self, path: &Path) -> io::Result<bool> {
        Ok(Self::open(path)?.identity == self.identity)
    }

    pub fn open_child_entry(&self, _name: &OsStr) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "no-follow relative child references aren't supported by this adapter",
        ))
    }

    pub fn pin_path(&self, _path: &Path) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "pathname entry pinning isn't supported by this adapter",
        ))
    }

    pub fn is_removed(&self) -> io::Result<bool> {
        Ok(self.file.metadata()?.nlink() == 0)
    }

    pub fn discard(&self) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "atomic by-reference cleanup isn't supported by this adapter",
        ))
    }

    pub fn remove_at(&self, _path: &Path) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "atomic identity-checked removal isn't supported by this adapter",
        ))
    }

    pub fn move_at_no_replace(&self, _source: &Path, _destination: &Path) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "atomic identity-checked moves aren't supported by this adapter",
        ))
    }
}
