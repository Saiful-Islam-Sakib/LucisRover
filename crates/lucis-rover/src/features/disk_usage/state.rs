//! Disk scan/navigation state and file-category summaries, independent of chart geometry.

use crate::services::{
    scan_receipts::{Recycled, ScanUpdate},
    tasks::{self, Task},
    wake::Wake,
};

use lucis_rover_ops::du::{self, Kind, Node, Progress};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant, SystemTime},
};

pub(super) struct DiskUsageModel {
    pub(super) root: PathBuf,
    pub(super) scan: Option<Scan>,
    pub(super) tree: Option<Node>,
    /// (took, stopped early, folders that couldn't be read, snapshot generation)
    pub(super) done: Option<(Duration, bool, u64, u64)>,
    pub(super) error: Option<String>,
    /// The folder being shown, as indices from the root.
    pub(super) focus: Vec<usize>,
    pub(super) selected: Option<Vec<usize>>,
    pub(super) menu: Option<Vec<usize>>,
    pub(super) version: u64,
}

pub(super) struct Scan {
    task: Task<Node>,
    pub(super) progress: Arc<Progress>,
    started: Instant,
}

impl DiskUsageModel {
    pub(super) fn new(root: PathBuf, wake: &Wake) -> Self {
        let mut state = Self {
            root,
            scan: None,
            tree: None,
            done: None,
            error: None,
            focus: Vec::new(),
            selected: None,
            menu: None,
            version: 0,
        };
        state.start(wake);
        state
    }

    pub(super) fn start(&mut self, wake: &Wake) {
        let root = self.root.clone();
        self.start_worker(wake, move |progress| du::scan(&root, progress));
    }

