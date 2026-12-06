//! Git status badges. When a visible folder is inside a Git work tree, `git status` runs in the
//! background (never on the UI thread) and the list shows a letter per changed file, a dot on
//! folders containing changes, dimmed ignored items, and the branch in the status bar. Needs
//! `git` on PATH; without it the feature quietly stays off.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use egui::{Color32, FontId, Pos2, Rect, Ui, Vec2};

use crate::app::Msg;
use crate::theme::{self, Theme};

/// Minimum time between `git status` runs for one repository.
const MIN_REFRESH: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Ignored,
    Conflict,
}

impl GitStatus {
    pub fn letter(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "U",
            Self::Ignored => "I",
            Self::Conflict => "!",
        }
    }

    pub fn color(self, t: &Theme) -> Color32 {
        let (dark, light) = match self {
            Self::Modified => (0xE2C08D, 0x895503),
            Self::Added => (0x81B88B, 0x587C0C),
            Self::Untracked => (0x73C991, 0x007100),
            Self::Deleted | Self::Conflict => (0xE4676B, 0xAD0707),
            Self::Renamed => (0x6CB6FF, 0x0062C4),
            Self::Ignored => return t.faint,
        };
        let v: u32 = if t.dark { dark } else { light };
        Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// Folder roll-up order: conflicts beat changes, which beat untracked files.
    fn rank(self) -> u8 {
        match self {
            Self::Conflict => 3,
            Self::Untracked => 1,
            Self::Ignored => 0,
            _ => 2,
        }
    }

    /// How a folder containing this change is marked.
    fn folder(self) -> Self {
        match self {
            Self::Conflict | Self::Untracked => self,
            _ => Self::Modified,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Repo {
    pub branch: String,
    pub ahead: u32,
    pub behind: u32,
    /// Lower-cased, `/`-separated paths relative to the work tree.
    files: HashMap<String, GitStatus>,
    /// Folders that contain changes.
    dirs: HashMap<String, GitStatus>,
    pub changes: usize,
}

fn key(rel: &str) -> String {
    rel.trim_end_matches('/').to_lowercase()
}

/// Parses `git status --porcelain=v1 -b -z` output.
pub fn parse(out: &str) -> Repo {
    let mut repo = Repo::default();
    let mut parts = out.split('\0');
    while let Some(rec) = parts.next() {
        if let Some(head) = rec.strip_prefix("## ") {
            parse_branch(&mut repo, head);
            continue;
        }
        if rec.len() < 4 {
            continue;
        }
        let (xy, path) = rec.split_at(3);
        let xy = xy.as_bytes();
        let (x, y) = (xy[0], xy[1]);
        if x == b'R' || x == b'C' {
            parts.next(); // the original path
        }
        let st = match (x, y) {
            (b'?', b'?') => GitStatus::Untracked,
            (b'!', b'!') => GitStatus::Ignored,
            (b'U', _) | (_, b'U') | (b'A', b'A') | (b'D', b'D') => GitStatus::Conflict,
            (b'R', _) => GitStatus::Renamed,
            (b'D', _) | (_, b'D') => GitStatus::Deleted,
            (b'A', _) => GitStatus::Added,
            _ => GitStatus::Modified,
        };
        let k = key(path);
        if st != GitStatus::Ignored {
            repo.changes += 1;
            let mut rest = k.as_str();
            while let Some(i) = rest.rfind('/') {
                rest = &rest[..i];
                let f = st.folder();
                let e = repo.dirs.entry(rest.to_owned()).or_insert(f);
                if f.rank() > e.rank() {
                    *e = f;
                }
            }
        }
        repo.files.insert(k, st);
    }
    repo
}

fn parse_branch(repo: &mut Repo, head: &str) {
    let (name, extra) = match head.split_once(" [") {
        Some((n, e)) => (n, e.trim_end_matches(']')),
        None => (head, ""),
    };
    let name = name
        .strip_prefix("No commits yet on ")
        .or_else(|| name.strip_prefix("Initial commit on "))
        .unwrap_or(name);
    repo.branch = match name.split_once("...") {
        Some((b, _)) => b.to_owned(),
        None if name.starts_with("HEAD (no branch)") => "detached HEAD".to_owned(),
        None => name.to_owned(),
    };
    for part in extra.split(", ") {
        if let Some(n) = part.strip_prefix("ahead ") {
            repo.ahead = n.parse().unwrap_or(0);
        } else if let Some(n) = part.strip_prefix("behind ") {
            repo.behind = n.parse().unwrap_or(0);
        }
    }
}

impl Repo {
    /// The status of `rel` (a path relative to the work tree).
    fn status(&self, rel: &str) -> Option<GitStatus> {
        let k = key(rel);
        if let Some(s) = self.files.get(&k).or_else(|| self.dirs.get(&k)) {
            return Some(*s);
        }
        // Inside an untracked or ignored folder, which git reports only once.
        let mut rest = k.as_str();
        while let Some(i) = rest.rfind('/') {
            rest = &rest[..i];
            if let Some(s @ (GitStatus::Untracked | GitStatus::Ignored)) = self.files.get(rest) {
                return Some(*s);
            }
        }
        None
    }
}

/// A repository's status as seen from one folder.
#[derive(Clone, Copy)]
pub struct GitView<'a> {
    root: &'a Path,
    pub repo: &'a Repo,
}

impl GitView<'_> {
    pub fn status(&self, path: &Path) -> Option<GitStatus> {
        let rel = path.strip_prefix(self.root).ok()?;
        let rel = rel.to_string_lossy().replace('\\', "/");
        if rel.is_empty() || rel.eq_ignore_ascii_case(".git") {
            return None;
        }
        self.repo.status(&rel)
    }
}

struct Slot {
    repo: Option<Repo>,
    error: Option<String>,
    pending: bool,
    at: Instant,
    took: Duration,
}

#[derive(Default)]
pub struct Git {
    /// Folder → its work-tree root (or `None` when not in a repository).
    roots: HashMap<PathBuf, Option<PathBuf>>,
    repos: HashMap<PathBuf, Slot>,
    /// `git` isn't installed (or failed to start).
    missing: bool,
}

fn find_root(folder: &Path) -> Option<PathBuf> {
    let s = folder.to_string_lossy();
    // Network shares and WSL are too slow for a status run every few seconds.
    if s.starts_with(r"\\") || lucis_rover_core::path::is_page(folder) {
        return None;
    }
    folder
        .ancestors()
        .find(|a| a.join(".git").exists())
        .map(Path::to_path_buf)
}

fn run_status(root: &Path) -> Result<Repo, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(root)
        .args([
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-b",
            "-z",
            "--ignored=matching",
        ])
        .env("GIT_OPTIONAL_LOCKS", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::platform::process::CREATE_NO_WINDOW);
    }
    let out = cmd.output().map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Ok(parse(&String::from_utf8_lossy(&out.stdout)))
}

