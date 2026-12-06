//! Builds the index by reading folders in parallel, at background CPU and I/O priority.

use std::{
    collections::VecDeque,
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{SystemTime, UNIX_EPOCH},
};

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
    fn push(&self, item: (u32, PathBuf)) {
        self.items.lock().unwrap().0.push_back(item);
        self.ready.notify_one();
    }

    fn pop(&self) -> Option<(u32, PathBuf)> {
        let mut g = self.items.lock().unwrap();
        loop {
            if let Some(item) = g.0.pop_front() {
                return Some(item);
            }
            if g.1 {
                return None;
            }
            g = self.ready.wait(g).unwrap();
        }
    }

    fn close(&self) {
        self.items.lock().unwrap().1 = true;
        self.ready.notify_all();
    }
}

/// Reads every folder below `starts` (record id, path) into `index`. `progress` counts items.
/// Returns false if cancelled.
pub fn walk_into(
    index: &mut Index,
    starts: Vec<(u32, PathBuf)>,
    progress: &AtomicUsize,
    cancel: &AtomicBool,
) -> bool {
    if starts.is_empty() {
        return true;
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
        queue.push(s);
    }
    let (tx, rx) = mpsc::channel::<(u32, PathBuf, Vec<FsEntry>)>();
    let mut finished = true;
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let (queue, tx) = (&queue, tx.clone());
            scope.spawn(move || {
                background_priority();
                while let Some((id, path)) = queue.pop() {
                    let entries = if cancel.load(Ordering::Relaxed) {
                        Vec::new()
                    } else {
                        read_entries(&path).unwrap_or_default()
                    };
                    if tx.send((id, path, entries)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(tx);
        while outstanding > 0 {
            let Ok((id, path, entries)) = rx.recv() else {
                break;
            };
            outstanding -= 1;
            if cancel.load(Ordering::Relaxed) {
                finished = false;
                continue;
            }
            progress.fetch_add(entries.len(), Ordering::Relaxed);
            for e in &entries {
                let child = index.add(id, e);
                if e.flags & F_DIR != 0 && e.flags & F_REPARSE == 0 {
                    outstanding += 1;
                    queue.push((child, path.join(&e.name)));
                }
            }
        }
        queue.close();
    });
    finished && !cancel.load(Ordering::Relaxed)
}

/// A fresh index of the given drive roots (e.g. `C:\`).
pub fn build(roots: &[PathBuf], progress: &AtomicUsize, cancel: &AtomicBool) -> Option<Index> {
    let mut index = Index::new();
    let starts = roots
        .iter()
        .map(|r| {
            let name = r.to_string_lossy().trim_end_matches('\\').to_owned();
            (index.add_root(&name), r.clone())
        })
        .collect();
    walk_into(&mut index, starts, progress, cancel).then_some(index)
}

/// Re-reads folder `dir` (and any new subfolders) into `index`.
pub fn refresh_dir(index: &mut Index, dir: &Path) {
    let Some(id) = index.lookup(&dir.to_string_lossy()) else {
        return;
    };
    let Ok(entries) = read_entries(dir) else {
        return;
    };
    let new_dirs = index.rescan_dir(id, &entries);
    let starts = new_dirs
        .into_iter()
        .map(|c| (c, PathBuf::from(index.path(c))))
        .collect();
    walk_into(index, starts, &AtomicUsize::new(0), &AtomicBool::new(false));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::Query;
    use crate::store::Visibility;

    #[test]
    fn builds_and_refreshes_a_real_folder() {
        let root = std::env::temp_dir().join(format!("mpix-walk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("a/b")).unwrap();
        fs::write(root.join("a/b/deep.txt"), "x").unwrap();
        fs::write(root.join("top.md"), "y").unwrap();

        let mut index = Index::new();
        let name = root.to_string_lossy().into_owned();
        let r = index.add_root(&name);
        assert!(walk_into(
            &mut index,
            vec![(r, root.clone())],
            &AtomicUsize::new(0),
            &AtomicBool::new(false)
        ));
        let q = Query::parse("deep").unwrap();
        let hits = index
            .search(&q, None, Visibility::default(), &AtomicBool::new(false))
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert!(index.path(hits[0]).ends_with(r"a\b\deep.txt"));

        fs::create_dir(root.join("a/new")).unwrap();
        fs::write(root.join("a/new/fresh.txt"), "z").unwrap();
        refresh_dir(&mut index, &root.join("a"));
        let q = Query::parse("fresh").unwrap();
        let n = index
            .search(&q, None, Visibility::default(), &AtomicBool::new(false))
            .unwrap()
            .len();
        assert_eq!(n, 1);
        fs::remove_dir_all(&root).unwrap();
    }
}

#[cfg(test)]
#[test]
fn lists_fixed_drives() {
    let d = fixed_drives();
    eprintln!("fixed drives: {d:?}");
    assert!(d.contains(&'C'));
}
