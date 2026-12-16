use super::{FileIdentity, FileReference};
use crate::{error::io_error, wstr::wide_path_checked};
use std::{
    ffi::OsString,
    fs::File,
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path},
    process::Child,
};
use windows::{
    Win32::{
        Foundation::{
            DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_NOT_SUPPORTED, GENERIC_READ, HANDLE,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CreateFileW, DELETE, FILE_ATTRIBUTE_DIRECTORY,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_FLAG_DELETE,
            FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_INFO,
            FILE_DISPOSITION_INFO_EX, FILE_DISPOSITION_INFO_EX_FLAGS, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_FLAGS_AND_ATTRIBUTES, FILE_ID_INFO,
            FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FILE_RENAME_INFO_0, FILE_SHARE_DELETE,
            FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO,
            FileDispositionInfo, FileDispositionInfoEx, FileIdInfo, FileRenameInfo,
            FileStandardInfo, GETFINALPATHNAMEBYHANDLE_FLAGS, GetFileInformationByHandle,
            GetFileInformationByHandleEx, GetFinalPathNameByHandleW, MOVE_FILE_FLAGS, MoveFileExW,
            OPEN_EXISTING, ReOpenFile, SetFileInformationByHandle, VOLUME_NAME_DOS,
            VOLUME_NAME_GUID,
        },
        System::Threading::GetCurrentProcess,
    },
    core::PCWSTR,
};

const SHARE_ALL: FILE_SHARE_MODE =
    FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0);

fn handle(file: &File) -> HANDLE {
    HANDLE(file.as_raw_handle())
}

fn reopen(file: &File, access: u32, share: FILE_SHARE_MODE) -> io::Result<File> {
    if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
        return reopen_directory(file, access, share);
    }
    // SAFETY: the borrowed original remains open, and success gives an independently owned handle.
    let opened = unsafe {
        ReOpenFile(
            handle(file),
            access,
            share,
            FILE_FLAGS_AND_ATTRIBUTES(
                FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0,
            ),
        )
    }
    .map_err(io_error)?;
    // SAFETY: this successful handle has exactly one owner and is closed by File.
    Ok(unsafe { File::from_raw_handle(opened.0) })
}

fn reopen_directory(file: &File, access: u32, share: FILE_SHARE_MODE) -> io::Result<File> {
    let expected = identity(file)?;
    let name = match final_path_by_handle(file, VOLUME_NAME_GUID) {
        Ok(name) => name,
        Err(error) if error.raw_os_error() == Some(ERROR_NOT_SUPPORTED.0 as i32) => {
            final_path_by_handle(file, VOLUME_NAME_DOS)?
        }
        Err(error) => return Err(error),
    };
    // Directory handles cannot use ReOpenFile here. The original keeps its ID live
    // while a new no-follow handle verifies the retained object's current native name.
    let opened = open(Path::new(&name), access, share)?;
    if identity(&opened)? != expected {
        return Err(io::Error::other(
            "the directory's current name identifies a different object; it was not modified",
        ));
    }
    Ok(opened)
}

fn final_path_by_handle(
    file: &File,
    volume: GETFINALPATHNAMEBYHANDLE_FLAGS,
) -> io::Result<OsString> {
    let mut name = vec![0u16; 512];
    loop {
        // SAFETY: the retained object and writable native-name buffer remain live.
        let length = unsafe { GetFinalPathNameByHandleW(handle(file), &mut name, volume) } as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < name.len() {
            return Ok(OsString::from_wide(&name[..length]));
        }
        if length >= 32768 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the native path exceeds the Windows path limit",
            ));
        }
        name.resize((name.len() * 2).max(length + 1).min(32768), 0);
    }
}

pub(super) fn open(path: &Path, access: u32, share: FILE_SHARE_MODE) -> io::Result<File> {
    let path = wide_path_checked(path)?;
    // SAFETY: a live terminated path is supplied; no borrowed security/template handles.
    let opened = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            access,
            share,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(
                FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0,
            ),
            None,
        )
    }
    .map_err(io_error)?;
    // SAFETY: this successful handle has exactly one owner and is closed by File.
    Ok(unsafe { File::from_raw_handle(opened.0) })
}

