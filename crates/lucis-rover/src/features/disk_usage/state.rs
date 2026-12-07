//! Disk scan/navigation state and file-category summaries, independent of chart geometry.

use crate::services::wake::Wake;

use lucis_rover_ops::du::{self, Kind, Node, Progress};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, Instant, SystemTime},
};

pub(super) struct DiskUsageModel {
    pub(super) root: PathBuf,
    pub(super) scan: Option<Scan>,
    pub(super) tree: Option<Node>,
    /// (took, stopped early, folders that couldn't be read)
    pub(super) done: Option<(Duration, bool, u64)>,
    /// The folder being shown, as indices from the root.
    pub(super) focus: Vec<usize>,
    pub(super) selected: Option<Vec<usize>>,
    pub(super) menu: Option<Vec<usize>>,
    pub(super) version: u64,
}

pub(super) struct Scan {
    pub(super) progress: Arc<Progress>,
    result: Arc<Mutex<Option<Node>>>,
    started: Instant,
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

impl DiskUsageModel {
    pub(super) fn new(root: PathBuf, wake: &Wake) -> Self {
        let mut state = Self {
            root,
            scan: None,
            tree: None,
            done: None,
            focus: Vec::new(),
            selected: None,
            menu: None,
            version: 0,
        };
        state.start(wake);
        state
    }

    pub(super) fn start(&mut self, wake: &Wake) {
        let progress = Arc::new(Progress::default());
        let result = Arc::new(Mutex::new(None));
        let (p, r, root, wake) = (
            progress.clone(),
            result.clone(),
            self.root.clone(),
            wake.clone(),
        );
        std::thread::spawn(move || {
            let tree = du::scan(&root, &p);
            *r.lock().expect("not poisoned") = Some(tree);
            wake.request();
        });
        self.scan = Some(Scan {
            progress,
            result,
            started: Instant::now(),
        });
        self.done = None;
    }

    pub(super) fn stop(&mut self) {
        if let Some(scan) = &self.scan {
            scan.progress.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub(super) fn poll(&mut self) {
        let Some(scan) = &self.scan else {
            return;
        };
        let Some(tree) = scan.result.lock().expect("not poisoned").take() else {
            return;
        };
        let p = &scan.progress;
        self.done = Some((
            scan.started.elapsed(),
            p.cancel.load(Ordering::Relaxed),
            p.errors.load(Ordering::Relaxed),
        ));
        self.tree = Some(tree);
        self.scan = None;
        self.focus.clear();
        self.selected = None;
        self.version += 1;
    }

    pub(super) fn focus_node(&self) -> Option<&Node> {
        self.tree.as_ref()?.at(&self.focus)
    }

    pub(super) fn path_of(&self, path: &[usize]) -> Option<PathBuf> {
        self.tree.as_ref()?.full_path(&self.root, path)
    }

    pub(super) fn zoom(&mut self, path: Vec<usize>) {
        if self
            .tree
            .as_ref()
            .and_then(|t| t.at(&path))
            .is_some_and(Node::is_dir)
        {
            self.focus = path;
            self.selected = None;
        }
    }

    pub(super) fn up(&mut self) {
        if let Some(i) = self.focus.pop() {
            self.selected = Some([self.focus.as_slice(), &[i]].concat());
        }
    }

    /// Takes deleted nodes out of the tree, deepest index first so the others stay valid.
    pub(super) fn forget(&mut self, mut paths: Vec<Vec<usize>>) {
        let Some(tree) = &mut self.tree else {
            return;
        };
        paths.sort();
        for p in paths.iter().rev() {
            tree.remove(p);
        }
        self.selected = None;
        self.menu = None;
        // A removed or renumbered folder can't stay zoomed in.
        if tree.at(&self.focus).is_none_or(|n| !n.is_dir()) {
            self.focus.clear();
        }
        self.version += 1;
    }
}

pub(super) fn ext_of(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// What the sunburst's colours show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub(crate) enum ColorBy {
    #[default]
    Type,
    Size,
    Age,
}

impl ColorBy {
    pub(super) const ALL: [ColorBy; 3] = [ColorBy::Type, ColorBy::Size, ColorBy::Age];

    pub(super) fn label(self) -> &'static str {
        match self {
            ColorBy::Type => "file type",
            ColorBy::Size => "size",
            ColorBy::Age => "age",
        }
    }

    pub(super) fn hint(self) -> &'static str {
        match self {
            ColorBy::Type => "What kind of files take the space: videos, photos, archives…",
            ColorBy::Size => "Hot colours for the biggest share of this folder",
            ColorBy::Age => "When the newest file inside was changed; red = untouched for years",
        }
    }
}

/// File categories, by extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cat {
    Video,
    Images,
    Audio,
    Documents,
    Archives,
    DiskImages,
    Code,
    Apps,
    Other,
}

pub(super) const CATS: [Cat; 9] = [
    Cat::Video,
    Cat::Images,
    Cat::Audio,
    Cat::Documents,
    Cat::Archives,
    Cat::DiskImages,
    Cat::Code,
    Cat::Apps,
    Cat::Other,
];

