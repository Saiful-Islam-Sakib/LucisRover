use super::{
    CreatedEntry, CreationError, FileIdentity, FileReference,
    copy::{CopyError, CopyReceipt, CopyResult},
    creation_windows::{child_name, open_parent},
    links::{JUNCTION, LinkSnapshot, MAX_REPARSE_BYTES},
    windows::{identity, mark_removed, open},
};
use crate::{error::io_error, wstr::wide_path_checked};
use lucis_rover_core::{
    links::LinkKind,
    path::{os_path, plain_path},
};
use std::{
    fs::{self, File},
    io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt, io::AsRawHandle},
    path::{Component, Path, Prefix},
};
use windows::{
    Wdk::Storage::FileSystem::{FILE_LINK_INFORMATION, FileLinkInformation, NtSetInformationFile},
    Win32::{
        Foundation::{HANDLE, RtlNtStatusToDosError},
        Storage::FileSystem::{
            DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_ATTRIBUTE_TAG_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_MODE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FileAttributeTagInfo, GetFileInformationByHandleEx,
        },
        System::{
            IO::{DeviceIoControl, IO_STATUS_BLOCK},
            Ioctl::{FSCTL_GET_REPARSE_POINT, FSCTL_SET_REPARSE_POINT},
        },
    },
};

const SHARE_ALL: FILE_SHARE_MODE =
    FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0);

fn before_creation(error: io::Error) -> CreationError {
    CreationError {
        error,
        uncertain: false,
    }
}

pub fn create_hard_link(target: &Path, link: &Path) -> Result<FileIdentity, CreationError> {
    let file =
        open(target, DELETE.0 | FILE_READ_ATTRIBUTES.0, SHARE_ALL).map_err(before_creation)?;
    let meta = file.metadata().map_err(before_creation)?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(before_creation(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a hard link must refer to an ordinary file",
        )));
    }
    let identity = identity(&file).map_err(before_creation)?;
    let (parent, name) = open_parent(link).map_err(before_creation)?;
    let name = child_name(name).map_err(before_creation)?;
    let offset = std::mem::offset_of!(FILE_LINK_INFORMATION, FileName);
    let bytes = (offset + name.len() * 2).max(std::mem::size_of::<FILE_LINK_INFORMATION>());
    let mut buffer = vec![0u64; bytes.div_ceil(std::mem::size_of::<u64>())];
    let info = buffer.as_mut_ptr().cast::<FILE_LINK_INFORMATION>();
    // SAFETY: aligned, sufficiently sized storage and a checked counted single-component name.
    unsafe {
        info.write(FILE_LINK_INFORMATION {
            RootDirectory: HANDLE(parent.as_raw_handle()),
            FileNameLength: ((name.len() - 1) * 2) as u32,
            FileName: [0],
            ..FILE_LINK_INFORMATION::default()
        });
        std::ptr::copy_nonoverlapping(
            name.as_ptr(),
            std::ptr::addr_of_mut!((*info).FileName).cast::<u16>(),
            name.len(),
        );
    }
    let mut status_block = IO_STATUS_BLOCK::default();
    // SAFETY: the synchronous source and parent handles and the counted buffer remain live.
    // ReplaceIfExists=false forbids changing any existing destination entry.
    let status = unsafe {
        NtSetInformationFile(
            HANDLE(file.as_raw_handle()),
            &mut status_block,
            info.cast(),
            bytes as u32,
            FileLinkInformation,
        )
    };
    if status.0 < 0 {
        // SAFETY: the conversion accepts every NTSTATUS value and owns no resources.
        return Err(before_creation(io::Error::from_raw_os_error(unsafe {
            RtlNtStatusToDosError(status)
        }
            as i32)));
    }
    Ok(identity)
}

pub fn create_junction(target: &Path, link: &Path) -> Result<FileIdentity, CreationError> {
    let target = plain_path(std::path::absolute(os_path(target)).map_err(before_creation)?);
    if !matches!(
        target.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    ) {
        return Err(before_creation(io::Error::new(
            io::ErrorKind::Unsupported,
            "a junction can only point to a folder on a local drive (use a symbolic link)",
        )));
    }
    wide_path_checked(&target).map_err(before_creation)?;
    if !fs::metadata(os_path(&target))
        .map_err(before_creation)?
        .is_dir()
    {
        return Err(before_creation(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a junction must point to an existing folder",
        )));
    }
    let print: Vec<_> = target.as_os_str().encode_wide().collect();
    let substitute: Vec<_> = r"\??\"
        .encode_utf16()
        .chain(print.iter().copied())
        .collect();
    let path_bytes = (substitute.len() + print.len() + 2) * 2;
    if path_bytes > MAX_REPARSE_BYTES - 16 {
        return Err(before_creation(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the junction target exceeds the Windows reparse-data limit",
        )));
    }
    let mut data = Vec::with_capacity(16 + path_bytes);
    data.extend(JUNCTION.to_le_bytes());
    data.extend(((8 + path_bytes) as u16).to_le_bytes());
    data.extend(0u16.to_le_bytes());
    data.extend(0u16.to_le_bytes());
    data.extend(((substitute.len() * 2) as u16).to_le_bytes());
    data.extend(((substitute.len() * 2 + 2) as u16).to_le_bytes());
    data.extend(((print.len() * 2) as u16).to_le_bytes());
    for unit in substitute.iter().chain(&[0]).chain(&print).chain(&[0]) {
        data.extend(unit.to_le_bytes());
    }
    let snapshot = LinkSnapshot::new(true, data).map_err(before_creation)?;
    restore_link(link, &snapshot)
}

