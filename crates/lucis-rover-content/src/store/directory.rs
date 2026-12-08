use std::{io, path::Path, sync::Arc, thread, time::Duration};
use tantivy::directory::{
    Directory, DirectoryLock, FileHandle, Lock, MmapDirectory, WatchCallback, WatchHandle,
    WritePtr,
    error::{DeleteError, LockError, OpenReadError, OpenWriteError},
};

#[derive(Clone, Debug)]
pub(super) struct CacheDirectory(MmapDirectory);

impl CacheDirectory {
    pub(super) fn open(path: &Path) -> tantivy::Result<Self> {
        Ok(Self(MmapDirectory::open(path)?))
    }
}

impl Directory for CacheDirectory {
    fn get_file_handle(&self, path: &Path) -> Result<Arc<dyn FileHandle>, OpenReadError> {
        self.0.get_file_handle(path)
    }

    fn delete(&self, path: &Path) -> Result<(), DeleteError> {
        self.0.delete(path)
    }

    fn exists(&self, path: &Path) -> Result<bool, OpenReadError> {
        self.0.exists(path)
    }

    fn open_write(&self, path: &Path) -> Result<WritePtr, OpenWriteError> {
        self.0.open_write(path)
    }

    fn atomic_read(&self, path: &Path) -> Result<Vec<u8>, OpenReadError> {
        self.0.atomic_read(path)
    }

    fn atomic_write(&self, path: &Path, data: &[u8]) -> io::Result<()> {
        atomic_write_with(&self.0, path, data, thread::sleep)
    }

    fn sync_directory(&self) -> io::Result<()> {
        self.0.sync_directory()
    }

    fn acquire_lock(&self, lock: &Lock) -> Result<DirectoryLock, LockError> {
        self.0.acquire_lock(lock)
    }

    fn watch(&self, callback: WatchCallback) -> tantivy::Result<WatchHandle> {
        self.0.watch(callback)
    }
}

fn atomic_write_with(
    directory: &MmapDirectory,
    path: &Path,
    data: &[u8],
    mut wait: impl FnMut(Duration),
) -> io::Result<()> {
    let mut retries = 0;
    loop {
        match directory.atomic_write(path, data) {
            Ok(()) => return Ok(()),
            Err(error)
                if cfg!(windows)
                    && matches!(error.raw_os_error(), Some(5 | 32 | 33))
                    && retries < 4 =>
            {
                if retries == 0 {
                    eprintln!(
                        "Content cache metadata replacement for {} was blocked; retrying: {error}",
                        path.display()
                    );
                }
                // Retry only atomic metadata replacement, never document insertion or commit.
                wait(Duration::from_millis(10 << retries));
                retries += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::{
        fs::{self, OpenOptions},
        os::windows::fs::OpenOptionsExt,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::SystemTime,
    };

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "lucis-content-metadata-{}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!("Owned metadata fixture cleanup failed: {error}");
            }
        }
    }

    #[test]
    fn atomic_metadata_replacement_recovers_after_a_real_native_delete_sharing_denial() {
        let fixture = Fixture::new();
        let directory = CacheDirectory::open(&fixture.0).unwrap();
        let path = Path::new("meta.json");
        directory.atomic_write(path, b"old metadata").unwrap();
        let mut lease = Some(
            OpenOptions::new()
                .read(true)
                .share_mode(1 | 2)
                .open(fixture.0.join(path))
                .unwrap(),
        );
        let error = directory.0.atomic_write(path, b"new metadata").unwrap_err();
        assert!(matches!(error.raw_os_error(), Some(5 | 32)));
        let mut retries = 0;
        atomic_write_with(&directory.0, path, b"new metadata", |_| {
            retries += 1;
            drop(lease.take());
        })
        .unwrap();
        assert_eq!(retries, 1);
        assert_eq!(directory.atomic_read(path).unwrap(), b"new metadata");
    }

    #[test]
    fn permanent_native_denials_preserve_old_metadata_and_return_an_error() {
        let fixture = Fixture::new();
        let directory = CacheDirectory::open(&fixture.0).unwrap();
        let path = Path::new("meta.json");
        directory.atomic_write(path, b"old metadata").unwrap();
        let lease = OpenOptions::new()
            .read(true)
            .share_mode(1 | 2)
            .open(fixture.0.join(path))
            .unwrap();
        let mut retries = 0;
        let error = atomic_write_with(&directory.0, path, b"new metadata", |_| {
            retries += 1;
        })
        .unwrap_err();
        assert!(matches!(error.raw_os_error(), Some(5 | 32)));
        assert_eq!(retries, 4);
        assert_eq!(directory.atomic_read(path).unwrap(), b"old metadata");
        drop(lease);
        let mut files: Vec<_> = fs::read_dir(&fixture.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        files.sort();
        assert_eq!(files, ["meta.json"]);
    }

    #[test]
    fn missing_metadata_parent_is_not_retried_or_replaced_with_success() {
        let fixture = Fixture::new();
        let directory = CacheDirectory::open(&fixture.0).unwrap();
        directory
            .atomic_write(Path::new("meta.json"), b"keep existing")
            .unwrap();
        let error = atomic_write_with(
            &directory.0,
            Path::new(r"missing\meta.json"),
            b"must not create",
            |_| panic!("A missing parent is not a transient sharing denial"),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(
            directory.atomic_read(Path::new("meta.json")).unwrap(),
            b"keep existing"
        );
        assert!(!fixture.0.join("missing").exists());
    }
}
