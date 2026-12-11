use super::{
    CreatedEntry, CreationError, FileIdentity, FileReference,
    copy::{CopyError, CopyReceipt, CopyResult},
    creation_windows::{child_name, open_child, open_parent},
    links::{JUNCTION, LinkSnapshot, MAX_REPARSE_BYTES},
    windows::{identity, mark_removed, open, rename},
};
use crate::{error::io_error, wstr::wide_path_checked};
use lucis_rover_core::{
    links::LinkKind,
    path::{os_path, plain_path},
};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt, io::AsRawHandle},
    path::{Component, Path, Prefix},
};
use windows::{
    Wdk::Storage::FileSystem::{
        FILE_LINK_INFORMATION, FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_REPARSE_POINT,
        FILE_SYNCHRONOUS_IO_NONALERT, FileLinkInformation, NTCREATEFILE_CREATE_OPTIONS,
        NtSetInformationFile,
    },
    Win32::{
        Foundation::{HANDLE, RtlNtStatusToDosError},
        Storage::FileSystem::{
            DELETE, FILE_ACCESS_RIGHTS, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_ATTRIBUTE_TAG_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_MODE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FileAttributeTagInfo, GetFileInformationByHandleEx,
            SYNCHRONIZE,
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
    if snapshot.kind() == LinkKind::Symbolic {
        // Setting symbolic reparse data needs the privilege; Developer Mode only covers
        // CreateSymbolicLinkW. The rebuilt link must match the original data exactly.
        let target = snapshot.symbolic_target().map_err(before_creation)?;
        let directory = snapshot.directory();
        return stage_symbolic(link, directory, Some(snapshot), |staged| {
            symbolic(Path::new(&target), staged, directory)
        });
    }
    let created =
        CreatedEntry::create_reparse(link, snapshot.directory()).map_err(before_creation)?;
    complete_link(created, link, snapshot)
}

/// Creates a symbolic link owned by this producer, preserving Developer Mode support.
///
/// CreateSymbolicLinkW returns no handle, so the link is created inside a fresh
/// creator-owned staging folder with a random name, opened relative to that folder's
/// handle, verified and moved into place by handle without replacing any entry.
/// The returned identity therefore comes from the moved object, not a later lookup of
/// `link`. A same-user process that discovers the random staging name during the brief
/// creation window could still substitute an equivalent symbolic link there.
pub fn create_symbolic_link(
    target: &Path,
    link: &Path,
    directory: bool,
) -> Result<FileIdentity, CreationError> {
    Ok(stage_symbolic(link, directory, None, |staged| {
        symbolic(target, staged, directory)
    })?
    .identity())
}

fn symbolic(target: &Path, staged: &Path, directory: bool) -> io::Result<()> {
    let staged = os_path(staged);
    if directory {
        std::os::windows::fs::symlink_dir(target, staged)
    } else {
        std::os::windows::fs::symlink_file(target, staged)
    }
    .map_err(|error| {
        if error.raw_os_error() == Some(1314) {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "creating symbolic links needs Developer Mode or administrator rights (a junction or hard link doesn't)",
            )
        } else {
            error
        }
    })
}

const STAGED: &str = "link";

fn stage_symbolic(
    link: &Path,
    directory: bool,
    expected: Option<&LinkSnapshot>,
    create: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<FileReference, CreationError> {
    child_name(link.file_name().unwrap_or_default()).map_err(before_creation)?;
    let parent = link
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let suffix: String = crate::random::bytes::<8>()
        .map_err(before_creation)?
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let staging_path = parent.join(format!(".lucis-link-{suffix}.tmp"));
    let mut staging = CreatedEntry::create_directory(&staging_path).map_err(before_creation)?;
    let uncertain = |error: String| CreationError {
        error: io::Error::other(error),
        uncertain: true,
    };
    let result = (|| {
        create(&staging_path.join(STAGED)).map_err(before_creation)?;
        let entry = open_child(
            staging.file_mut(),
            OsStr::new(STAGED),
            FILE_ACCESS_RIGHTS(DELETE.0 | FILE_READ_ATTRIBUTES.0 | SYNCHRONIZE.0),
            SHARE_ALL,
            FILE_OPEN,
            NTCREATEFILE_CREATE_OPTIONS(
                FILE_OPEN_FOR_BACKUP_INTENT.0
                    | FILE_OPEN_REPARSE_POINT.0
                    | FILE_SYNCHRONOUS_IO_NONALERT.0,
            ),
        )
        .map_err(|error| {
            uncertain(format!(
                "the new symbolic link couldn't be opened in its staging folder {}: {error}",
                staging_path.display()
            ))
        })?;
        let checked = snapshot(&entry).and_then(|data| {
            let expected_data = expected.is_none_or(|expected| *expected == data);
            if data.kind() == LinkKind::Symbolic && data.directory() == directory && expected_data {
                Ok(())
            } else if expected_data {
                Err(io::Error::other(
                    "the staged entry isn't the expected symbolic link",
                ))
            } else {
                Err(io::Error::other(
                    "the rebuilt symbolic link doesn't match the original link data",
                ))
            }
        });
        if let Err(error) = checked {
            // Discard only our own verified-kind link whose data differs; leave anything else.
            let ours = expected.is_some() && link_kind_of(&entry) == Some(LinkKind::Symbolic);
            return Err(if ours && mark_removed(&entry).is_ok() {
                before_creation(error)
            } else {
                uncertain(format!(
                    "{error}; it was left in the staging folder {}",
                    staging_path.display()
                ))
            });
        }
        let reference = FileReference {
            identity: identity(&entry).map_err(|error| {
                uncertain(format!(
                    "the new symbolic link's identity couldn't be read in {}: {error}",
                    staging_path.display()
                ))
            })?,
            file: entry,
        };
        if let Err(error) = rename(&reference.file, link, false) {
            return Err(match mark_removed(&reference.file) {
                Ok(()) => before_creation(error),
                Err(cleanup) => uncertain(format!(
                    "{error}; removing the unpublished link in {} failed: {cleanup}",
                    staging_path.display()
                )),
            });
        }
        Ok(reference)
    })();
    // The link has been moved out, or marked removed and closed, unless it was left behind.
    let cleanup = staging.discard();
    match result {
        Ok(reference) => {
            if let Err(error) = cleanup {
                eprintln!(
                    "Created a symbolic link, but its empty staging folder {} remains: {error}",
                    staging_path.display()
                );
            }
            Ok(reference)
        }
        Err(mut error) => {
            if let Err(cleanup) = cleanup {
                error.error = io::Error::new(
                    error.error.kind(),
                    format!(
                        "{}; the staging folder {} remains: {cleanup}",
                        error.error,
                        staging_path.display()
                    ),
                );
            }
            Err(error)
        }
    }
}

fn link_kind_of(file: &File) -> Option<LinkKind> {
    snapshot(file).ok().map(|data| data.kind())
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
    copy_reparse(source, destination, Some(LinkKind::Junction))
}

/// Recreates a junction or symbolic link (not its target) with producer-owned identity.
pub fn copy_link(source: &Path, destination: &Path) -> CopyResult {
    copy_reparse(source, destination, None)
}

fn copy_reparse(source: &Path, destination: &Path, kind: Option<LinkKind>) -> CopyResult {
    let source = FileReference::open_source(source).map_err(CopyError::before_copy)?;
    let snapshot = snapshot(&source.file).map_err(CopyError::before_copy)?;
    if kind.is_some_and(|kind| snapshot.kind() != kind) {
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
