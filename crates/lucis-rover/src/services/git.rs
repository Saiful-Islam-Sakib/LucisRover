//! Git status badges. When a visible folder is inside a Git work tree, `git status` runs in the
//! background (never on the UI thread) and the list shows a letter per changed file, a dot on
//! folders containing changes, dimmed ignored items, and the branch in the status bar. Needs
//! `git` on PATH; status failures are reported without blocking the file list.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use egui::{Color32, Ui};

use super::{
    listing_changes::{ListingRevisions, PaneListing},
    operation_changes::Changes,
    tasks::{CancelToken, LatestQuery, Wake},
};
use crate::platform::process::{self, RunError};
use crate::theme::Theme;

/// Minimum time between `git status` runs for one repository.
const MIN_REFRESH: Duration = Duration::from_secs(3);
const MAX_LIVE: usize = 2;
const STATUS_TIMEOUT: Duration = Duration::from_secs(30);

mod discovery;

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

struct StatusRead {
    result: Result<Repo, String>,
    took: Duration,
    executable_epoch: CancelToken,
}

#[derive(Default)]
struct Slot {
    repo: Option<Repo>,
    error: Option<String>,
    query: LatestQuery<StatusRead>,
    wanted: bool,
    at: Option<Instant>,
    took: Duration,
}

impl Slot {
    fn fail(&mut self, message: String) -> bool {
        let changed = self.error.as_deref() != Some(message.as_str());
        self.repo = None;
        self.error = Some(message);
        self.at = Some(Instant::now());
        changed
    }
}

#[derive(Default)]
pub struct Git {
    roots: HashMap<PathBuf, discovery::RootSlot>,
    repos: HashMap<PathBuf, Slot>,
    /// `git` isn't installed (or failed to start).
    missing: bool,
    executable_epoch: CancelToken,
    observed: ListingRevisions,
}

fn run_status(root: &Path, cancel: &CancelToken) -> Result<Repo, String> {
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
    let out = process::capture(
        &mut cmd,
        STATUS_TIMEOUT,
        Some(cancel.flag()),
        process::MAX_OUTPUT,
    )
    .map_err(|error| match error {
        RunError::Start { .. } => format!("git: {error}"),
        error => error.to_string(),
    })?;
    if !out.status.success() {
        let error = out.stderr.trim();
        return Err(if error.is_empty() {
            format!("git status failed: {}.", out.status)
        } else {
            error.to_owned()
        });
    }
    Ok(parse(&out.stdout))
}

impl Git {
    fn defer(&self, wake: &Wake) -> bool {
        let live = self
            .repos
            .values()
            .filter(|slot| slot.query.is_busy())
            .count()
            + self.roots.values().filter(|slot| slot.is_busy()).count();
        if live < MAX_LIVE {
            return false;
        }
        wake.request_after(Duration::from_millis(150));
        true
    }

    pub fn begin_frame(&mut self) -> Vec<String> {
        let mut notices = Vec::new();
        for (folder, slot) in &mut self.roots {
            notices.extend(slot.begin_frame(folder));
        }
        for (root, slot) in &mut self.repos {
            slot.wanted = false;
            let update = slot.query.poll();
            if let Some(error) = update.retired_error {
                notices.push(format!(
                    "A retired Git status request for {} failed: {error}",
                    root.display()
                ));
            }
            if let Some(result) = update.value {
                let (result, current_executable) = match result {
                    Ok(read) => {
                        slot.took = read.took;
                        (read.result, !read.executable_epoch.is_cancelled())
                    }
                    Err(error) => (Err(error.to_string()), false),
                };
                slot.at = Some(Instant::now());
                match result {
                    Ok(repo) => {
                        slot.repo = Some(repo);
                        slot.error = None;
                    }
                    Err(error) => {
                        if current_executable && error.starts_with("git: ") {
                            self.missing = true;
                        }
                        let message =
                            format!("Couldn't read Git status for {}: {error}", root.display());
                        if slot.fail(message.clone()) {
                            notices.push(message);
                        }
                    }
                }
            }
        }
        notices
    }

    /// Starts a background status run for a visible repository when it's due.
    pub fn request(&mut self, folder: &Path, wake: &Wake) -> Result<(), String> {
        if self.missing {
            return Ok(());
        }
        let Some(root) = self.lookup(folder, wake)? else {
            return Ok(());
        };
        let path = root.clone();
        self.request_using(root, wake, move |cancel| run_status(&path, cancel))
    }

    fn request_using(
        &mut self,
        root: PathBuf,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Result<Repo, String> + Send + 'static,
    ) -> Result<(), String> {
        if self.missing {
            return Ok(());
        }
        if let Some(slot) = self.repos.get_mut(&root) {
            slot.wanted = true;
            if slot.query.is_busy()
                || slot
                    .at
                    .is_some_and(|at| at.elapsed() < MIN_REFRESH.max(slot.took * 10))
            {
                return Ok(());
            }
        }
        if self.defer(wake) {
            return Ok(());
        }
        let slot = self.repos.entry(root.clone()).or_default();
        slot.wanted = true;
        let executable_epoch = self.executable_epoch.clone();
        slot.query
            .request("git-status", wake, move |cancel| {
                let start = Instant::now();
                let result = work(cancel);
                StatusRead {
                    result,
                    took: start.elapsed(),
                    executable_epoch,
                }
            })
            .map_err(|error| {
                let message = format!("Couldn't read Git status for {}: {error}", root.display());
                slot.fail(message.clone());
                message
            })
    }

    pub fn end_frame(&mut self) {
        for slot in self.roots.values_mut() {
            slot.end_frame();
        }
        for slot in self.repos.values_mut() {
            if !slot.wanted {
                slot.query.cancel();
            }
        }
    }

    /// The loaded status for `folder`'s repository, if any.
    pub fn view(&self, folder: &Path) -> Option<GitView<'_>> {
        let root = self.roots.get(folder)?.root()?;
        let repo = self.repos.get(root)?.repo.as_ref()?;
        Some(GitView { root, repo })
    }

    pub fn error(&self, folder: &Path) -> Option<&str> {
        let discovery = self.roots.get(folder)?;
        discovery
            .error()
            .or_else(|| self.repos.get(discovery.root()?)?.error.as_deref())
    }

    pub fn observe<'a>(&mut self, panes: impl IntoIterator<Item = &'a PaneListing>) {
        let changed = self.observed.update(panes);
        self.invalidate_related(&changed);
    }

    pub fn refresh(&mut self, folder: &Path) {
        // Older unrelated reads must not disable this explicit executable retry.
        self.executable_epoch.cancel();
        self.executable_epoch = CancelToken::default();
        self.missing = false;
        let mut changes = Changes::default();
        changes.include(folder);
        self.invalidate_related(&changes);
    }

    fn invalidate_related(&mut self, changes: &Changes) {
        if changes.paths().next().is_none() {
            return;
        }
        for (folder, slot) in &mut self.roots {
            if changes.affects(folder) {
                slot.invalidate();
            }
        }
        for (root, slot) in &mut self.repos {
            if changes.affects(root) {
                slot.query.cancel();
                slot.at = None;
                slot.error = None;
            }
        }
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
        return crate::ui::widgets::badge_dot(ui, right, y, 3.0, c.gamma_multiply(0.9));
    }
    crate::ui::widgets::letter_badge(ui, right, y, st.letter(), c, t)
}

#[cfg(test)]
mod tests;
