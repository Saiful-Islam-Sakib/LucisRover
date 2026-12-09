use crate::osfs;
use crate::step::{LinkKind, OwnedFile, Ticket};
use lucis_rover_core::tasks::CancelToken;
pub use lucis_rover_platform::fs::CreationError;
pub use lucis_rover_platform::fs::copy::{CopyError, CopyReceipt, CopyResult};
use lucis_rover_platform::fs::{FileIdentity, FileReference};
use std::{
    fs, io,
    io::{Read, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Component, Path, PathBuf},
};

#[derive(Debug)]
pub struct TrashReceipt {
    /// The caller's path, retained even when the native operation expands an alias.
    pub requested: PathBuf,
    pub ticket: Ticket,
    /// False for a recycled descendant or an incompletely recycled requested item.
    pub complete: bool,
}

#[derive(Debug)]
pub struct TrashError {
    pub receipts: Vec<TrashReceipt>,
    /// Requested/native aliases whose changes cannot safely be retried or projected as full deletion.
    pub uncertain: Vec<PathBuf>,
    pub path: PathBuf,
    pub error: io::Error,
}

impl TrashError {
    pub fn new(path: PathBuf, error: io::Error) -> Self {
        Self {
            receipts: Vec::new(),
            uncertain: Vec::new(),
            path,
            error,
        }
    }
}

impl std::fmt::Display for TrashError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.error)
    }
}

impl std::error::Error for TrashError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

pub type TrashResult = Result<Vec<TrashReceipt>, TrashError>;

#[derive(Debug, Default)]
pub struct RestoreReceipt {
    /// Actual restored object identity, captured by the producer rather than a later path lookup.
    pub destination: Option<lucis_rover_platform::fs::FileIdentity>,
    /// Data was restored, but removal of its old Bin metadata failed.
    pub cleanup_error: Option<io::Error>,
}

/// OS services the planner and executor need. Defaults are portable fallbacks or explicit errors;
/// the app supplies a Windows implementation (CopyFileEx, Recycle Bin, Restart Manager).
pub trait Platform {
    /// Creates only a new directory and returns its producer-bound object identity.
    fn create_directory_owned(&self, path: &Path) -> Result<FileIdentity, CreationError> {
        #[cfg(windows)]
        {
            let created = lucis_rover_platform::fs::CreatedEntry::create_directory(path).map_err(
                |error| CreationError {
                    error,
                    uncertain: false,
                },
            )?;
            created.identity().map_err(|error| match created.discard() {
                Ok(()) => CreationError {
                    error,
                    uncertain: false,
                },
                Err(cleanup) => CreationError {
                    error: io::Error::other(format!(
                        "{error}; the new folder could not be identified or cleaned up: {cleanup}"
                    )),
                    uncertain: true,
                },
            })
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            Err(CreationError {
                error: io::Error::new(
                    io::ErrorKind::Unsupported,
                    "producer-owned directory creation isn't supported by this adapter",
                ),
                uncertain: false,
            })
        }
    }

    /// Identifies the volume holding `path`. Equal ids mean a rename can move between them.
    fn volume_id(&self, path: &Path) -> Option<String> {
        match path.components().next()? {
            Component::Prefix(p) => Some(p.as_os_str().to_string_lossy().to_lowercase()),
            _ => None,
        }
    }

    fn free_space(&self, _path: &Path) -> Option<u64> {
        None
    }

