//! Disk usage: a parallel scan that builds a size tree for the treemap.
//!
//! Every folder becomes a node. Within a folder only the largest files are kept as their own
//! nodes; the rest are summed into one "smaller files" node, so a whole drive with millions of
//! files fits in memory. Links and junctions aren't followed, so nothing is counted twice.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

use lucis_rover_core::tasks::CancelToken;
use rayon::prelude::*;

/// Files a folder keeps as their own nodes, largest first.
const KEEP_FILES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
    /// The summed-up small files of a folder.
    Rest,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub name: String,
    pub kind: Kind,
    /// Bytes, including everything below.
    pub size: u64,
    /// Files, including everything below.
    pub files: u64,
    pub modified: Option<SystemTime>,
    /// Largest first.
    pub children: Vec<Node>,
}

impl Node {
    pub fn is_dir(&self) -> bool {
        self.kind == Kind::Dir
    }

    /// The node at `path` (indices into `children`, from this node).
    pub fn at(&self, path: &[usize]) -> Option<&Node> {
        path.iter().try_fold(self, |n, &i| n.children.get(i))
    }

    pub fn at_mut(&mut self, path: &[usize]) -> Option<&mut Node> {
        path.iter().try_fold(self, |n, &i| n.children.get_mut(i))
    }

    /// The file-system path of the node at `path`, under `root`.
    pub fn full_path(&self, root: &Path, path: &[usize]) -> Option<PathBuf> {
        let mut out = root.to_path_buf();
        let mut n = self;
        for &i in path {
            n = n.children.get(i)?;
            if n.kind == Kind::Rest {
                return None;
            }
            out.push(&n.name);
        }
        Some(out)
    }

    /// Takes the node at `path` out of the tree (after it was deleted), fixing up the totals of
    /// every folder above it.
    pub fn remove(&mut self, path: &[usize]) -> Option<Node> {
        let (&last, parents) = path.split_last()?;
        let gone = self.at_mut(parents)?;
        if last >= gone.children.len() {
            return None;
        }
        let node = gone.children.remove(last);
        let mut n = self;
        n.size -= node.size;
        n.files -= node.files;
        for &i in parents {
            n = &mut n.children[i];
            n.size -= node.size;
            n.files -= node.files;
        }
        Some(node)
    }
}

/// Live counters, shared with the UI while scanning.
#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub bytes: AtomicU64,
    /// Folders that couldn't be read (access denied and so on).
    pub errors: AtomicU64,
    pub cancel: CancelToken,
    pub current: Mutex<PathBuf>,
}

impl Progress {
    fn cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub fn current_path(&self) -> Result<PathBuf, String> {
        self.current
            .lock()
            .map(|path| path.clone())
            .map_err(|error| format!("Couldn't read disk-usage progress: {error}"))
    }
}

/// Scans `root`. The result is partial if `progress.cancel` was set.
pub fn scan(root: &Path, progress: &Progress) -> Node {
    let name = root.file_name().map_or_else(
        || root.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let modified = fs::metadata(root).and_then(|m| m.modified()).ok();
    scan_dir(root, name, modified, progress)
}

fn scan_dir(dir: &Path, name: String, modified: Option<SystemTime>, p: &Progress) -> Node {
    p.dirs.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut c) = p.current.try_lock() {
        dir.clone_into(&mut c);
    }
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    match fs::read_dir(dir) {
        Ok(rd) => {
            for entry in rd.flatten() {
                if p.cancelled() {
                    break;
                }
                // On Windows both come from the directory listing: no extra system calls.
                let (Ok(ft), Ok(meta)) = (entry.file_type(), entry.metadata()) else {
                    continue;
                };
                let name = entry.file_name().to_string_lossy().into_owned();
                if ft.is_dir() {
                    dirs.push((entry.path(), name, meta.modified().ok()));
                } else if ft.is_file() {
                    p.files.fetch_add(1, Ordering::Relaxed);
                    p.bytes.fetch_add(meta.len(), Ordering::Relaxed);
                    files.push(Node {
                        name,
                        kind: Kind::File,
                        size: meta.len(),
                        files: 1,
                        modified: meta.modified().ok(),
                        children: Vec::new(),
                    });
                }
                // Symlinks and junctions (`ft.is_symlink()`) are left alone.
            }
        }
        Err(_) => {
            p.errors.fetch_add(1, Ordering::Relaxed);
        }
    }
    let mut children: Vec<Node> = dirs
        .into_par_iter()
        .map(|(path, name, modified)| {
            if p.cancelled() {
                Node {
                    name,
                    kind: Kind::Dir,
                    size: 0,
                    files: 0,
                    modified,
                    children: Vec::new(),
                }
            } else {
                scan_dir(&path, name, modified, p)
            }
        })
        .collect();
    files.sort_unstable_by_key(|f| std::cmp::Reverse(f.size));
    if files.len() > KEEP_FILES {
        let rest = files.split_off(KEEP_FILES);
        let count = rest.len() as u64;
        files.push(Node {
            name: format!("{count} smaller files"),
            kind: Kind::Rest,
            size: rest.iter().map(|f| f.size).sum(),
            files: count,
            modified: None,
            children: Vec::new(),
        });
    }
    children.append(&mut files);
    children.sort_by_key(|c| std::cmp::Reverse(c.size));
    Node {
        name,
        kind: Kind::Dir,
        size: children.iter().map(|c| c.size).sum(),
        files: children.iter().map(|c| c.files).sum(),
        modified,
        children,
    }
}

