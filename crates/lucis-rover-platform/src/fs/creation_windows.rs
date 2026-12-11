use super::{
    FileIdentity,
    windows::{identity, mark_removed, open, rename},
};
use std::{
    ffi::OsStr,
    fs::File,
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::Path,
    time::Duration,
};
use windows::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN,
            FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
            NTCREATEFILE_CREATE_DISPOSITION, NTCREATEFILE_CREATE_OPTIONS, NtCreateFile,
        },
    },
    Win32::{
        Foundation::{
            HANDLE, OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, OBJECT_ATTRIBUTE_FLAGS,
            RtlNtStatusToDosError, UNICODE_STRING,
        },
        Storage::FileSystem::{
            DELETE, FILE_ACCESS_RIGHTS, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT,
            FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
            FILE_SHARE_MODE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TRAVERSE,
            FILE_WRITE_ATTRIBUTES, SYNCHRONIZE,
        },
        System::IO::IO_STATUS_BLOCK,
    },
    core::PWSTR,
};

/// A create-new operation's actual handle, retained even if later identity capture fails.
pub struct CreatedEntry {
    file: File,
    directory: bool,
}

impl super::FileReference {
    /// Creates only a new file, relative to this retained ordinary directory object.
    pub fn create_file_child(&self, name: &OsStr) -> io::Result<CreatedEntry> {
        ordinary_directory(&self.file)?;
        create_child(&self.file, name, false, false)
    }

    /// Opens a non-reparse child for metadata/identity without resolving the parent's pathname.
    pub fn open_child(&self, name: &OsStr) -> io::Result<Self> {
        self.reference_child(name, false)
    }

    /// References the final child entry itself, including a link, without following its target.
    pub fn open_child_entry(&self, name: &OsStr) -> io::Result<Self> {
        self.reference_child(name, true)
    }

    fn reference_child(&self, name: &OsStr, reparse_entry: bool) -> io::Result<Self> {
        ordinary_directory(&self.file)?;
        let file = open_child(
            &self.file,
            name,
            FILE_ACCESS_RIGHTS(FILE_READ_ATTRIBUTES.0 | SYNCHRONIZE.0),
            FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0),
            FILE_OPEN,
            NTCREATEFILE_CREATE_OPTIONS(
                FILE_OPEN_FOR_BACKUP_INTENT.0
                    | if reparse_entry {
                        FILE_OPEN_REPARSE_POINT.0
                    } else {
                        0
                    }
                    | FILE_SYNCHRONOUS_IO_NONALERT.0,
            ),
        )?;
        Ok(Self {
            identity: identity(&file)?,
            file,
        })
    }
}

impl CreatedEntry {
    pub fn create_directory(path: &Path) -> io::Result<Self> {
        Self::create(path, true, false)
    }

    pub fn create_file(path: &Path) -> io::Result<Self> {
        Self::create(path, false, false)
    }

    pub(super) fn create_reparse(path: &Path, directory: bool) -> io::Result<Self> {
        Self::create(path, directory, true)
    }

    fn create(path: &Path, directory: bool, reparse: bool) -> io::Result<Self> {
        let (parent, name) = open_parent(path)?;
        create_child(&parent, name, directory, reparse)
    }

    pub fn create_directory_child(&self, name: &OsStr) -> io::Result<Self> {
        self.child(name, true)
    }

    pub fn create_file_child(&self, name: &OsStr) -> io::Result<Self> {
        self.child(name, false)
    }