impl Git {
    fn root(&mut self, folder: &Path) -> Option<PathBuf> {
        if let Some(r) = self.roots.get(folder) {
            return r.clone();
        }
        let r = find_root(folder);
        self.roots.insert(folder.to_path_buf(), r.clone());
        r
    }

    /// Starts a background status run for `folder`'s repository when it's due.
    pub fn poll(&mut self, folder: &Path, tx: &Sender<Msg>, ctx: &egui::Context) {
        if self.missing {
            return;
        }
        let Some(root) = self.root(folder) else {
            return;
        };
        if let Some(s) = self.repos.get(&root)
            && (s.pending || s.at.elapsed() < MIN_REFRESH.max(s.took * 10))
        {
            return;
        }
        let slot = self.repos.entry(root.clone()).or_insert(Slot {
            repo: None,
            error: None,
            pending: false,
            at: Instant::now(),
            took: Duration::ZERO,
        });
        slot.pending = true;
        let (tx, ctx) = (tx.clone(), ctx.clone());
        std::thread::Builder::new()
            .name("git-status".into())
            .spawn(move || {
                let start = Instant::now();
                let r = run_status(&root);
                if tx.send(Msg::Git(root, r, start.elapsed())).is_ok() {
                    ctx.request_repaint();
                }
            })
            .ok();
    }