pub(super) fn identity(file: &File) -> io::Result<FileIdentity> {
    let mut info = FILE_ID_INFO::default();
    // SAFETY: the file is open and the writable buffer has the documented size/layout.
    if let Err(error) = unsafe {
        GetFileInformationByHandleEx(
            handle(file),
            FileIdInfo,
            &mut info as *mut _ as *mut _,
            std::mem::size_of_val(&info) as u32,
        )
    } {
        let error = io_error(error);
        if error.raw_os_error() == Some(ERROR_NOT_SUPPORTED.0 as i32) {
            return legacy_identity(file);
        }
        return Err(error);
    }
    Ok(FileIdentity {
        volume: info.VolumeSerialNumber,
        file: info.FileId.Identifier,
    })
}

fn legacy_identity(file: &File) -> io::Result<FileIdentity> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the live file handle and writable information structure meet the API contract.
    unsafe { GetFileInformationByHandle(handle(file), &mut info) }.map_err(io_error)?;
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    if index == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "the filesystem does not provide a stable file index",
        ));
    }
    let path = final_path_by_handle(file, VOLUME_NAME_DOS)?;
    let prefix = match Path::new(&path).components().next() {
        Some(Component::Prefix(prefix)) => prefix.as_os_str(),
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the filesystem does not provide a stable volume name",
            ));
        }
    };
    Ok(legacy_file_identity(
        info.dwVolumeSerialNumber,
        index,
        prefix,
    ))
}

fn legacy_file_identity(
    volume_serial: u32,
    index: u64,
    volume_prefix: &std::ffi::OsStr,
) -> FileIdentity {
    let mut volume_hash = blake3::Hasher::new();
    volume_hash.update(b"Lucis Rover legacy volume identity v1\0");
    volume_hash.update(&volume_serial.to_le_bytes());
    for mut unit in volume_prefix.encode_wide() {
        if (b'A' as u16..=b'Z' as u16).contains(&unit) {
            unit += b'a' as u16 - b'A' as u16;
        }
        volume_hash.update(&unit.to_le_bytes());
    }
    let volume_digest = volume_hash.finalize();
    let mut volume_bytes = [0; 8];
    volume_bytes.copy_from_slice(&volume_digest.as_bytes()[..8]);
    let volume = u64::from_le_bytes(volume_bytes);

    let mut file_hash = blake3::Hasher::new();
    file_hash.update(b"Lucis Rover legacy file identity v1\0");
    file_hash.update(volume_digest.as_bytes());
    file_hash.update(&index.to_le_bytes());
    let mut file_id = [0; 16];
    file_id.copy_from_slice(&file_hash.finalize().as_bytes()[..16]);
    FileIdentity {
        volume,
        file: file_id,
    }
}

fn reference(file: File) -> io::Result<FileReference> {
    Ok(FileReference {
        identity: identity(&file)?,
        file,
    })
}