    fn child(&self, name: &OsStr, directory: bool) -> io::Result<Self> {
        if !self.directory {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "child creation requires a directory handle",
            ));
        }
        create_child(&self.file, name, directory, false)
    }

    pub fn identity(&self) -> io::Result<FileIdentity> {
        identity(&self.file)
    }

    /// Marks only this actual entry for removal; nonempty directories are never traversed.
    pub fn discard(&self) -> io::Result<()> {
        mark_removed(&self.file)
    }

    pub fn file_mut(&mut self) -> &mut File {
        &mut self.file
    }

    /// Publishes this actual entry, never a later occupant of its staging pathname.
    /// Regular-file replacement is unconditional; directories cannot replace existing entries.
    pub fn publish(&self, destination: &Path, replace: bool) -> io::Result<()> {
        if (self.directory && replace)
            || self.file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "publication requires a regular file or a no-replace ordinary directory",
            ));
        }
        rename(&self.file, destination, replace)
    }

    /// Retries only a blocked native rename of this creator's object.
    /// The callback waits/revalidates before each retry; an error stops publication.
    pub fn publish_with_retry(
        &self,
        destination: &Path,
        replace: bool,
        mut before_retry: impl FnMut(Duration) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut retries = 0;
        loop {
            match self.publish(destination, replace) {
                Err(error) if matches!(error.raw_os_error(), Some(5 | 32 | 33)) && retries < 4 => {
                    if retries == 0 {
                        eprintln!(
                            "Publication at {} was blocked; retrying only the created object's rename: {error}",
                            destination.display()
                        );
                    }
                    before_retry(Duration::from_millis(10 << retries))?;
                    retries += 1;
                }
                result => return result,
            }
        }
    }
}

pub(super) fn open_parent(path: &Path) -> io::Result<(File, &OsStr)> {
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "the destination has no filename",
        )
    })?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = open(
        parent,
        FILE_TRAVERSE.0 | FILE_READ_ATTRIBUTES.0,
        FILE_SHARE_MODE(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0),
    )?;
    ordinary_directory(&parent)?;
    Ok((parent, name))
}

fn ordinary_directory(parent: &File) -> io::Result<()> {
    let meta = parent.metadata()?;
    if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the destination parent must be an ordinary directory",
        ));
    }
    Ok(())
}

pub(super) fn child_name(name: &OsStr) -> io::Result<Vec<u16>> {
    let mut name: Vec<_> = name.encode_wide().collect();
    if name.is_empty()
        || name == [b'.' as u16]
        || name == [b'.' as u16, b'.' as u16]
        || name.iter().any(|c| matches!(*c, 0 | 47 | 58 | 92))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a child name must be one nonempty native component without a stream or parent path",
        ));
    }
    name.len()
        .checked_mul(2)
        .and_then(|n| u16::try_from(n).ok())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "the native filename is too large",
            )
        })?;
    // Keep room for a terminator in the caller's counted-name allocation.
    name.push(0);
    Ok(name)
}

fn create_child(
    parent: &File,
    name: &OsStr,
    directory: bool,
    reparse: bool,
) -> io::Result<CreatedEntry> {
    let access = if directory && !reparse {
        FILE_TRAVERSE.0 | FILE_READ_ATTRIBUTES.0 | FILE_WRITE_ATTRIBUTES.0 | SYNCHRONIZE.0
    } else {
        FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0
    };
    let options = if directory {
        FILE_DIRECTORY_FILE.0 | FILE_OPEN_FOR_BACKUP_INTENT.0
    } else {
        FILE_NON_DIRECTORY_FILE.0
    };
    let file = open_child(
        parent,
        name,
        FILE_ACCESS_RIGHTS(access | DELETE.0),
        FILE_SHARE_MODE(
            FILE_SHARE_READ.0
                | FILE_SHARE_DELETE.0
                | if directory && !reparse {
                    FILE_SHARE_WRITE.0
                } else {
                    0
                },
        ),
        FILE_CREATE,
        NTCREATEFILE_CREATE_OPTIONS(options | FILE_SYNCHRONOUS_IO_NONALERT.0),
    )?;
    Ok(CreatedEntry { file, directory })
}

