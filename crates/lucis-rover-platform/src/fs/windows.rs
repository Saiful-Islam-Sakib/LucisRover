use super::{FileIdentity, FileReference};
use crate::{error::io_error, wstr::wide_path_checked};
use std::{
    fs::File,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle},
    path::Path,
};
use windows::{
    Win32::{
        Foundation::{GENERIC_READ, HANDLE},
        Storage::FileSystem::{
            CreateFileW, DELETE, FILE_DISPOSITION_FLAG_DELETE,
            FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_INFO,
            FILE_DISPOSITION_INFO_EX, FILE_DISPOSITION_INFO_EX_FLAGS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_FLAGS_AND_ATTRIBUTES, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
            FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO,
            FileDispositionInfo, FileDispositionInfoEx, FileIdInfo, FileStandardInfo,
            GetFileInformationByHandleEx, MOVE_FILE_FLAGS, MoveFileExW, OPEN_EXISTING, ReOpenFile,
            SetFileInformationByHandle,
        },
    },
    core::PCWSTR,
};

const SHARE_ALL: FILE_SHARE_MODE =
    FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0);

fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

fn reopen(file: &File, access: u32, share: FILE_SHARE_MODE) -> io::Result<File> {
    // SAFETY: the borrowed original remains open, and success gives an independently owned handle.
    let opened = unsafe { ReOpenFile(handle(file), access, share, FILE_FLAGS_AND_ATTRIBUTES(0)) }
        .map_err(io_error)?;
    // SAFETY: this successful handle has exactly one owner and is closed by File.
    Ok(unsafe { File::from_raw_handle(opened.0) })
}

fn open(path: &Path, access: u32, share: FILE_SHARE_MODE) -> io::Result<File> {
    let path = wide_path_checked(path)?;
    // SAFETY: a live terminated path is supplied; no borrowed security/template handles.
    let opened = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            access,
            share,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .map_err(io_error)?;
    // SAFETY: this successful handle has exactly one owner and is closed by File.
    Ok(unsafe { File::from_raw_handle(opened.0) })
}

fn identity(file: &File) -> io::Result<FileIdentity> {
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the file is open and the writable buffer has the documented size/layout.
    unsafe {
        GetFileInformationByHandleEx(
            handle(file),
            FileIdInfo,
            &mut info as *mut _ as *mut _,
            std::mem::size_of_val(&info) as u32,
        )
    }
    .map_err(io_error)?;
    Ok(FileIdentity {
        volume: info.VolumeSerialNumber,
        file: info.FileId.Identifier,
    })
}

fn reference(file: File) -> io::Result<FileReference> {
    Ok(FileReference {
        identity: identity(&file)?,
        file,
    })
}

fn mark_removed(file: &File) -> io::Result<()> {
    if file.metadata()?.permissions().readonly() {
        let info = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_INFO_EX_FLAGS(
                FILE_DISPOSITION_FLAG_DELETE.0 | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE.0,
            ),
        };
        // SAFETY: the handle has DELETE access; the live buffer has the specified layout.
        unsafe {
            SetFileInformationByHandle(
                handle(file),
                FileDispositionInfoEx,
                &info as *const _ as *const _,
                std::mem::size_of_val(&info) as u32,
            )
        }
        .map_err(io_error)
    } else {
        let info = FILE_DISPOSITION_INFO { DeleteFile: 1 };
        // SAFETY: the handle has DELETE access; the live buffer has the specified layout.
        unsafe {
            SetFileInformationByHandle(
                handle(file),
                FileDispositionInfo,
                &info as *const _ as *const _,
                std::mem::size_of_val(&info) as u32,
            )
        }
        .map_err(io_error)
    }
}

impl FileReference {
    pub fn from_file(file: &File) -> io::Result<Self> {
        reference(reopen(file, FILE_READ_ATTRIBUTES.0, SHARE_ALL)?)
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        reference(open(path, FILE_READ_ATTRIBUTES.0, SHARE_ALL)?)
    }

    /// Reads the referenced object, excluding other writers and deletion until this reader closes.
    pub fn read_snapshot(&self) -> io::Result<File> {
        let reader = reopen(&self.file, GENERIC_READ.0, FILE_SHARE_READ)?;
        if identity(&reader)? != self.identity {
            return Err(io::Error::other(
                "the referenced file now resolves to a different object",
            ));
        }
        Ok(reader)
    }

    pub fn matches_path(&self, path: &Path) -> io::Result<bool> {
        Ok(identity(&open(path, FILE_READ_ATTRIBUTES.0, SHARE_ALL)?)? == self.identity)
    }

