//! Builds the index by reading folders in parallel, at background CPU and I/O priority.

use std::{
    collections::VecDeque,
    fs,
    os::windows::fs::MetadataExt,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use lucis_rover_core::tasks::panic_message;

use crate::store::{F_DIR, F_HIDDEN, F_REPARSE, F_SYSTEM, FsEntry, Index, UNKNOWN_SIZE};

const HIDDEN: u32 = 0x2;
const SYSTEM: u32 = 0x4;
const REPARSE: u32 = 0x400;

fn secs(t: std::io::Result<SystemTime>) -> u32 {
    t.ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs().min(u32::MAX as u64) as u32)
        .unwrap_or(0)
}

/// Local fixed drives worth indexing, e.g. `['C', 'D']`. `subst` drives are skipped because
/// they mirror a folder that's already indexed.
pub fn fixed_drives() -> Vec<char> {
    use windows::{
        Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, QueryDosDeviceW},
        core::PCWSTR,
    };
    const DRIVE_FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .map(|i| (b'A' + i) as char)
        .filter(|&d| {
            let root: Vec<u16> = format!("{d}:\\").encode_utf16().chain([0]).collect();
            if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != DRIVE_FIXED {
                return false;
            }
            let dev: Vec<u16> = format!("{d}:").encode_utf16().chain([0]).collect();
            let mut target = [0u16; 512];
            let n = unsafe { QueryDosDeviceW(PCWSTR(dev.as_ptr()), Some(&mut target)) } as usize;
            !String::from_utf16_lossy(&target[..n.min(target.len())]).starts_with(r"\??\")
        })
        .collect()
}

/// The entries of one folder. Metadata comes from the directory listing itself (no extra I/O).
pub fn read_entries(path: &Path) -> std::io::Result<Vec<FsEntry>> {
    let mut out = Vec::new();
    for de in fs::read_dir(path)?.flatten() {
        let Ok(meta) = de.metadata() else {
            continue;
        };
        let attrs = meta.file_attributes();
        let mut flags = 0;
        if meta.is_dir() || (attrs & 0x10 != 0) {
            flags |= F_DIR;
        }
        if attrs & HIDDEN != 0 {
            flags |= F_HIDDEN;
        }
        if attrs & SYSTEM != 0 {
            flags |= F_SYSTEM;
        }
        if attrs & REPARSE != 0 {
            flags |= F_REPARSE;
        }
        out.push(FsEntry {
            name: de.file_name().to_string_lossy().into_owned(),
            flags,
            size: if flags & F_DIR != 0 {
                UNKNOWN_SIZE
            } else {
                meta.file_size()
            },
            mtime: secs(meta.modified()),
            ctime: secs(meta.created()),
        });
    }
    Ok(out)
}

/// Lowers the calling thread's CPU and I/O priority so indexing never makes the PC sluggish.
pub fn background_priority() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
    };
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
}

struct Queue {
    items: Mutex<(VecDeque<(u32, PathBuf)>, bool)>,
    ready: Condvar,
}

impl Queue {
    fn push(&self, item: (u32, PathBuf)) -> Result<(), String> {
        let mut state = self
            .items
            .lock()
            .map_err(|_| "The folder-reader queue is poisoned.")?;
        if state.1 {
            return Err("The folder-reader queue closed unexpectedly.".into());
        }
        state.0.push_back(item);
        self.ready.notify_one();
        Ok(())
    }

    fn pop(&self) -> Result<Option<(u32, PathBuf)>, String> {
        let mut state = self
            .items
            .lock()
            .map_err(|_| "The folder-reader queue is poisoned.")?;
        loop {
            if state.1 {
                return Ok(None);
            }
            if let Some(item) = state.0.pop_front() {
                return Ok(Some(item));
            }
            state = self
                .ready
                .wait(state)
                .map_err(|_| "The folder-reader queue is poisoned.")?;
        }
    }

    fn close(&self) -> Result<(), String> {
        let result = self
            .items
            .lock()
            .map(|mut state| {
                state.1 = true;
                state.0.clear();
            })
            .map_err(|_| "The folder-reader queue is poisoned.".into());
        self.ready.notify_all();
        result
    }
}

struct CloseQueue<'a>(&'a Queue);

impl Drop for CloseQueue<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.0.close() {
            eprintln!("{error}");
        }
    }
}

#[derive(Debug, Default)]
pub struct Issues {
    pub folders: usize,
    pub first: Option<String>,
}

impl Issues {
    fn record(&mut self, path: &Path, error: &std::io::Error) {
        self.folders = self.folders.saturating_add(1);
        if self.first.is_none() {
            self.first = Some(format!("{}: {error}", path.display()));
        }
    }

    pub fn note(&self) -> Option<String> {
        self.first.as_ref().map(|error| {
            format!(
                "During file-name indexing, {} folders couldn't be read. First error: {error}",
                self.folders
            )
        })
    }
}

pub struct Built {
    pub index: Index,
    pub issues: Issues,
}

pub type BuildResult = Result<Option<Built>, String>;

type ReadResult = Result<(u32, PathBuf, std::io::Result<Vec<FsEntry>>), String>;

/// Reads every folder below `starts` (record id, path) into `index`. `progress` counts items.
/// Returns `None` if cancelled; executing readers exit before this function returns.
pub fn walk_into(
    index: &mut Index,
    starts: Vec<(u32, PathBuf)>,
    progress: &AtomicUsize,
    cancel: &AtomicBool,
) -> Result<Option<Issues>, String> {
    walk_with(index, starts, progress, cancel, &read_entries, |_| Ok(()))
}

