//! Folder tooltips ("Display file size information in folder tips"): size and a peek at the
//! contents, computed on a worker thread with limits so huge trees never stall anything.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use lucis_rover_core::format::format_size;

use crate::app::{App, Msg};

const MAX_ITEMS: usize = 50_000;
const MAX_TIME: Duration = Duration::from_millis(1500);
const MAX_CACHED: usize = 256;
const NAMES_SHOWN: usize = 4;

#[derive(Default)]
pub(crate) struct FolderTips {
    cache: HashMap<PathBuf, Option<String>>,
}

impl FolderTips {
    /// The tip for `path`, or `None` while it's being computed.
    pub fn get(&self, path: &Path) -> Option<Option<&str>> {
        self.cache.get(path).map(|t| t.as_deref())
    }
}

impl App {
    /// Starts computing a folder's tip unless it's cached or underway.
    pub(crate) fn request_folder_tip(&mut self, path: &Path) {
        if self.tips.cache.contains_key(path) {
            return;
        }
        if self.tips.cache.len() >= MAX_CACHED {
            self.tips.cache.clear();
        }
        self.tips.cache.insert(path.to_path_buf(), None);
        let (tx, ctx, path) = (self.tx.clone(), self.ctx.clone(), path.to_path_buf());
        thread::spawn(move || {
            let tip = summarize(&path);
            if tx.send(Msg::FolderTip(path, tip)).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn folder_tip_ready(&mut self, path: PathBuf, tip: String) {
        self.tips.cache.insert(path, Some(tip));
    }
}

fn summarize(root: &Path) -> String {
    let start = Instant::now();
    let mut folders = Vec::new();
    let mut files = Vec::new();
    let mut bytes = 0u64;
    let mut count = 0usize;
    let mut complete = true;
    let mut stack = vec![root.to_path_buf()];
    let mut top = true;
    'walk: while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            if top {
                return "Can't read this folder".to_owned();
            }
            continue;
        };
        for de in rd.flatten() {
            count += 1;
            if count > MAX_ITEMS || start.elapsed() > MAX_TIME {
                complete = false;
                break 'walk;
            }
            let Ok(ft) = de.file_type() else { continue };
            if top {
                let name = de.file_name().to_string_lossy().into_owned();
                if ft.is_dir() {
                    folders.push(name);
                } else {
                    files.push(name);
                }
            }
            // Links aren't followed: their targets are counted where they live.
            if ft.is_dir() {
                stack.push(de.path());
            } else if ft.is_file()
                && let Ok(m) = de.metadata()
            {
                bytes += m.len();
            }
        }
        top = false;
    }
    if folders.is_empty() && files.is_empty() {
        return "Empty folder".to_owned();
    }
    let mut lines = vec![format!(
        "Size: {}{}",
        if complete { "" } else { "more than " },
        format_size(bytes)
    )];
    for (label, names) in [("Folders", &mut folders), ("Files", &mut files)] {
        if names.is_empty() {
            continue;
        }
        names.sort_by_key(|n| n.to_lowercase());
        let mut shown = names[..names.len().min(NAMES_SHOWN)].join(", ");
        if names.len() > NAMES_SHOWN {
            shown.push_str(", …");
        }
        lines.push(format!("{label}: {shown}"));
    }
    lines.join("\n")
}