pub(super) fn mark_removed(file: &File) -> io::Result<()> {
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

fn standard_info(file: &File) -> io::Result<FILE_STANDARD_INFO> {
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: the file is open and the writable buffer has the specified size/layout.
    unsafe {
        GetFileInformationByHandleEx(
            handle(file),
            FileStandardInfo,
            &mut info as *mut _ as *mut _,
            std::mem::size_of_val(&info) as u32,
        )
    }
    .map_err(io_error)?;
    Ok(info)
}

pub fn link_count(file: &File) -> io::Result<u64> {
    Ok(standard_info(file)?.NumberOfLinks.into())
}

impl FileReference {
    pub(crate) fn retain_in_child(&self, child: &Child) -> io::Result<()> {
        let mut retained = HANDLE::default();
        // SAFETY: both original handles remain borrowed for the synchronous duplication.
        // The new, non-inheritable handle belongs to the owned child's handle table, not
        // this process. Windows closes it at that child's exit; it is never a parent HANDLE.
        unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                handle(&self.file),
                HANDLE(child.as_raw_handle()),
                &mut retained,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
        }
        .map_err(io_error)
    }

    pub fn from_file(file: &File) -> io::Result<Self> {
        reference(reopen(file, FILE_READ_ATTRIBUTES.0, SHARE_ALL)?)
    }

    /// Holds copied source bytes stable while permitting identity-checked source removal.
    pub fn from_file_guarded_read(file: &File) -> io::Result<Self> {
        reference(reopen(
            file,
            GENERIC_READ.0,
            FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0),
        )?)
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        reference(open(path, FILE_READ_ATTRIBUTES.0, SHARE_ALL)?)
    }

    pub fn open_source(path: &Path) -> io::Result<Self> {
        reference(open(
            path,
            GENERIC_READ.0,
            FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0),
        )?)
    }

    /// Holds this path entry and its contents stable while a dependent mutation completes.
    pub fn open_snapshot(path: &Path) -> io::Result<Self> {
        reference(open(path, GENERIC_READ.0, FILE_SHARE_READ)?)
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

    /// Pins an ordinary pathname entry during a handoff without blocking readers or writers.
    pub fn pin_path(&self, path: &Path) -> io::Result<Self> {
        let pinned = reference(open(
            path,
            GENERIC_READ.0,
            FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0),
        )?)?;
        if pinned.identity != self.identity
            || pinned.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        {
            return Err(io::Error::other(
                "the confirmed entry was replaced or changed into a reparse point; it was not opened",
            ));
        }
        Ok(pinned)
    }

    pub fn is_removed(&self) -> io::Result<bool> {
        let info = standard_info(&self.file)?;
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
        if identity(&file)? != self.identity {
            return Err(io::Error::other(
                "the reopened object differs from the confirmed file; it was not removed",
            ));
        }
        mark_removed(&file)
    }

    /// Removes the source name only when it still identifies the referenced file.
    pub fn remove_at(&self, path: &Path) -> io::Result<()> {
        mark_removed(&self.open_at_for_mutation(path)?)
    }

    fn open_at_for_mutation(&self, path: &Path) -> io::Result<File> {
        let file = open(path, DELETE.0 | FILE_READ_ATTRIBUTES.0, FILE_SHARE_READ)?;
        if identity(&file)? != self.identity {
            return Err(io::Error::other(
                "the source path now identifies a different file; it was not modified",
            ));
        }
        Ok(file)
    }

    /// Moves the expected entry by handle, forbidding replacement and cross-volume copying.
    pub fn move_at_no_replace(&self, source: &Path, destination: &Path) -> io::Result<()> {
        let file = self.open_at_for_mutation(source)?;
        rename(&file, destination, false)
    }
}