    /// Copies one file with its timestamps and attributes. `progress(copied)` returns false to cancel;
    /// a cancelled copy removes the partial file and fails with `ErrorKind::Interrupted`.
    fn copy_file(
        &self,
        src: &Path,
        dst: &Path,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> io::Result<u64> {
        copy_file_chunked(src, dst, progress)
    }

    /// Identifies the actual copied objects and retains partial output on failure.
    /// The executor owns verification and cleanup; it must not infer ownership from a pathname.
    fn copy_file_owned(
        &self,
        src: &Path,
        dst: &Path,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> CopyResult {
        copy_file_chunked_owned(src, dst, progress)
    }

    /// Atomically moves without replacing another item. Cross-volume failure leaves the source
    /// intact; the executor handles copy/delete separately. Same-item case-only renames may succeed.
    fn move_no_replace(&self, _src: &Path, _dst: &Path) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "atomic no-replace moves aren't supported by this platform",
        ))
    }

    fn move_owned_no_replace(&self, source: &OwnedFile, destination: &Path) -> io::Result<()> {
        let reference = FileReference::open(&source.path)?;
        if reference.identity() != source.identity {
            return Err(io::Error::other(
                "the confirmed source was replaced; it was not moved",
            ));
        }
        reference.move_at_no_replace(&source.path, destination)
    }

    /// Whether items at `path` can go to a Recycle Bin (false on drives without one).
    fn can_trash(&self, _path: &Path) -> bool {
        false
    }

    /// Returns actual receipts, including earlier effects on error/cancellation. Success requires
    /// confirmation for every request; a missing source alone is not proof of recycling.
    fn trash(&self, paths: &[PathBuf], _cancel: &CancelToken) -> TrashResult {
        Err(TrashError::new(
            paths.first().cloned().unwrap_or_default(),
            io::Error::new(io::ErrorKind::Unsupported, "this drive has no Recycle Bin"),
        ))
    }

    /// Recycles expected objects with identity checked by the mutation itself.
    /// A path-based check followed by ordinary `trash` does not satisfy this contract.
    fn trash_owned(&self, files: &[OwnedFile], _cancel: &CancelToken) -> TrashResult {
        Err(TrashError::new(
            files.first().map(|f| f.path.clone()).unwrap_or_default(),
            io::Error::new(
                io::ErrorKind::Unsupported,
                "identity-checked recycling isn't supported by this platform",
            ),
        ))
    }

    /// Restores one recycled item to `dst` without replacing an existing destination.
    /// Success confirms restored data; cleanup diagnostics must not retry that restoration.
    fn restore(&self, _ticket: &Ticket, _dst: &Path) -> io::Result<RestoreReceipt> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "restoring from the Recycle Bin isn't supported here",
        ))
    }

    /// Programs that have `path` open, e.g. "WINWORD.EXE (Microsoft Word, PID 4242)".
    fn lock_holders(&self, _path: &Path) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    /// Creates a link at `link` to `target`. Junctions need the Windows implementation.
    fn create_link(&self, kind: LinkKind, target: &Path, link: &Path) -> io::Result<()> {
        make_link(kind, target, link)
    }

    /// Returns the created object's identity without adopting a later pathname occupant.
    fn create_link_owned(
        &self,
        kind: LinkKind,
        target: &Path,
        link: &Path,
    ) -> Result<FileIdentity, CreationError> {
        match kind {
            LinkKind::Hard => lucis_rover_platform::fs::links::create_hard_link(target, link),
            LinkKind::Junction => lucis_rover_platform::fs::links::create_junction(target, link),
            LinkKind::Symbolic => Err(CreationError {
                error: io::Error::new(
                    io::ErrorKind::Unsupported,
                    "producer-owned symbolic link creation isn't supported by this adapter",
                ),
                uncertain: false,
            }),
        }
    }

    fn copy_junction_owned(&self, source: &Path, destination: &Path) -> CopyResult {
        lucis_rover_platform::fs::links::copy_junction(source, destination)
    }

    fn unlink_owned(
        &self,
        link: &OwnedFile,
    ) -> io::Result<lucis_rover_platform::fs::links::LinkSnapshot> {
        lucis_rover_platform::fs::links::remove_link(&link.path, link.identity)
    }

    fn restore_link_owned(
        &self,
        link: &Path,
        snapshot: &lucis_rover_platform::fs::links::LinkSnapshot,
    ) -> Result<FileIdentity, CreationError> {
        lucis_rover_platform::fs::links::restore_link(link, snapshot)
    }

    /// Whether `path` is a symbolic link or junction (hard links look like ordinary files).
    fn link_kind(&self, path: &Path) -> Option<LinkKind> {
        #[cfg(windows)]
        {
            lucis_rover_platform::fs::links::link_kind(path).ok()
        }
        #[cfg(not(windows))]
        {
            osfs::symlink_metadata(path)
                .ok()
                .filter(|m| m.file_type().is_symlink())
                .map(|_| LinkKind::Symbolic)
        }
    }
}

/// Portable link creation: symbolic and hard links.
pub fn make_link(kind: LinkKind, target: &Path, link: &Path) -> io::Result<()> {
    let (t, l) = (osfs::os_path(target), osfs::os_path(link));
    match kind {
        LinkKind::Hard => fs::hard_link(t, l),
        #[cfg(windows)]
        LinkKind::Symbolic => {
            let r = if osfs::metadata(target).is_ok_and(|m| m.is_dir()) {
                std::os::windows::fs::symlink_dir(target, l)
            } else {
                std::os::windows::fs::symlink_file(target, l)
            };
            r.map_err(|e| {
                if e.raw_os_error() == Some(1314) {
                    io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "creating symbolic links needs Developer Mode or administrator rights (a junction or hard link doesn't)",
                    )
                } else {
                    e
                }
            })
        }
        #[cfg(not(windows))]
        LinkKind::Symbolic => std::os::unix::fs::symlink(target, l),
        LinkKind::Junction => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "junctions can only be made on Windows",
        )),
    }
}

/// Portable platform used by tests and as a fallback.
pub struct StdPlatform;

impl Platform for StdPlatform {}

const CHUNK: usize = 1 << 20;

pub fn copy_file_chunked(
    src: &Path,
    dst: &Path,
    progress: &mut dyn FnMut(u64) -> bool,
) -> io::Result<u64> {
    lucis_rover_platform::fs::copy::copied_bytes(copy_file_chunked_owned(src, dst, progress))
}