pub(super) fn open_child(
    parent: &File,
    name: &OsStr,
    access: FILE_ACCESS_RIGHTS,
    share: FILE_SHARE_MODE,
    disposition: NTCREATEFILE_CREATE_DISPOSITION,
    options: NTCREATEFILE_CREATE_OPTIONS,
) -> io::Result<File> {
    let mut name = child_name(name)?;
    let bytes = ((name.len() - 1) * 2) as u16;
    let name = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: PWSTR(name.as_mut_ptr()),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: HANDLE(parent.as_raw_handle()),
        ObjectName: &name,
        Attributes: OBJECT_ATTRIBUTE_FLAGS(OBJ_CASE_INSENSITIVE.0 | OBJ_DONT_REPARSE.0),
        ..OBJECT_ATTRIBUTES::default()
    };
    let mut opened = HANDLE::default();
    let mut status_block = IO_STATUS_BLOCK::default();
    // SAFETY: the live directory and counted single component remain valid through synchronous
    // completion. Creation is no-replace; existing metadata opens never follow reparse points.
    let status = unsafe {
        NtCreateFile(
            &mut opened,
            access,
            &attributes,
            &mut status_block,
            None,
            FILE_ATTRIBUTE_NORMAL,
            share,
            disposition,
            options,
            None,
            0,
        )
    };
    if status.0 < 0 {
        // SAFETY: this conversion accepts every NTSTATUS value and owns no resources.
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ));
    }
    // SAFETY: successful synchronous opening returns one owned handle, closed by File.
    Ok(unsafe { File::from_raw_handle(opened.0) })
}