    pub fn finished(&mut self, root: PathBuf, r: Result<Repo, String>, took: Duration) {
        if r.as_ref().is_err_and(|e| e.starts_with("git: ")) {
            self.missing = true;
        }
        let slot = self.repos.entry(root).or_insert(Slot {
            repo: None,
            error: None,
            pending: false,
            at: Instant::now(),
            took,
        });
        slot.pending = false;
        slot.at = Instant::now();
        slot.took = took;
        match r {
            Ok(repo) => {
                slot.repo = Some(repo);
                slot.error = None;
            }
            Err(e) => {
                slot.repo = None;
                slot.error = Some(e);
            }
        }
    }

    /// The loaded status for `folder`'s repository, if any.
    pub fn view(&self, folder: &Path) -> Option<GitView<'_>> {
        let root = self.roots.get(folder)?.as_deref()?;
        let repo = self.repos.get(root)?.repo.as_ref()?;
        Some(GitView { root, repo })
    }

    /// Forgets cached roots (a `.git` folder may have been created or removed).
    pub fn forget_roots(&mut self) {
        self.roots.clear();
    }
}

/// Paints a status badge right-aligned at `right`; returns the width used. Folders get a dot,
/// files a letter; ignored items get nothing (their names are dimmed instead).
pub fn badge(ui: &Ui, right: f32, y: f32, st: Option<GitStatus>, is_dir: bool, t: &Theme) -> f32 {
    let Some(st) = st.filter(|s| *s != GitStatus::Ignored) else {
        return 0.0;
    };
    let c = st.color(t);
    if is_dir {
        ui.painter()
            .circle_filled(Pos2::new(right - 4.0, y), 3.0, c.gamma_multiply(0.9));
        return 14.0;
    }
    let r = Rect::from_center_size(Pos2::new(right - 6.0, y), Vec2::new(12.0, 16.0));
    theme::paint_text(
        ui,
        r,
        st.letter(),
        FontId::monospace(t.font - 2.0),
        c,
        false,
    );
    16.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain() {
        let out = "## main...origin/main [ahead 2, behind 1]\0 M src/app.rs\0A  new.rs\0\
                   R  docs/b.md\0docs/a.md\0?? tmp/\0!! target/\0UU lib/x.rs\0 D old.txt\0";
        let r = parse(out);
        assert_eq!((r.branch.as_str(), r.ahead, r.behind), ("main", 2, 1));
        assert_eq!(r.changes, 6);
        assert_eq!(r.status("src/App.rs"), Some(GitStatus::Modified));
        assert_eq!(r.status("src"), Some(GitStatus::Modified));
        assert_eq!(r.status("new.rs"), Some(GitStatus::Added));
        assert_eq!(r.status("docs/b.md"), Some(GitStatus::Renamed));
        assert_eq!(r.status("docs/a.md"), None);
        assert_eq!(r.status("tmp/deep/f.txt"), Some(GitStatus::Untracked));
        assert_eq!(r.status("target/debug/x.exe"), Some(GitStatus::Ignored));
        assert_eq!(r.status("lib"), Some(GitStatus::Conflict));
        assert_eq!(r.status("old.txt"), Some(GitStatus::Deleted));
        assert_eq!(r.status("Cargo.toml"), None);
    }

    #[test]
    fn parses_branch_variants() {
        assert_eq!(parse("## No commits yet on main\0").branch, "main");
        assert_eq!(parse("## HEAD (no branch)\0").branch, "detached HEAD");
        assert_eq!(parse("## dev\0").branch, "dev");
    }
}