pub fn restore_link(link: &Path, snapshot: &LinkSnapshot) -> Result<FileIdentity, CreationError> {
    Ok(produce_link(link, snapshot)?.identity())
}

fn produce_link(link: &Path, snapshot: &LinkSnapshot) -> Result<FileReference, CreationError> {
    let created =
        CreatedEntry::create_reparse(link, snapshot.directory()).map_err(before_creation)?;
    complete_link(created, link, snapshot)
}

fn complete_link(
    mut created: CreatedEntry,
    link: &Path,
    snapshot: &LinkSnapshot,
) -> Result<FileReference, CreationError> {
    let result = (|| {
        let expected = created.identity()?;
        let reference = FileReference::open(link)?;
        if reference.identity() != expected {
            return Err(io::Error::other(
                "the created link entry was replaced before its reference could be retained; the replacement was not modified",
            ));
        }
        // SAFETY: the original create-new handle and validated bounded input stay live.
        unsafe {
            DeviceIoControl(
                HANDLE(created.file_mut().as_raw_handle()),
                FSCTL_SET_REPARSE_POINT,
                Some(snapshot.data().as_ptr().cast()),
                snapshot.data().len() as u32,
                None,
                0,
                None,
                None,
            )
        }
        .map_err(io_error)
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("set the created link's reparse data: {error}"),
            )
        })?;
        Ok(reference)
    })();
    result.map_err(|error| match created.discard() {
        Ok(()) => before_creation(error),
        Err(cleanup) => CreationError {
            error: io::Error::other(format!(
                "{error}; exact cleanup of the created link entry failed: {cleanup}; inspect the destination"
            )),
            uncertain: true,
        },
    })
}

pub fn copy_junction(source: &Path, destination: &Path) -> CopyResult {
    let source = FileReference::open_source(source).map_err(CopyError::before_copy)?;
    let snapshot = snapshot(&source.file).map_err(CopyError::before_copy)?;
    if snapshot.kind() != LinkKind::Junction {
        return Err(CopyError::before_copy(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the selected source is no longer a junction",
        )));
    }
    let destination = produce_link(destination, &snapshot).map_err(|error| CopyError {
        error: error.error,
        destination: None,
        uncertain: error.uncertain,
    })?;
    Ok(CopyReceipt {
        source,
        destination,
        bytes: 0,
    })
}

pub fn read_link(path: &Path) -> io::Result<LinkSnapshot> {
    let file = open(path, FILE_READ_ATTRIBUTES.0, FILE_SHARE_READ)?;
    snapshot(&file)
}

pub fn link_kind(path: &Path) -> io::Result<LinkKind> {
    let file = open(path, FILE_READ_ATTRIBUTES.0, SHARE_ALL)?;
    let mut tag = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: the no-follow handle and correctly sized writable tag buffer remain live.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileAttributeTagInfo,
            &mut tag as *mut _ as *mut _,
            std::mem::size_of_val(&tag) as u32,
        )
    }
    .map_err(io_error)?;
    match tag.ReparseTag {
        JUNCTION => Ok(LinkKind::Junction),
        super::links::SYMBOLIC => Ok(LinkKind::Symbolic),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the entry isn't a symbolic link or junction",
        )),
    }
}

pub fn remove_link(path: &Path, expected: FileIdentity) -> io::Result<LinkSnapshot> {
    let file = open(path, DELETE.0 | FILE_READ_ATTRIBUTES.0, FILE_SHARE_READ)?;
    if identity(&file)? != expected {
        return Err(io::Error::other(
            "the confirmed link was replaced; the replacement was not removed",
        ));
    }
    let snapshot = snapshot(&file)?;
    mark_removed(&file)?;
    Ok(snapshot)
}

pub(super) fn same_link(left: &FileReference, right: &FileReference) -> io::Result<bool> {
    Ok(snapshot(&left.file)? == snapshot(&right.file)?)
}

fn snapshot(file: &File) -> io::Result<LinkSnapshot> {
    let mut data = vec![0u8; MAX_REPARSE_BYTES];
    let mut returned = 0;
    // SAFETY: a live no-follow file handle and a writable bounded output buffer are supplied.
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            FSCTL_GET_REPARSE_POINT,
            None,
            0,
            Some(data.as_mut_ptr().cast()),
            data.len() as u32,
            Some(&mut returned),
            None,
        )
    }
    .map_err(io_error)?;
    if returned as usize > data.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the native link data exceeds its output buffer",
        ));
    }
    data.truncate(returned as usize);
    LinkSnapshot::new(
        file.metadata()?.file_attributes() & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
        data,
    )
}

#[cfg(test)]
mod tests;