    fn start_worker(&mut self, wake: &Wake, work: impl FnOnce(&Progress) -> Node + Send + 'static) {
        self.scan = None;
        self.done = None;
        self.error = None;
        let progress = Arc::new(Progress::default());
        let p = progress.clone();
        match tasks::spawn("disk-usage", wake, progress.cancel.clone(), move || {
            work(&p)
        }) {
            Ok(task) => {
                self.scan = Some(Scan {
                    task,
                    progress,
                    started: Instant::now(),
                });
            }
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub(super) fn stop(&mut self) {
        if let Some(scan) = &self.scan {
            scan.task.cancel();
        }
    }

    pub(super) fn poll(&mut self) {
        let Some(mut scan) = self.scan.take() else {
            return;
        };
        match scan.task.try_take() {
            None => self.scan = Some(scan),
            Some(Ok(tree)) => {
                let p = &scan.progress;
                self.done = Some((
                    scan.started.elapsed(),
                    p.cancel.is_cancelled(),
                    p.errors.load(Ordering::Relaxed),
                    scan.task.generation(),
                ));
                self.tree = Some(tree);
                self.focus.clear();
                self.selected = None;
                self.menu = None;
                self.version += 1;
            }
            Some(Err(error)) => self.error = Some(error.to_string()),
        }
    }

    pub(super) fn focus_node(&self) -> Option<&Node> {
        self.tree.as_ref()?.at(&self.focus)
    }

    pub(super) fn path_of(&self, path: &[usize]) -> Option<PathBuf> {
        self.tree.as_ref()?.full_path(&self.root, path)
    }

    pub(super) fn snapshot(&self) -> Option<u64> {
        if self.scan.is_none() && self.error.is_none() {
            self.done.map(|(_, _, _, generation)| generation)
        } else {
            None
        }
    }

    pub(super) fn recycled(&mut self, recycled: &Recycled, origin: Option<u64>) -> ScanUpdate {
        let update = recycled.update_for(std::slice::from_ref(&self.root), self.snapshot(), origin);
        if update != ScanUpdate::Apply {
            return update;
        }
        let Some(tree) = &self.tree else {
            return ScanUpdate::Rescan;
        };
        let mut indices = Vec::new();
        let mut matched = Vec::new();
        recycled_nodes(
            tree,
            &mut self.root.clone(),
            &mut Vec::new(),
            recycled,
            &mut indices,
            &mut matched,
        );
        let matched = Recycled::new(matched);
        if recycled
            .paths()
            .any(|path| path.starts_with(&self.root) && !matched.removes(path))
        {
            // A recycled file may be represented only by the aggregated smaller-files node.
            return ScanUpdate::Rescan;
        }
        self.forget(indices);
        ScanUpdate::Apply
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
        paths.dedup();
        for p in paths.iter().rev() {
            if tree.remove(p).is_none() {
                continue;
            }
            if self.focus.starts_with(p) {
                self.focus.clear();
            } else if let Some((&last, parents)) = p.split_last()
                && self.focus.len() > parents.len()
                && self.focus[..parents.len()] == *parents
                && self.focus[parents.len()] > last
            {
                self.focus[parents.len()] -= 1;
            }
        }
        self.selected = None;
        self.menu = None;
        if tree.at(&self.focus).is_none_or(|n| !n.is_dir()) {
            self.focus.clear();
        }
        self.version += 1;
    }
}

fn recycled_nodes(
    node: &Node,
    path: &mut PathBuf,
    indices: &mut Vec<usize>,
    recycled: &Recycled,
    gone: &mut Vec<Vec<usize>>,
    matched: &mut Vec<PathBuf>,
) {
    if node.kind == Kind::Rest {
        return;
    }
    if recycled.contains(path) {
        gone.push(indices.clone());
        matched.push(path.clone());
        return;
    }
    for (i, child) in node.children.iter().enumerate() {
        path.push(&child.name);
        indices.push(i);
        recycled_nodes(child, path, indices, recycled, gone, matched);
        indices.pop();
        path.pop();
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
    use std::sync::mpsc;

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
            error: None,
            focus: Vec::new(),
            selected: None,
            menu: None,
            version: 0,
        }
    }

    fn finish(state: &mut DiskUsageModel) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while state.scan.is_some() {
            assert!(Instant::now() < deadline, "disk-usage task timed out");
            state.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn stopping_keeps_the_task_and_projects_its_partial_snapshot() {
        let mut state = model(folder("old", Vec::new()));
        let (result, rx) = mpsc::channel();
        state.start_worker(&Wake::new(|_| {}), move |progress| {
            progress.errors.store(2, Ordering::Relaxed);
            rx.recv_timeout(Duration::from_secs(3)).unwrap()
        });
        let generation = state.scan.as_ref().unwrap().task.generation();
        state.focus = vec![0];
        state.selected = Some(vec![0]);
        state.menu = Some(vec![0]);
        state.stop();
        assert!(state.scan.is_some());
        assert!(state.scan.as_ref().unwrap().progress.cancel.is_cancelled());
        result
            .send(folder("partial", vec![file("kept", 4)]))
            .unwrap();
        finish(&mut state);
        assert_eq!(state.tree.as_ref().unwrap().name, "partial");
        let (_, stopped, errors, snapshot) = state.done.unwrap();
        assert!(stopped);
        assert_eq!((errors, snapshot), (2, generation));
        assert!(state.focus.is_empty() && state.selected.is_none() && state.menu.is_none());
    }

    #[test]
    fn replacing_a_scan_cancels_it_and_cannot_replace_the_new_snapshot() {
        let mut state = model(folder("initial", Vec::new()));
        let (old, rx) = mpsc::channel();
        let (notified, notification) = mpsc::channel();
        state.start_worker(
            &Wake::new(move |_| {
                let _ = notified.send(());
            }),
            move |_| rx.recv_timeout(Duration::from_secs(3)).unwrap(),
        );
        let cancel = state.scan.as_ref().unwrap().progress.cancel.clone();
        state.start_worker(&Wake::new(|_| {}), |_| folder("current", Vec::new()));
        let generation = state.scan.as_ref().unwrap().task.generation();
        assert!(cancel.is_cancelled());
        finish(&mut state);
        old.send(folder("old", Vec::new())).unwrap();
        notification.recv_timeout(Duration::from_secs(3)).unwrap();
        state.poll();
        assert_eq!(state.tree.as_ref().unwrap().name, "current");
        assert_eq!(state.done.unwrap().3, generation);
    }

    #[test]
    fn worker_panic_preserves_old_tree_but_is_not_a_successful_scan() {
        let mut state = model(folder("previous", vec![file("kept", 4)]));
        state.start_worker(&Wake::new(|_| {}), |_| {
            panic!("controlled disk-usage failure")
        });
        finish(&mut state);
        assert_eq!(state.tree.as_ref().unwrap().name, "previous");
        assert!(state.done.is_none());
        assert!(state.error.as_deref().is_some_and(
            |e| e.contains("disk-usage") && e.contains("controlled disk-usage failure")
        ));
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

    #[test]
    fn focus_tracks_its_original_folder_after_sibling_removal() {
        let tree = folder(
            "root",
            vec![
                folder("first", vec![file("a", 5)]),
                folder("second", vec![file("b", 10)]),
                folder("third", vec![file("c", 20)]),
            ],
        );
        let mut state = model(tree.clone());
        state.zoom(vec![1]);
        state.forget(vec![vec![0], vec![0]]);
        assert_eq!(state.focus, [0]);
        assert_eq!(state.focus_node().unwrap().name, "second");
        assert_eq!(state.tree.as_ref().unwrap().size, 30);
        let mut state = model(tree);
        state.zoom(vec![1]);
        state.forget(vec![vec![1]]);
        assert!(state.focus.is_empty());
    }

    #[test]
    fn current_receipts_resolve_paths_not_old_indices_and_refresh_aggregates() {
        let mut rest = file("smaller files", 20);
        rest.kind = Kind::Rest;
        let mut state = model(folder(
            "root",
            vec![folder("kept", vec![file("a", 10)]), file("gone", 5), rest],
        ));
        state.done = Some((Duration::ZERO, false, 0, 7));
        let recycled = Recycled::new([state.root.join("gone")]);
        assert_eq!(
            state.recycled(&Recycled::default(), Some(7)),
            ScanUpdate::Unchanged
        );
        assert_eq!(state.version, 0);
        assert_eq!(state.recycled(&recycled, Some(6)), ScanUpdate::Rescan);
        assert_eq!(state.tree.as_ref().unwrap().size, 35);
        let first = Recycled::new([state.root.join("kept")]);
        assert_eq!(state.recycled(&first, Some(7)), ScanUpdate::Apply);
        assert_eq!(state.tree.as_ref().unwrap().size, 25);
        assert_eq!(state.recycled(&recycled, Some(7)), ScanUpdate::Apply);
        assert_eq!(state.tree.as_ref().unwrap().size, 20);
        assert_eq!(state.tree.as_ref().unwrap().children[0].kind, Kind::Rest);
        let recycled = Recycled::new([state.root.join("unrepresented-small-file")]);
        assert_eq!(state.recycled(&recycled, Some(7)), ScanUpdate::Rescan);
        assert_eq!(state.tree.as_ref().unwrap().size, 20);
        assert_eq!(
            state.recycled(&Recycled::new([state.root.clone()]), Some(7)),
            ScanUpdate::RootRecycled
        );
    }
}