/// Total bytes of the files below `dir`, for the Size column. Links and junctions aren't followed
/// and unreadable folders count as empty. `None` once `stop()` returns true.
pub fn folder_size(dir: &Path, stop: &(dyn Fn() -> bool + Sync)) -> Option<u64> {
    if stop() {
        return None;
    }
    let mut bytes = 0u64;
    let mut dirs = Vec::new();
    if let Ok(rd) = crate::osfs::read_dir(dir) {
        for entry in rd.flatten() {
            let (Ok(ft), Ok(meta)) = (entry.file_type(), entry.metadata()) else {
                continue;
            };
            if ft.is_dir() {
                dirs.push(entry.path());
            } else if ft.is_file() {
                bytes += meta.len();
            }
        }
    }
    let below: Option<u64> = dirs
        .into_par_iter()
        .map(|d| folder_size(&d, stop))
        .try_reduce(|| 0, |a, b| Some(a + b));
    Some(bytes + below?)
}

/// A rectangle in a treemap: `x, y, w, h`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Squarified treemap (Bruls, Huizing, van Wijk): splits `area` into one rectangle per size,
/// keeping them close to square. `sizes` must be sorted largest first; zero sizes get empty
/// rectangles.
pub fn squarify(sizes: &[u64], area: Rect) -> Vec<Rect> {
    let mut out = vec![
        Rect {
            x: area.x,
            y: area.y,
            w: 0.0,
            h: 0.0
        };
        sizes.len()
    ];
    let total: f64 = sizes.iter().map(|&s| s as f64).sum();
    if total <= 0.0 || area.w <= 0.0 || area.h <= 0.0 {
        return out;
    }
    let scale = f64::from(area.w) * f64::from(area.h) / total;
    let areas: Vec<f64> = sizes.iter().map(|&s| s as f64 * scale).collect();
    let mut free = area;
    let mut start = 0;
    while start < areas.len() && areas[start] > 0.0 {
        let side = f64::from(free.w.min(free.h));
        let mut end = start + 1;
        let mut best = worst(&areas[start..end], side);
        while end < areas.len() && areas[end] > 0.0 {
            let next = worst(&areas[start..=end], side);
            if next > best {
                break;
            }
            best = next;
            end += 1;
        }
        let row: f64 = areas[start..end].iter().sum();
        if free.w >= free.h {
            // A column on the left.
            let w = (row / f64::from(free.h)) as f32;
            let mut y = free.y;
            for (i, a) in areas[start..end].iter().enumerate() {
                let h = (a / row) as f32 * free.h;
                out[start + i] = Rect { x: free.x, y, w, h };
                y += h;
            }
            free.x += w;
            free.w = (free.w - w).max(0.0);
        } else {
            // A row along the top.
            let h = (row / f64::from(free.w)) as f32;
            let mut x = free.x;
            for (i, a) in areas[start..end].iter().enumerate() {
                let w = (a / row) as f32 * free.w;
                out[start + i] = Rect { x, y: free.y, w, h };
                x += w;
            }
            free.y += h;
            free.h = (free.h - h).max(0.0);
        }
        start = end;
    }
    out
}