    pub fn is_removed(&self) -> io::Result<bool> {
        let mut info = FILE_STANDARD_INFO::default();
        // SAFETY: the reference is open and the writable buffer has the specified size/layout.
        unsafe {
            GetFileInformationByHandleEx(
                handle(&self.file),
                FileStandardInfo,
                &mut info as *mut _ as *mut _,
                std::mem::size_of_val(&info) as u32,
            )
        }
        .map_err(io_error)?;
        Ok(info.DeletePending != 0 || info.NumberOfLinks == 0)
    }

    /// Deletes only this referenced object, even when another item now occupies its old pathname.
    pub fn discard(&self) -> io::Result<()> {
        if self.is_removed()? {
            return Ok(());
        }
        let file = reopen(
            &self.file,
            DELETE.0 | FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ,
        )?;
        mark_removed(&file)
    }

    /// Removes the source name only when it still identifies the referenced file.
    pub fn remove_at(&self, path: &Path) -> io::Result<()> {
        let file = open(path, DELETE.0 | FILE_READ_ATTRIBUTES.0, FILE_SHARE_READ)?;
        if identity(&file)? != self.identity {
            return Err(io::Error::other(
                "the source path now identifies a different file; it was not removed",
            ));
        }
        mark_removed(&file)
    }
}

pub fn move_no_replace(source: &Path, destination: &Path) -> io::Result<()> {
    let (source, destination) = (wide_path_checked(source)?, wide_path_checked(destination)?);
    // SAFETY: live terminated native buffers; zero flags forbid replacement and copy/delete.
    unsafe {
        MoveFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(destination.as_ptr()),
            MOVE_FILE_FLAGS(0),
        )
    }
    .map_err(io_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Read,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Temp(PathBuf);

    impl Temp {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "lucis-platform-{tag}-{}-{stamp}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            if let Err(error) = std::fs::remove_dir_all(&self.0) {
                eprintln!(
                    "Owned platform fixture cleanup failed at {}: {error}",
                    self.0.display()
                );
            }
        }
    }

    #[test]
    fn reference_reads_and_discards_the_owned_object_not_its_replacement() {
        let temp = Temp::new("reference-replacement");
        let path = temp.0.join("copied");
        let moved = temp.0.join("moved");
        std::fs::write(&path, b"owned copy").unwrap();
        let opened = File::open(&path).unwrap();
        let reference = FileReference::from_file(&opened).unwrap();
        drop(opened);
        std::fs::rename(&path, &moved).unwrap();
        std::fs::write(&path, b"foreign replacement").unwrap();
        assert!(!reference.matches_path(&path).unwrap());
        assert!(reference.matches_path(&moved).unwrap());
        let mut reader = reference.read_snapshot().unwrap();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"owned copy");
        drop(reader);
        reference.discard().unwrap();
        assert!(reference.is_removed().unwrap());
        drop(reference);
        assert!(!moved.exists());
        assert_eq!(std::fs::read(&path).unwrap(), b"foreign replacement");
    }

    #[test]
    fn source_removal_rejects_a_replacement_and_snapshot_readers_block_mutation() {
        let temp = Temp::new("reference-source");
        let path = temp.0.join("source");
        let moved = temp.0.join("moved");
        std::fs::write(&path, b"original source").unwrap();
        let reference = FileReference::open(&path).unwrap();
        let reader = reference.read_snapshot().unwrap();
        assert_eq!(
            std::fs::rename(&path, &moved).unwrap_err().raw_os_error(),
            Some(32)
        );
        drop(reader);
        std::fs::rename(&path, &moved).unwrap();
        std::fs::write(&path, b"foreign source").unwrap();
        assert!(
            reference
                .remove_at(&path)
                .unwrap_err()
                .to_string()
                .contains("different file")
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"foreign source");
        assert_eq!(std::fs::read(&moved).unwrap(), b"original source");
    }

    #[test]
    fn reference_discard_handles_owned_readonly_files_without_changing_foreign_attributes() {
        let temp = Temp::new("reference-readonly");
        let path = temp.0.join("copy");
        let moved = temp.0.join("moved-copy");
        let mut opened = File::create(&path).unwrap();
        std::io::Write::write_all(&mut opened, b"owned copy").unwrap();
        let reference = FileReference::from_file(&opened).unwrap();
        drop(opened);
        std::fs::rename(&path, &moved).unwrap();
        std::fs::write(&path, b"foreign replacement").unwrap();
        let mut permissions = std::fs::metadata(&moved).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&moved, permissions).unwrap();
        reference.discard().unwrap();
        assert!(reference.is_removed().unwrap());
        drop(reference);
        assert!(!moved.exists());
        assert_eq!(std::fs::read(&path).unwrap(), b"foreign replacement");
        assert!(!std::fs::metadata(&path).unwrap().permissions().readonly());
    }
}
