//! Duplicate finder: walk → group by size → hash the first 64 KiB → full XXH3-128 hash.
//! Each stage only looks at files that still have a twin, so most files are never read.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::time::SystemTime;

use lucis_rover_core::tasks::CancelToken;

const HEAD: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct Options {
    /// Files smaller than this are ignored (empty files are always ignored).
    pub min_size: u64,
    pub include_hidden: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            min_size: 1,
            include_hidden: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DupFile {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
}

#[derive(Debug, Clone)]
pub struct Group {
    pub size: u64,
    pub files: Vec<DupFile>,
}

impl Group {
    /// Bytes freed by keeping only one copy.
    pub fn wasted(&self) -> u64 {
        self.size * (self.files.len() as u64).saturating_sub(1)
    }
}

/// Shared with the UI thread: counters to show, plus a cancel flag.
#[derive(Debug, Default)]
pub struct Progress {
    /// 0 = listing, 1 = comparing starts of files, 2 = hashing whole files, 3 = done.
    pub stage: AtomicU8,
    pub files_seen: AtomicU64,
    pub bytes_total: AtomicU64,
    pub bytes_done: AtomicU64,
    pub cancel: CancelToken,
}

impl Progress {
    fn cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }
}

/// Finds files with identical contents under `roots`. Groups come sorted by wasted space,
/// largest first; files inside a group are sorted by path. Unreadable files are skipped.
pub fn find(roots: &[PathBuf], opts: &Options, progress: &Progress) -> Vec<Group> {
    let mut by_size: HashMap<u64, Vec<DupFile>> = HashMap::new();
    let mut stack: Vec<PathBuf> = roots.to_vec();
    let mut seen_roots = std::collections::HashSet::new();
    while let Some(dir) = stack.pop() {
        if progress.cancelled() {
            return Vec::new();
        }
        if !seen_roots.insert(dir.clone()) {
            continue;
        }
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let Ok(md) = entry.metadata() else {
                continue;
            };
            if md.file_type().is_symlink() || is_reparse(&md) {
                continue;
            }
            if !opts.include_hidden && is_hidden(&entry.path(), &md) {
                continue;
            }
            if md.is_dir() {
                stack.push(entry.path());
            } else if md.is_file() && md.len() >= opts.min_size.max(1) {
                progress.files_seen.fetch_add(1, Ordering::Relaxed);
                by_size.entry(md.len()).or_default().push(DupFile {
                    path: entry.path(),
                    modified: md.modified().ok(),
                });
            }
        }
    }

    let mut candidates: Vec<(u64, Vec<DupFile>)> =
        by_size.into_iter().filter(|(_, v)| v.len() > 1).collect();

    progress.stage.store(1, Ordering::Relaxed);
    candidates = refine(candidates, progress, |f, size| {
        hash_head(&f.path, size.min(HEAD as u64) as usize, progress)
    });

    progress.stage.store(2, Ordering::Relaxed);
    let (small, big): (Vec<_>, Vec<_>) = candidates
        .into_iter()
        .partition(|(size, _)| *size <= HEAD as u64);
    let mut groups = small;
    groups.extend(refine(big, progress, |f, _| {
        crate::verify::hash_file(&f.path, &mut || !progress.cancelled()).ok()
    }));
    if progress.cancelled() {
        return Vec::new();
    }

    let mut out: Vec<Group> = groups
        .into_iter()
        .map(|(size, mut files)| {
            files.sort_by(|a, b| a.path.cmp(&b.path));
            Group { size, files }
        })
        .collect();
    out.sort_by(|a, b| {
        b.wasted()
            .cmp(&a.wasted())
            .then(a.files[0].path.cmp(&b.files[0].path))
    });
    progress.stage.store(3, Ordering::Relaxed);
    out
}