fn walk_with(
    index: &mut Index,
    starts: Vec<(u32, PathBuf)>,
    progress: &AtomicUsize,
    cancel: &AtomicBool,
    read: &(impl Fn(&Path) -> std::io::Result<Vec<FsEntry>> + Sync),
    mut prepare_worker: impl FnMut(usize) -> std::io::Result<()>,
) -> Result<Option<Issues>, String> {
    if starts.is_empty() {
        return Ok((!cancel.load(Ordering::Relaxed)).then(Issues::default));
    }
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 8);
    let queue = Queue {
        items: Mutex::new((VecDeque::new(), false)),
        ready: Condvar::new(),
    };
    let mut outstanding = starts.len();
    for s in starts {
        queue.push(s)?;
    }
    std::thread::scope(|scope| {
        // Both guards belong inside the scope so unwinding unblocks readers before joining.
        let (tx, rx) = mpsc::sync_channel::<ReadResult>(threads * 2);
        let _close = CloseQueue(&queue);
        let mut readers = Vec::with_capacity(threads);
        let result = (|| {
            for number in 0..threads {
                let (queue, tx) = (&queue, tx.clone());
                let reader = prepare_worker(number)
                    .and_then(|_| {
                        std::thread::Builder::new()
                            .name(format!("lucis-index-folder-{number}"))
                            .spawn_scoped(scope, move || read_folders(queue, tx, cancel, read))
                    })
                    .map_err(|error| format!("Couldn't start folder reader {number}: {error}"))?;
                readers.push(reader);
            }
            drop(tx);
            let mut issues = Issues::default();
            while outstanding > 0 {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                let (id, path, entries) = match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(result) => result?,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err("Folder readers exited before traversal completed.".into());
                    }
                };
                outstanding -= 1;
                let entries = match entries {
                    Ok(entries) => entries,
                    Err(error) => {
                        issues.record(&path, &error);
                        continue;
                    }
                };
                progress.fetch_add(entries.len(), Ordering::Relaxed);
                for entry in &entries {
                    let child = index.add(id, entry);
                    if entry.flags & F_DIR != 0 && entry.flags & F_REPARSE == 0 {
                        outstanding += 1;
                        queue.push((child, path.join(&entry.name)))?;
                    }
                }
            }
            Ok((!cancel.load(Ordering::Relaxed)).then_some(issues))
        })();
        let mut failures = Vec::new();
        if let Err(error) = queue.close() {
            failures.push(error);
        }
        drop(rx);
        for reader in readers {
            let result = reader
                .join()
                .map_err(|payload| format!("Folder reader panicked: {}", panic_message(payload)))
                .and_then(|result| result);
            if let Err(error) = result
                && !failures.contains(&error)
            {
                failures.push(error);
            }
        }
        let result = match result {
            Ok(result) => result,
            Err(error) => {
                if !failures.contains(&error) {
                    failures.insert(0, error);
                }
                None
            }
        };
        if failures.is_empty() {
            Ok(result)
        } else {
            Err(failures.join("\n"))
        }
    })
}

fn read_folders(
    queue: &Queue,
    tx: mpsc::SyncSender<ReadResult>,
    cancel: &AtomicBool,
    read: &(impl Fn(&Path) -> std::io::Result<Vec<FsEntry>> + Sync),
) -> Result<(), String> {
    let result = catch_unwind(AssertUnwindSafe(|| {
        background_priority();
        while !cancel.load(Ordering::Relaxed)
            && let Some((id, path)) = queue.pop()?
        {
            let entries = read(&path);
            if tx.send(Ok((id, path, entries))).is_err() {
                break;
            }
        }
        Ok(())
    }))
    .map_err(|payload| format!("Folder reader panicked: {}", panic_message(payload)))
    .and_then(|result| result);
    if let Err(error) = &result {
        // The join result also retains this failure if cancellation closes the channel first.
        let _ = tx.send(Err(error.clone()));
    }
    result
}

/// A fresh index of the given drive roots (e.g. `C:\`).
pub fn build(roots: &[PathBuf], progress: &AtomicUsize, cancel: &AtomicBool) -> BuildResult {
    let mut index = Index::new();
    let starts = roots
        .iter()
        .map(|r| {
            let name = r.to_string_lossy().trim_end_matches('\\').to_owned();
            (index.add_root(&name), r.clone())
        })
        .collect();
    Ok(walk_into(&mut index, starts, progress, cancel)?.map(|issues| Built { index, issues }))
}

/// Re-reads folder `dir` (and any new subfolders) into `index`.
pub fn refresh_dir(index: &mut Index, dir: &Path) -> Result<Option<Issues>, String> {
    let Some(id) = index.lookup(&dir.to_string_lossy()) else {
        return Err(format!(
            "Folder is not in the file-name index: {}",
            dir.display()
        ));
    };
    let entries =
        read_entries(dir).map_err(|error| format!("Couldn't read {}: {error}", dir.display()))?;
    let new_dirs = index.rescan_dir(id, &entries);
    let starts = new_dirs
        .into_iter()
        .map(|c| (c, PathBuf::from(index.path(c))))
        .collect();
    walk_into(index, starts, &AtomicUsize::new(0), &AtomicBool::new(false))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
#[test]
fn lists_fixed_drives() {
    let d = fixed_drives();
    eprintln!("fixed drives: {d:?}");
    assert!(d.contains(&'C'));
}