pub(super) fn rename(file: &File, destination: &Path, replace: bool) -> io::Result<()> {
    destination.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the destination has no filename",
        )
    })?;
    let name = wide_path_checked(destination)?;
    let storage_bytes = name.len().checked_mul(2).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the destination name is too large",
        )
    })?;
    let name_bytes = storage_bytes - 2;
    let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = offset
        .checked_add(storage_bytes)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "the destination name is too large",
            )
        })?
        .max(std::mem::size_of::<FILE_RENAME_INFO>());
    let name_bytes = u32::try_from(name_bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the destination name is too large",
        )
    })?;
    let buffer_bytes = u32::try_from(bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the rename buffer is too large",
        )
    })?;
    let mut buffer = vec![0u64; bytes.div_ceil(std::mem::size_of::<u64>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: u64 storage has sufficient size/alignment; the counted name fits this allocation.
    unsafe {
        info.write(FILE_RENAME_INFO {
            Anonymous: FILE_RENAME_INFO_0 {
                ReplaceIfExists: u8::from(replace),
            },
            RootDirectory: HANDLE::default(),
            FileNameLength: name_bytes,
            FileName: [0],
        });
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            std::ptr::addr_of_mut!((*info).FileName).cast::<u16>(),
            name.len(),
        );
    }
    // SAFETY: DELETE source access and the counted, terminated native buffer stay live.
    unsafe { SetFileInformationByHandle(handle(file), FileRenameInfo, info.cast(), buffer_bytes) }
        .map_err(io_error)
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
    fn legacy_ids_are_stable_and_scoped_to_volume_and_file() {
        let ubuntu =
            legacy_file_identity(0, 42, std::ffi::OsStr::new(r"\\?\UNC\wsl.localhost\Ubuntu"));
        assert_eq!(
            ubuntu,
            legacy_file_identity(0, 42, std::ffi::OsStr::new(r"\\?\UNC\WSL.LOCALHOST\ubuntu"),)
        );
        assert_ne!(
            ubuntu,
            legacy_file_identity(0, 42, std::ffi::OsStr::new(r"\\?\UNC\wsl.localhost\Debian"),)
        );
        assert_ne!(
            ubuntu,
            legacy_file_identity(0, 43, std::ffi::OsStr::new(r"\\?\UNC\wsl.localhost\Ubuntu"),)
        );
        let native_prefix = std::ffi::OsString::from_wide(&[b'X' as u16, 0xD800, b'\\' as u16]);
        let replacement_prefix =
            std::ffi::OsString::from_wide(&[b'X' as u16, 0xFFFD, b'\\' as u16]);
        assert_ne!(
            legacy_file_identity(0, 42, &native_prefix),
            legacy_file_identity(0, 42, &replacement_prefix)
        );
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

    #[test]
    fn native_copy_receipts_identify_empty_files_without_guessing_path_ownership() {
        let temp = Temp::new("empty-copy-receipt");
        let source = temp.0.join("source");
        let destination = temp.0.join("copy");
        std::fs::write(&source, []).unwrap();
        let receipt = super::super::copy_file(&source, &destination, &mut |_| true).unwrap();
        assert_eq!(receipt.bytes, 0);
        assert!(receipt.source.matches_path(&source).unwrap());
        assert!(receipt.destination.matches_path(&destination).unwrap());
        assert_eq!(std::fs::read(&destination).unwrap(), []);
    }

    #[test]
    fn referenced_moves_preserve_collisions_replacements_and_native_destination_names() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let temp = Temp::new("reference-move");
        let source = temp.0.join("source");
        let collision = temp.0.join("collision");
        let moved_source = temp.0.join("moved-source");
        std::fs::write(&source, b"owned source").unwrap();
        std::fs::write(&collision, b"existing target").unwrap();
        let reference = FileReference::open(&source).unwrap();
        assert_eq!(
            reference
                .move_at_no_replace(&source, &collision)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(&collision).unwrap(), b"existing target");
        std::fs::rename(&source, &moved_source).unwrap();
        std::fs::write(&source, b"foreign source").unwrap();
        let destination = temp.0.join(OsString::from_wide(&[
            0xd800,
            u16::from(b'x'),
            u16::from(b'.'),
        ]));
        assert!(reference.move_at_no_replace(&source, &destination).is_err());
        assert_eq!(std::fs::read(&source).unwrap(), b"foreign source");
        reference
            .move_at_no_replace(&moved_source, &destination)
            .unwrap();
        assert!(reference.matches_path(&destination).unwrap());
        assert_eq!(
            std::fs::read(lucis_rover_core::path::os_path(&destination)).unwrap(),
            b"owned source"
        );
        assert!(!moved_source.exists());
    }

    #[test]
    fn native_copy_receipt_keeps_source_bytes_stable_until_matching_removal() {
        let temp = Temp::new("copy-source-lease");
        let source = temp.0.join("source");
        let destination = temp.0.join("destination");
        std::fs::write(&source, b"stable copied bytes").unwrap();
        let receipt = super::super::copy_file(&source, &destination, &mut |_| true).unwrap();
        let error = std::fs::OpenOptions::new()
            .write(true)
            .open(&source)
            .unwrap_err();
        assert_eq!(error.raw_os_error(), Some(32));
        let mut reader = receipt.source.read_snapshot().unwrap();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"stable copied bytes");
        drop(reader);
        receipt.source.remove_at(&source).unwrap();
        assert!(receipt.source.is_removed().unwrap());
        drop(receipt);
        assert!(!source.exists());
        assert_eq!(std::fs::read(&destination).unwrap(), b"stable copied bytes");
    }

    #[test]
    fn directory_references_move_only_the_expected_tree_and_never_delete_nonempty_data() {
        let temp = Temp::new("directory-reference");
        let source = temp.0.join("source");
        let destination = temp.0.join("destination");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("owned"), b"owned child").unwrap();
        let reference = FileReference::open(&source).unwrap();
        reference.move_at_no_replace(&source, &destination).unwrap();
        assert!(reference.matches_path(&destination).unwrap());
        assert!(reference.remove_at(&destination).is_err());
        assert_eq!(
            std::fs::read(destination.join("owned")).unwrap(),
            b"owned child"
        );
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("foreign"), b"foreign child").unwrap();
        assert!(
            reference
                .move_at_no_replace(&source, &temp.0.join("wrong-tree"))
                .is_err()
        );
        assert_eq!(
            std::fs::read(source.join("foreign")).unwrap(),
            b"foreign child"
        );
        assert_eq!(
            std::fs::read(destination.join("owned")).unwrap(),
            b"owned child"
        );
    }
}