#[cfg(test)]
mod tests {
    use super::super::FileReference;
    use super::*;
    use std::{
        ffi::OsString,
        io::Write,
        os::windows::ffi::OsStringExt,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "lucis-created-{}-{stamp}-{}",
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
                    "Owned creation fixture cleanup failed at {}: {error}",
                    self.0.display()
                );
            }
        }
    }

    #[test]
    fn retained_directory_child_io_never_uses_its_replacement_path() {
        let temp = Temp::new();
        let path = temp.0.join("root");
        let moved = temp.0.join("moved");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("proof"), b"original").unwrap();
        let reference = super::super::FileReference::open(&path).unwrap();
        std::fs::rename(&path, &moved).unwrap();
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("proof"), b"foreign").unwrap();
        let original = reference.open_child(OsStr::new("proof")).unwrap();
        assert_eq!(
            original.identity(),
            super::super::FileReference::open(&moved.join("proof"))
                .unwrap()
                .identity()
        );
        let native = OsString::from_wide(&[0xd800, b'.'.into(), b' '.into()]);
        let mut created = reference.create_file_child(&native).unwrap();
        let observed = reference.open_child(&native).unwrap();
        assert_eq!(observed.identity(), created.identity().unwrap());
        created.file_mut().write_all(b"owned native child").unwrap();
        assert_eq!(
            std::fs::read(super::super::os_path(&moved.join(&native))).unwrap(),
            b"owned native child"
        );
        assert_eq!(std::fs::read(path.join("proof")).unwrap(), b"foreign");
        assert!(
            !super::super::os_path(&path.join(&native))
                .try_exists()
                .unwrap()
        );
        drop(observed);
        created.discard().unwrap();
    }

    #[test]
    fn retained_child_references_identify_junction_entries_without_following_them() {
        let temp = Temp::new();
        let target = temp.0.join("target");
        let root = temp.0.join("root");
        std::fs::create_dir(&target).unwrap();
        std::fs::create_dir(&root).unwrap();
        std::fs::write(target.join("proof"), b"target data").unwrap();
        let link = root.join("junction");
        let expected = super::super::links::create_junction(&target, &link).unwrap();
        let parent = FileReference::open(&root).unwrap();
        assert!(parent.open_child(OsStr::new("junction")).is_err());
        let observed = parent.open_child_entry(OsStr::new("junction")).unwrap();
        assert_eq!(observed.identity(), expected);
        assert_ne!(
            observed.identity(),
            FileReference::open(&target).unwrap().identity()
        );
        assert!(observed.metadata().unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read(target.join("proof")).unwrap(), b"target data");
    }

    #[test]
    fn relative_creation_stays_in_the_created_directory_after_path_replacement() {
        let temp = Temp::new();
        let path = temp.0.join("root");
        let moved = temp.0.join("moved");
        let directory = CreatedEntry::create_directory(&path).unwrap();
        let expected = directory.identity().unwrap();
        std::fs::rename(&path, &moved).unwrap();
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("item"), b"foreign").unwrap();
        assert_eq!(
            super::super::FileReference::open(&moved)
                .unwrap()
                .identity(),
            expected
        );
        let mut entry = directory.create_file_child(OsStr::new("item")).unwrap();
        entry.file_mut().write_all(b"owned").unwrap();
        assert_eq!(std::fs::read(moved.join("item")).unwrap(), b"owned");
        assert_eq!(std::fs::read(path.join("item")).unwrap(), b"foreign");
        entry.discard().unwrap();
        drop(entry);
        directory.discard().unwrap();
        drop(directory);
        assert!(!moved.exists());
        assert_eq!(std::fs::read(path.join("item")).unwrap(), b"foreign");
    }

    #[test]
    fn directory_publication_retry_retains_the_creator_after_staging_path_replacement() {
        let temp = Temp::new();
        let stage = temp.0.join("stage");
        let moved = temp.0.join("moved");
        let destination = temp.0.join("published");
        let directory = CreatedEntry::create_directory(&stage).unwrap();
        let expected = directory.identity().unwrap();
        let mut child = directory.create_file_child(OsStr::new("item")).unwrap();
        child.file_mut().write_all(b"owned output").unwrap();
        drop(child);
        let mut reader = Some(FileReference::open_snapshot(&stage.join("item")).unwrap());
        assert!(directory.publish(&destination, false).is_err());
        let mut retries = 0;
        directory
            .publish_with_retry(&destination, false, |_| {
                retries += 1;
                if retries == 1 {
                    drop(reader.take());
                    std::fs::rename(&stage, &moved)?;
                    std::fs::create_dir(&stage)?;
                    std::fs::write(stage.join("proof"), b"foreign staging")?;
                }
                Ok(())
            })
            .unwrap();
        assert!(retries > 0);
        assert_eq!(
            FileReference::open(&destination).unwrap().identity(),
            expected
        );
        assert_eq!(
            std::fs::read(destination.join("item")).unwrap(),
            b"owned output"
        );
        assert_eq!(
            std::fs::read(stage.join("proof")).unwrap(),
            b"foreign staging"
        );
        assert!(!moved.exists());
    }

    #[test]
    fn directory_publication_retry_preserves_racing_destinations_and_explicit_abort() {
        for abort in [false, true] {
            let temp = Temp::new();
            let stage = temp.0.join("stage");
            let destination = temp.0.join("published");
            let directory = CreatedEntry::create_directory(&stage).unwrap();
            let mut child = directory.create_file_child(OsStr::new("item")).unwrap();
            child.file_mut().write_all(b"owned output").unwrap();
            drop(child);
            let mut reader = Some(FileReference::open_snapshot(&stage.join("item")).unwrap());
            let mut retries = 0;
            let error = directory
                .publish_with_retry(&destination, false, |_| {
                    retries += 1;
                    if retries == 1 {
                        drop(reader.take());
                        std::fs::create_dir(&destination)?;
                        std::fs::write(destination.join("proof"), b"foreign destination")?;
                    }
                    if abort {
                        Err(io::Error::other("owned explicit publication abort"))
                    } else {
                        Ok(())
                    }
                })
                .unwrap_err();
            assert!(retries > 0);
            if abort {
                assert!(
                    error
                        .to_string()
                        .contains("owned explicit publication abort")
                );
            } else {
                assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            }
            assert_eq!(std::fs::read(stage.join("item")).unwrap(), b"owned output");
            assert_eq!(
                std::fs::read(destination.join("proof")).unwrap(),
                b"foreign destination"
            );
        }
    }

    #[test]
    fn creation_rejects_collisions_escapes_streams_and_nulls_without_mutation() {
        let temp = Temp::new();
        let path = temp.0.join("root");
        let directory = CreatedEntry::create_directory(&path).unwrap();
        let mut entry = directory.create_file_child(OsStr::new("item")).unwrap();
        entry.file_mut().write_all(b"existing").unwrap();
        drop(entry);
        assert_eq!(
            directory
                .create_file_child(OsStr::new("item"))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            CreatedEntry::create_directory(&path).err().unwrap().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            directory
                .create_file_child(OsStr::new("ITEM"))
                .err()
                .unwrap()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        for invalid in [
            "",
            ".",
            "..",
            r"..\outside",
            r"a\b",
            "a/b",
            "item:stream",
            "null\0alias",
        ] {
            assert_eq!(
                directory
                    .create_file_child(OsStr::new(invalid))
                    .err()
                    .unwrap()
                    .kind(),
                io::ErrorKind::InvalidInput
            );
        }
        assert_eq!(std::fs::read(path.join("item")).unwrap(), b"existing");
        assert_eq!(std::fs::read_dir(&path).unwrap().count(), 1);
        assert_eq!(std::fs::read_dir(&temp.0).unwrap().count(), 1);
        assert_eq!(
            directory.discard().unwrap_err().kind(),
            io::ErrorKind::DirectoryNotEmpty
        );
    }

    #[test]
    fn file_cleanup_and_nested_creation_do_not_adopt_replacement_paths() {
        let temp = Temp::new();
        let path = temp.0.join("archive");
        let moved = temp.0.join("moved-archive");
        let mut file = CreatedEntry::create_file(&path).unwrap();
        file.file_mut().write_all(b"owned archive").unwrap();
        std::fs::rename(&path, &moved).unwrap();
        std::fs::write(&path, b"foreign archive").unwrap();
        assert_eq!(
            CreatedEntry::create_file(&path).err().unwrap().kind(),
            io::ErrorKind::AlreadyExists
        );
        file.discard().unwrap();
        drop(file);
        assert!(!moved.exists());
        assert_eq!(std::fs::read(&path).unwrap(), b"foreign archive");

        let root = CreatedEntry::create_directory(&temp.0.join("root")).unwrap();
        let nested = root.create_directory_child(OsStr::new("inner")).unwrap();
        std::fs::rename(temp.0.join("root").join("inner"), temp.0.join("old-inner")).unwrap();
        std::fs::create_dir(temp.0.join("root").join("inner")).unwrap();
        let mut child = nested.create_file_child(OsStr::new("item")).unwrap();
        child.file_mut().write_all(b"nested owned").unwrap();
        assert_eq!(
            std::fs::read(temp.0.join("old-inner").join("item")).unwrap(),
            b"nested owned"
        );
        assert!(!temp.0.join("root").join("inner").join("item").exists());
        child.discard().unwrap();
        drop(child);
        nested.discard().unwrap();
        drop(nested);
        assert!(!temp.0.join("old-inner").exists());
        assert!(temp.0.join("root").join("inner").is_dir());
    }

    #[test]
    fn creator_handles_preserve_native_names_and_guard_nonempty_directories() {
        let temp = Temp::new();
        let raw = OsString::from_wide(&[0xd800, b'x' as u16, b'.' as u16, b' ' as u16]);
        let path = temp.0.join(&raw);
        let directory = CreatedEntry::create_directory(&path).unwrap();
        let mut entry = directory.create_file_child(&raw).unwrap();
        let expected = entry.identity().unwrap();
        entry.file_mut().write_all(b"raw bytes").unwrap();
        let alias = temp.0.join(raw.to_string_lossy().as_ref());
        std::fs::create_dir(lucis_rover_core::path::os_path(&alias)).unwrap();
        assert_eq!(
            super::super::FileReference::open(&path.join(&raw))
                .unwrap()
                .identity(),
            expected
        );
        assert_eq!(
            directory.discard().unwrap_err().kind(),
            io::ErrorKind::DirectoryNotEmpty
        );
        entry.discard().unwrap();
        drop(entry);
        directory.discard().unwrap();
        drop(directory);
        assert!(std::fs::symlink_metadata(lucis_rover_core::path::os_path(&path)).is_err());
        assert!(
            std::fs::symlink_metadata(lucis_rover_core::path::os_path(&alias))
                .unwrap()
                .is_dir()
        );
    }

    #[test]
    fn publication_uses_the_created_object_after_its_staging_name_is_replaced() {
        let temp = Temp::new();
        let stage = temp.0.join("stage");
        let moved = temp.0.join("moved");
        let destination = temp.0.join("config.json");
        let mut entry = CreatedEntry::create_file(&stage).unwrap();
        let expected = entry.identity().unwrap();
        entry.file_mut().write_all(b"owned configuration").unwrap();
        entry.file_mut().sync_all().unwrap();
        std::fs::rename(&stage, &moved).unwrap();
        std::fs::write(&stage, b"foreign staging occupant").unwrap();

        entry.publish(&destination, false).unwrap();
        assert_eq!(
            super::super::FileReference::open(&destination)
                .unwrap()
                .identity(),
            expected
        );
        assert_eq!(std::fs::read(&destination).unwrap(), b"owned configuration");
        assert_eq!(std::fs::read(&stage).unwrap(), b"foreign staging occupant");
        assert!(!moved.exists());
        entry.discard().unwrap();
        drop(entry);
        assert!(!destination.exists());
        assert_eq!(std::fs::read(&stage).unwrap(), b"foreign staging occupant");
    }

    #[test]
    fn publication_requires_explicit_replacement_and_preserves_a_locked_destination() {
        let temp = Temp::new();
        let stage = temp.0.join("stage");
        let destination = temp.0.join("config.json");
        std::fs::write(&destination, b"old configuration").unwrap();
        let mut entry = CreatedEntry::create_file(&stage).unwrap();
        entry.file_mut().write_all(b"new configuration").unwrap();
        assert!(entry.publish(&destination, false).is_err());
        assert_eq!(std::fs::read(&destination).unwrap(), b"old configuration");
        assert_eq!(std::fs::read(&stage).unwrap(), b"new configuration");
        {
            let _reader = super::super::open_snapshot(&destination).unwrap();
            assert!(entry.publish(&destination, true).is_err());
            assert_eq!(std::fs::read(&destination).unwrap(), b"old configuration");
            assert_eq!(std::fs::read(&stage).unwrap(), b"new configuration");
        }
        entry.publish(&destination, true).unwrap();
        assert_eq!(std::fs::read(&destination).unwrap(), b"new configuration");
        assert!(!stage.exists());
    }

    #[test]
    fn directory_publication_keeps_the_creator_object_after_staging_replacement() {
        let temp = Temp::new();
        let stage = temp.0.join("stage");
        let moved = temp.0.join("moved");
        let destination = temp.0.join("version");
        let directory = CreatedEntry::create_directory(&stage).unwrap();
        let expected = directory.identity().unwrap();
        let mut child = directory.create_file_child(OsStr::new("payload")).unwrap();
        let child_identity = child.identity().unwrap();
        child.file_mut().write_all(b"owned payload").unwrap();
        child.file_mut().sync_all().unwrap();
        drop(child);
        std::fs::rename(&stage, &moved).unwrap();
        std::fs::create_dir(&stage).unwrap();
        std::fs::write(stage.join("payload"), b"foreign payload").unwrap();

        directory.publish(&destination, false).unwrap();
        assert_eq!(
            super::super::FileReference::open(&destination)
                .unwrap()
                .identity(),
            expected
        );
        assert_eq!(
            super::super::FileReference::open(&destination.join("payload"))
                .unwrap()
                .identity(),
            child_identity
        );
        assert_eq!(
            std::fs::read(destination.join("payload")).unwrap(),
            b"owned payload"
        );
        assert_eq!(
            std::fs::read(stage.join("payload")).unwrap(),
            b"foreign payload"
        );
        assert!(!moved.exists());
        assert_eq!(
            directory.discard().unwrap_err().kind(),
            io::ErrorKind::DirectoryNotEmpty
        );
        let mut later = directory.create_file_child(OsStr::new("later")).unwrap();
        later.file_mut().write_all(b"after publication").unwrap();
        assert_eq!(
            std::fs::read(destination.join("later")).unwrap(),
            b"after publication"
        );
        later.discard().unwrap();
        drop(later);
        std::fs::remove_file(destination.join("payload")).unwrap();
        directory.discard().unwrap();
        drop(directory);
        assert!(!destination.exists());
        assert_eq!(
            std::fs::read(stage.join("payload")).unwrap(),
            b"foreign payload"
        );
    }

    #[test]
    fn directory_publication_rejects_replacement_and_retains_native_names() {
        let temp = Temp::new();
        let stage = temp.0.join("stage");
        let directory = CreatedEntry::create_directory(&stage).unwrap();
        let collision = temp.0.join("occupied");
        std::fs::create_dir(&collision).unwrap();
        std::fs::write(collision.join("foreign"), b"existing directory").unwrap();
        assert!(directory.publish(&collision, false).is_err());
        let file = temp.0.join("file");
        std::fs::write(&file, b"existing file").unwrap();
        assert!(directory.publish(&file, false).is_err());
        assert!(stage.is_dir());
        assert_eq!(
            std::fs::read(collision.join("foreign")).unwrap(),
            b"existing directory"
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"existing file");
        assert_eq!(
            directory
                .publish(&temp.0.join("version\0ignored"), false)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );

        let raw = OsString::from_wide(&[0xd800, b'v' as u16, b'.' as u16, b' ' as u16]);
        let destination = temp.0.join(&raw);
        let alias = temp.0.join(raw.to_string_lossy().as_ref());
        let alias = lucis_rover_core::path::os_path(&alias);
        std::fs::create_dir(&alias).unwrap();
        std::fs::write(alias.join("foreign"), b"display alias").unwrap();
        let expected = directory.identity().unwrap();
        directory.publish(&destination, false).unwrap();
        assert_eq!(
            super::super::FileReference::open(&destination)
                .unwrap()
                .identity(),
            expected
        );
        assert_eq!(
            std::fs::read(alias.join("foreign")).unwrap(),
            b"display alias"
        );
        assert_eq!(
            directory
                .publish(&temp.0.join("not-created"), true)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(!temp.0.join("not-created").exists());
        directory.discard().unwrap();
        drop(directory);
        assert!(std::fs::symlink_metadata(lucis_rover_core::path::os_path(&destination)).is_err());
        assert_eq!(
            std::fs::read(alias.join("foreign")).unwrap(),
            b"display alias"
        );
    }

    #[test]
    fn publication_retains_native_names_and_rejects_null_or_directory_outputs() {
        let temp = Temp::new();
        let raw = OsString::from_wide(&[0xd800, b'x' as u16, b'.' as u16, b' ' as u16]);
        let destination = temp.0.join(&raw);
        let alias = temp.0.join(raw.to_string_lossy().as_ref());
        let alias = lucis_rover_core::path::os_path(&alias);
        std::fs::write(&alias, b"foreign display alias").unwrap();
        let mut entry = CreatedEntry::create_file(&temp.0.join("stage")).unwrap();
        entry.file_mut().write_all(b"native configuration").unwrap();
        entry.publish(&destination, false).unwrap();
        assert_eq!(
            std::fs::read(lucis_rover_core::path::os_path(&destination)).unwrap(),
            b"native configuration"
        );
        assert_eq!(std::fs::read(&alias).unwrap(), b"foreign display alias");
        assert_eq!(
            entry
                .publish(&temp.0.join("config\0ignored"), true)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(
            std::fs::read(lucis_rover_core::path::os_path(&destination)).unwrap(),
            b"native configuration"
        );
        let directory = CreatedEntry::create_directory(&temp.0.join("directory")).unwrap();
        assert_eq!(
            directory
                .publish(&temp.0.join("not-created"), true)
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(!temp.0.join("not-created").exists());
    }
}