pub fn copy_file_chunked_owned(
    src: &Path,
    dst: &Path,
    progress: &mut dyn FnMut(u64) -> bool,
) -> CopyResult {
    let mut input = osfs::open_snapshot(src).map_err(CopyError::before_copy)?;
    let meta = input.metadata().map_err(CopyError::before_copy)?;
    let source = FileReference::from_file_guarded_read(&input).map_err(CopyError::before_copy)?;
    let mut output = osfs::create_new_guarded(dst).map_err(CopyError::before_copy)?;
    let destination = match FileReference::from_file(&output) {
        Ok(destination) => destination,
        Err(error) => {
            return Err(CopyError {
                error,
                destination: None,
                uncertain: true,
            });
        }
    };
    let mut buf = vec![0u8; CHUNK];
    let mut copied = 0u64;
    let result = (|| {
        loop {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            output.write_all(&buf[..n])?;
            copied += n as u64;
            let continuing =
                catch_unwind(AssertUnwindSafe(|| progress(copied))).map_err(|payload| {
                    io::Error::other(format!(
                        "Copy progress callback panicked: {}",
                        lucis_rover_core::tasks::panic_message(payload)
                    ))
                })?;
            if !continuing {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
            }
        }
        output.set_modified(meta.modified()?)?;
        output.set_permissions(meta.permissions())?;
        Ok(copied)
    })();
    drop(output);
    drop(input);
    match result {
        Ok(bytes) => Ok(CopyReceipt {
            bytes,
            source,
            destination,
        }),
        Err(error) => Err(CopyError {
            error,
            destination: Some(destination),
            uncertain: false,
        }),
    }
}

/// Deletes a file, link or whole folder tree permanently, clearing read-only flags as needed.
pub fn remove_all(path: &Path) -> io::Result<()> {
    let meta = osfs::symlink_metadata(path)?;
    if is_dir_link(&meta) {
        return osfs::remove_dir(path);
    }
    if meta.is_dir() {
        for entry in osfs::read_dir(path)? {
            remove_all(&entry?.path())?;
        }
        retry_writable(path, osfs::remove_dir)
    } else {
        retry_writable(path, osfs::remove_file)
    }
}

fn retry_writable(path: &Path, f: fn(&Path) -> io::Result<()>) -> io::Result<()> {
    match f(path) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let mut perms = osfs::symlink_metadata(path)?.permissions();
            if !perms.readonly() {
                return Err(e);
            }
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            osfs::set_permissions(path, perms)?;
            f(path)
        }
        r => r,
    }
}

/// True for directory symlinks and junctions (removed with `remove_dir`, never recursed into).
pub fn is_dir_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        meta.file_type().is_symlink_dir()
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

/// Recreates the link at `src` (not its target) at `dst`.
pub fn copy_link(src: &Path, dst: &Path) -> io::Result<()> {
    let target = osfs::read_link(src)?;
    #[cfg(windows)]
    {
        if is_dir_link(&osfs::symlink_metadata(src)?) {
            std::os::windows::fs::symlink_dir(target, dst)
        } else {
            std::os::windows::fs::symlink_file(target, dst)
        }
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(target, dst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn portable_copy_does_not_truncate_an_existing_destination() {
        let temp = TempDir::new("portable-copy-collision");
        let source = temp.path().join("source");
        let destination = temp.path().join("destination");
        osfs::write(&source, b"incoming source").unwrap();
        osfs::write(&destination, b"existing destination").unwrap();
        let result = copy_file_chunked(&source, &destination, &mut |_| true);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(osfs::read(&source).unwrap(), b"incoming source");
        assert_eq!(osfs::read(&destination).unwrap(), b"existing destination");
    }

    #[test]
    fn portable_self_copy_keeps_the_native_source_contents() {
        let temp = TempDir::new("portable-self-copy");
        let source = temp.path().join("source.");
        osfs::write(&source, b"selected source").unwrap();
        let result = copy_file_chunked(&source, &osfs::os_path(&source), &mut |_| true);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(osfs::read(&source).unwrap(), b"selected source");
    }

    #[cfg(windows)]
    #[test]
    fn cancelled_portable_copy_never_removes_a_foreign_destination_replacement() {
        let temp = TempDir::new("portable-copy-cancel-replacement");
        let source = temp.path().join("source");
        let destination = temp.path().join("destination");
        let moved_copy = temp.path().join("moved-copy");
        osfs::write(&source, vec![7; CHUNK]).unwrap();
        let mut moved = false;
        let result = copy_file_chunked(&source, &destination, &mut |_| {
            match osfs::rename(&destination, &moved_copy) {
                Ok(()) => {
                    moved = true;
                    osfs::write(&destination, b"foreign replacement").unwrap();
                }
                Err(error) => assert_eq!(error.raw_os_error(), Some(32)),
            }
            false
        });
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(osfs::read(&source).unwrap(), vec![7; CHUNK]);
        if moved {
            assert_eq!(osfs::read(&destination).unwrap(), b"foreign replacement");
        } else {
            assert!(!osfs::exists(&destination));
        }
    }
}