/// The worst aspect ratio in a row of `areas` laid along a side of length `side`.
fn worst(areas: &[f64], side: f64) -> f64 {
    let sum: f64 = areas.iter().sum();
    let (max, min) = areas
        .iter()
        .fold((0.0f64, f64::MAX), |(hi, lo), &a| (hi.max(a), lo.min(a)));
    let (s2, w2) = (sum * sum, side * side);
    (w2 * max / s2).max(s2 / (w2 * min))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poisoned_current_path_is_reported_instead_of_silently_blank() {
        let progress = Progress::default();
        std::thread::scope(|scope| {
            let poisoned = scope.spawn(|| {
                let _guard = progress.current.lock().unwrap();
                panic!("controlled progress failure");
            });
            assert!(poisoned.join().is_err());
        });
        assert!(
            progress
                .current_path()
                .unwrap_err()
                .contains("disk-usage progress")
        );
    }

    #[test]
    fn squarify_fills_the_area_without_overlap() {
        let area = Rect {
            x: 0.0,
            y: 0.0,
            w: 600.0,
            h: 400.0,
        };
        let sizes = [6, 6, 4, 3, 2, 2, 1, 0];
        let rects = squarify(&sizes, area);
        let total: f32 = rects.iter().map(|r| r.w * r.h).sum();
        assert!((total - 240_000.0).abs() < 1.0, "{total}");
        for (i, a) in rects.iter().enumerate() {
            assert!(a.x >= -0.01 && a.y >= -0.01);
            assert!(a.x + a.w <= 600.01 && a.y + a.h <= 400.01);
            // Area is proportional to size.
            let want = sizes[i] as f32 / 24.0 * 240_000.0;
            assert!(
                (a.w * a.h - want).abs() < 1.0,
                "{i}: {} vs {want}",
                a.w * a.h
            );
            for b in &rects[i + 1..] {
                let ox = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
                let oy = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
                assert!(ox <= 0.01 || oy <= 0.01, "{a:?} overlaps {b:?}");
            }
        }
        // The classic example lays the two 6s out as squares-ish, not slivers.
        assert!(rects[0].w / rects[0].h < 2.0 && rects[0].h / rects[0].w < 2.0);
    }

    #[test]
    fn scan_sums_sizes_and_collapses_small_files() {
        let root = std::env::temp_dir().join(format!("lucis-rover-du-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("big")).unwrap();
        fs::write(root.join("big").join("a.bin"), vec![0u8; 5000]).unwrap();
        fs::create_dir_all(root.join("many")).unwrap();
        for i in 0..(KEEP_FILES + 10) {
            fs::write(root.join("many").join(format!("{i}.txt")), vec![1u8; i + 1]).unwrap();
        }
        let p = Progress::default();
        let mut tree = scan(&root, &p);
        let many_total: u64 = (1..=(KEEP_FILES as u64 + 10)).sum();
        assert_eq!(tree.size, 5000 + many_total);
        assert_eq!(tree.files, 1 + KEEP_FILES as u64 + 10);
        assert_eq!(tree.children[0].name, "big");
        let many = &tree.children[1];
        assert_eq!(many.children.len(), KEEP_FILES + 1);
        let rest = many.children.iter().find(|c| c.kind == Kind::Rest).unwrap();
        assert_eq!(rest.files, 10);
        assert_eq!(rest.size, (1..=10).sum::<u64>());
        assert_eq!(
            tree.full_path(&root, &[0, 0]),
            Some(root.join("big").join("a.bin"))
        );
        assert_eq!(folder_size(&root, &|| false), Some(5000 + many_total));
        assert_eq!(folder_size(&root, &|| true), None);

        tree.remove(&[0, 0]).unwrap();
        assert_eq!(tree.size, many_total);
        assert_eq!(tree.children[0].size, 0);
        fs::remove_dir_all(&root).unwrap();
    }
}