/// Splits every candidate group by `hash`, keeping sub-groups that still have 2+ files.
fn refine(
    groups: Vec<(u64, Vec<DupFile>)>,
    progress: &Progress,
    hash: impl Fn(&DupFile, u64) -> Option<u128> + Sync,
) -> Vec<(u64, Vec<DupFile>)> {
    let work: Vec<(usize, usize)> = groups
        .iter()
        .enumerate()
        .flat_map(|(g, (_, files))| (0..files.len()).map(move |f| (g, f)))
        .collect();
    progress.bytes_done.store(0, Ordering::Relaxed);
    progress.bytes_total.store(
        work.iter().map(|&(g, _)| groups[g].0).sum(),
        Ordering::Relaxed,
    );
    let hashes: Vec<Option<u128>> = par_map(&work, |&(g, f)| {
        if progress.cancelled() {
            return None;
        }
        let (size, files) = &groups[g];
        let h = hash(&files[f], *size);
        progress.bytes_done.fetch_add(*size, Ordering::Relaxed);
        h
    });

    let mut buckets: HashMap<(usize, u128), Vec<usize>> = HashMap::new();
    for (&(g, f), h) in work.iter().zip(hashes) {
        if let Some(h) = h {
            buckets.entry((g, h)).or_default().push(f);
        }
    }
    let mut out = Vec::new();
    for ((g, _), idx) in buckets {
        if idx.len() > 1 {
            let (size, files) = &groups[g];
            out.push((*size, idx.into_iter().map(|i| files[i].clone()).collect()));
        }
    }
    out
}

fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 8)
        .min(items.len().max(1));
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<R>>> = Mutex::new((0..items.len()).map(|_| None).collect());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else {
                        break;
                    };
                    let r = f(item);
                    results.lock().expect("no panics while held")[i] = Some(r);
                }
            });
        }
    });
    results
        .into_inner()
        .expect("threads joined")
        .into_iter()
        .map(|r| r.expect("every index filled"))
        .collect()
}

fn hash_head(path: &Path, len: usize, progress: &Progress) -> Option<u128> {
    if progress.cancelled() {
        return None;
    }
    let mut buf = vec![0u8; len];
    let mut file = fs::File::open(path).ok()?;
    read_full(&mut file, &mut buf).ok()?;
    Some(xxhash_rust::xxh3::xxh3_128(&buf))
}

fn read_full(file: &mut fs::File, buf: &mut [u8]) -> io::Result<()> {
    let mut done = 0;
    while done < buf.len() {
        let n = file.read(&mut buf[done..])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        done += n;
    }
    Ok(())
}

#[cfg(windows)]
fn is_reparse(md: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    md.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_reparse(_: &fs::Metadata) -> bool {
    false
}

#[cfg(windows)]
fn is_hidden(_: &Path, md: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    md.file_attributes() & 0x6 != 0 // hidden or system
}

#[cfg(not(windows))]
fn is_hidden(path: &Path, _: &fs::Metadata) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn finds_identical_files_only() {
        let dir = TempDir::new("dups");
        let p = dir.path();
        fs::create_dir(p.join("sub")).unwrap();
        fs::write(p.join("a.txt"), b"same contents").unwrap();
        fs::write(p.join("sub").join("b.txt"), b"same contents").unwrap();
        fs::write(p.join("c.txt"), b"same_contents").unwrap(); // same size, different bytes
        fs::write(p.join("empty1"), b"").unwrap();
        fs::write(p.join("empty2"), b"").unwrap();
        // Large files that only differ after the first 64 KiB.
        let mut big = vec![7u8; HEAD + 10];
        fs::write(p.join("big1"), &big).unwrap();
        fs::write(p.join("big2"), &big).unwrap();
        *big.last_mut().unwrap() = 8;
        fs::write(p.join("big3"), &big).unwrap();

        let groups = find(
            &[p.to_path_buf()],
            &Options::default(),
            &Progress::default(),
        );
        let names: Vec<Vec<String>> = groups
            .iter()
            .map(|g| {
                g.files
                    .iter()
                    .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
                    .collect()
            })
            .collect();
        assert_eq!(names, vec![vec!["big1", "big2"], vec!["a.txt", "b.txt"]]);
        assert_eq!(groups[0].wasted(), (HEAD + 10) as u64);
    }

    #[test]
    fn respects_min_size_and_cancel() {
        let dir = TempDir::new("dups-min");
        let p = dir.path();
        fs::write(p.join("a"), b"xy").unwrap();
        fs::write(p.join("b"), b"xy").unwrap();
        let opts = Options {
            min_size: 3,
            ..Options::default()
        };
        assert!(find(&[p.to_path_buf()], &opts, &Progress::default()).is_empty());
        let cancelled = Progress::default();
        cancelled.cancel.cancel();
        assert!(find(&[p.to_path_buf()], &Options::default(), &cancelled).is_empty());
    }
}