impl Cat {
    pub(super) fn of(ext: &str) -> Cat {
        match ext {
            "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "m4v" | "flv" | "mpg" | "mpeg"
            | "ts" | "m2ts" | "3gp" => Cat::Video,
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "heic" | "heif"
            | "tif" | "tiff" | "raw" | "cr2" | "nef" | "arw" | "dng" | "psd" | "avif" => {
                Cat::Images
            }
            "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "wma" | "opus" | "aiff" => Cat::Audio,
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp"
            | "rtf" | "txt" | "md" | "csv" | "epub" | "one" | "pst" | "ost" => Cat::Documents,
            "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "bz2" | "zst" | "cab" | "lz"
            | "lzma" => Cat::Archives,
            "iso" | "img" | "vhd" | "vhdx" | "vmdk" | "vdi" | "qcow2" | "wim" | "esd" => {
                Cat::DiskImages
            }
            "rs" | "c" | "h" | "cpp" | "hpp" | "cs" | "js" | "tsx" | "jsx" | "py" | "go"
            | "java" | "json" | "toml" | "yaml" | "yml" | "xml" | "html" | "css" | "sh" | "ps1"
            | "bat" | "cmd" | "sql" | "rlib" | "rmeta" | "o" | "obj" | "pdb" | "lib" | "a"
            | "class" | "jar" | "pyc" => Cat::Code,
            "exe" | "msi" | "dll" | "sys" | "appx" | "msix" | "apk" | "so" => Cat::Apps,
            _ => Cat::Other,
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Cat::Video => "Video",
            Cat::Images => "Images",
            Cat::Audio => "Audio",
            Cat::Documents => "Documents",
            Cat::Archives => "Archives",
            Cat::DiskImages => "Disk images",
            Cat::Code => "Code and builds",
            Cat::Apps => "Programs",
            Cat::Other => "Other",
        }
    }
}

/// Bytes per category and the newest change below a node.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Summary {
    pub(super) bytes: [u64; 9],
    pub(super) newest: Option<SystemTime>,
}

impl Summary {
    pub(super) fn add(&mut self, n: &Node) {
        match n.kind {
            Kind::Dir => {
                for c in &n.children {
                    self.add(c);
                }
                if self.newest.is_none() {
                    self.newest = n.modified;
                }
            }
            Kind::File | Kind::Rest => {
                let cat = if n.kind == Kind::File {
                    Cat::of(&ext_of(&n.name))
                } else {
                    Cat::Other
                };
                self.bytes[CATS.iter().position(|c| *c == cat).unwrap_or(8)] += n.size;
                if n.modified > self.newest {
                    self.newest = n.modified;
                }
            }
        }
    }

    /// The category with the most bytes and its share.
    pub(super) fn main(&self) -> (Cat, f32) {
        let total: u64 = self.bytes.iter().sum();
        let (i, b) = self
            .bytes
            .iter()
            .enumerate()
            .max_by_key(|(_, b)| **b)
            .unwrap_or((8, &0));
        (
            CATS[i],
            if total == 0 {
                1.0
            } else {
                *b as f32 / total as f32
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, size: u64) -> Node {
        Node {
            name: name.into(),
            kind: Kind::File,
            size,
            files: 1,
            modified: None,
            children: Vec::new(),
        }
    }

    fn folder(name: &str, children: Vec<Node>) -> Node {
        Node {
            name: name.into(),
            kind: Kind::Dir,
            size: children.iter().map(|node| node.size).sum(),
            files: children.iter().map(|node| node.files).sum(),
            modified: None,
            children,
        }
    }

    fn model(tree: Node) -> DiskUsageModel {
        DiskUsageModel {
            root: PathBuf::from(r"C:\disk-usage-fixture"),
            scan: None,
            tree: Some(tree),
            done: None,
            focus: Vec::new(),
            selected: None,
            menu: None,
            version: 0,
        }
    }

    #[test]
    fn folder_navigation_restores_selection_and_resolves_paths() {
        let mut state = model(folder(
            "root",
            vec![
                folder("docs", vec![file("readme.txt", 3)]),
                file("movie.mp4", 7),
            ],
        ));
        state.zoom(vec![1]);
        assert!(state.focus.is_empty());
        state.zoom(vec![0]);
        assert_eq!(state.focus, [0]);
        assert_eq!(
            state.path_of(&[0, 0]),
            Some(PathBuf::from(r"C:\disk-usage-fixture\docs\readme.txt"))
        );
        state.up();
        assert!(state.focus.is_empty());
        assert_eq!(state.selected, Some(vec![0]));
    }

    #[test]
    fn multiple_removals_preserve_indices_totals_and_focus_validity() {
        let mut state = model(folder(
            "root",
            vec![
                folder("first", vec![file("a", 5)]),
                folder("second", vec![file("b", 10), file("c", 20)]),
                file("keep", 4),
            ],
        ));
        state.zoom(vec![1]);
        state.selected = Some(vec![1, 0]);
        state.menu = Some(vec![1, 1]);
        state.forget(vec![vec![0], vec![1]]);
        let tree = state.tree.as_ref().unwrap();
        assert_eq!((tree.size, tree.files), (4, 1));
        assert_eq!(tree.children[0].name, "keep");
        assert!(state.focus.is_empty() && state.selected.is_none() && state.menu.is_none());
        assert_eq!(state.version, 1);
    }
}
