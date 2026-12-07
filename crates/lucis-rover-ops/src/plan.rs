use crate::osfs;
use crate::{
    exec::Control,
    names::{UniqueStyle, is_within, same_path, unique_path},
    platform::Platform,
    step::Step,
};
use lucis_rover_core::error::FsError;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Copy,
    Move,
}

/// Something the user should know before the operation starts.
#[derive(Debug, Clone)]
pub enum Problem {
    /// A folder can't be copied or moved into itself.
    IntoItself(PathBuf),
    /// Moving an item to the folder it's already in does nothing.
    AlreadyThere(PathBuf),
    /// A whole drive can't be copied as one item.
    DriveRoot(PathBuf),
    /// A source or one of its subfolders couldn't be read; those items are left out.
    Unreadable(FsError),
}

impl Problem {
    pub fn message(&self) -> String {
        let name = |p: &Path| display_name(p);
        match self {
            Problem::IntoItself(p) => {
                format!("\"{}\" can't go into itself — skipped.", name(p))
            }
            Problem::AlreadyThere(p) => format!("\"{}\" is already in this folder.", name(p)),
            Problem::DriveRoot(p) => format!(
                "{} is a whole drive; open it and select its contents instead.",
                p.display()
            ),
            Problem::Unreadable(e) => format!(
                "\"{}\" can't be read because {} — it will be left out.",
                e.path.display(),
                e.reason()
            ),
        }
    }
}

/// The dry-run result: every step, totals, conflicts and problems, computed before anything runs.
#[derive(Debug, Clone)]
pub struct Plan {
    pub kind: Kind,
    pub dest: PathBuf,
    pub steps: Vec<Step>,
    pub files: u64,
    pub dirs: u64,
    /// Size of all files involved.
    pub bytes: u64,
    /// Bytes that must be written at the destination (0 for same-drive moves).
    pub write_bytes: u64,
    /// (source, existing destination) pairs known at planning time.
    pub conflicts: Vec<(PathBuf, PathBuf)>,
    pub problems: Vec<Problem>,
    pub free_space: Option<u64>,
}

impl Plan {
    /// How many bytes are missing at the destination, if the operation can't fit.
    pub fn space_short(&self) -> Option<u64> {
        self.free_space
            .and_then(|free| self.write_bytes.checked_sub(free))
            .filter(|&short| short > 0)
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Whether the user should see the preview before starting.
    pub fn needs_review(&self) -> bool {
        !self.conflicts.is_empty() || self.space_short().is_some() || self.is_empty()
    }
}

/// Builds the plan for copying or moving `sources` into the folder `dest`.
pub fn plan(
    kind: Kind,
    sources: &[PathBuf],
    dest: &Path,
    platform: &dyn Platform,
    control: &Control,
) -> Plan {
    let mut p = Planner {
        kind,
        control,
        plan: Plan {
            kind,
            dest: dest.to_path_buf(),
            steps: Vec::new(),
            files: 0,
            dirs: 0,
            bytes: 0,
            write_bytes: 0,
            conflicts: Vec::new(),
            problems: Vec::new(),
            free_space: None,
        },
    };
    let dest_volume = platform.volume_id(dest);
    for src in sources {
        if control.is_cancelled() {
            break;
        }
        let meta = match osfs::symlink_metadata(src) {
            Ok(m) => m,
            Err(e) => {
                p.plan
                    .problems
                    .push(Problem::Unreadable(FsError::from_io(src, &e)));
                continue;
            }
        };
        let Some(name) = src.file_name() else {
            p.plan.problems.push(Problem::DriveRoot(src.clone()));
            continue;
        };
        let is_dir = meta.is_dir();
        if is_dir && is_within(dest, src) {
            p.plan.problems.push(Problem::IntoItself(src.clone()));
            continue;
        }
        let in_dest = src.parent().is_some_and(|parent| same_path(parent, dest));
        match kind {
            Kind::Move if in_dest => p.plan.problems.push(Problem::AlreadyThere(src.clone())),
            Kind::Copy if in_dest => {
                let dst = unique_path(dest, name, is_dir, UniqueStyle::Copy);
                p.walk(src, dst, &meta, true);
            }
            Kind::Move if dest_volume.is_some() && platform.volume_id(src) == dest_volume => {
                p.fast_move(src, dest.join(name), &meta);
            }
            _ => p.walk(src, dest.join(name), &meta, false),
        }
    }
    if p.plan.write_bytes > 0 {
        p.plan.free_space = platform.free_space(dest);
    }
    p.plan
}

/// Steps to copy or move the tree at `src` to `dst` (used when a rename turns out to cross drives).
pub(crate) fn walk_steps(kind: Kind, src: &Path, dst: &Path, control: &Control) -> Vec<Step> {
    let mut p = Planner {
        kind,
        control,
        plan: Plan {
            kind,
            dest: dst.to_path_buf(),
            steps: Vec::new(),
            files: 0,
            dirs: 0,
            bytes: 0,
            write_bytes: 0,
            conflicts: Vec::new(),
            problems: Vec::new(),
            free_space: None,
        },
    };
    if let Ok(meta) = osfs::symlink_metadata(src) {
        p.walk(src, dst.to_path_buf(), &meta, false);
    }
    p.plan.steps
}

struct Planner<'a> {
    kind: Kind,
    control: &'a Control,
    plan: Plan,
}

impl Planner<'_> {
    /// Same-drive move: one rename per item, merging into folders that already exist.
    fn fast_move(&mut self, src: &Path, dst: PathBuf, meta: &fs::Metadata) {
        self.control.count_planned();
        let is_dir = meta.is_dir();
        let size = if is_dir { 0 } else { meta.len() };
        match osfs::symlink_metadata(&dst) {
            Ok(existing) if !same_path(src, &dst) => {
                if is_dir && existing.is_dir() {
                    for (child, child_meta) in self.children(src) {
                        let name = child.file_name().expect("child has a name").to_owned();
                        self.fast_move(&child, dst.join(name), &child_meta);
                    }
                    self.plan
                        .steps
                        .push(Step::RemoveDirIfEmpty(src.to_path_buf()));
                    return;
                }
                self.plan.conflicts.push((src.to_path_buf(), dst.clone()));
            }
            _ => {}
        }
        if is_dir {
            self.plan.dirs += 1;
        } else {
            self.plan.files += 1;
            self.plan.bytes += size;
        }
        self.plan.steps.push(Step::Move {
            src: src.to_path_buf(),
            dst,
            size,
        });
    }

    /// Item-by-item copy (or cross-drive move). `dst_parent_new` means the destination folder
    /// is being created by this plan, so nothing inside it can conflict.
    fn walk(&mut self, src: &Path, dst: PathBuf, meta: &fs::Metadata, dst_parent_new: bool) {
        if self.control.is_cancelled() {
            return;
        }
        self.control.count_planned();
        let exists = !dst_parent_new && osfs::symlink_metadata(&dst).is_ok();
        if meta.file_type().is_symlink() {
            if exists {
                self.plan.conflicts.push((src.to_path_buf(), dst.clone()));
            }
            self.plan.files += 1;
            self.plan.steps.push(match self.kind {
                Kind::Copy => Step::Link {
                    src: src.to_path_buf(),
                    dst,
                },
                Kind::Move => Step::Move {
                    src: src.to_path_buf(),
                    dst,
                    size: 0,
                },
            });
            return;
        }
        if meta.is_dir() {
            self.plan.dirs += 1;
            self.plan.steps.push(Step::MkDir(dst.clone()));
            for (child, child_meta) in self.children(src) {
                let name = child.file_name().expect("child has a name").to_owned();
                self.walk(&child, dst.join(name), &child_meta, !exists);
            }
            if self.kind == Kind::Move {
                self.plan
                    .steps
                    .push(Step::RemoveDirIfEmpty(src.to_path_buf()));
            }
            return;
        }
        if exists {
            self.plan.conflicts.push((src.to_path_buf(), dst.clone()));
        }
        let size = meta.len();
        self.plan.files += 1;
        self.plan.bytes += size;
        self.plan.write_bytes += size;
        let src = src.to_path_buf();
        self.plan.steps.push(match self.kind {
            Kind::Copy => Step::Copy { src, dst, size },
            Kind::Move => Step::Move { src, dst, size },
        });
    }

    fn children(&mut self, dir: &Path) -> Vec<(PathBuf, fs::Metadata)> {
        let mut out = Vec::new();
        match osfs::read_dir(dir) {
            Ok(rd) => {
                for entry in rd {
                    match entry.and_then(|e| Ok((e.path(), e.metadata()?))) {
                        Ok(item) => out.push(item),
                        Err(e) => self
                            .plan
                            .problems
                            .push(Problem::Unreadable(FsError::from_io(dir, &e))),
                    }
                }
            }
            Err(e) => self
                .plan
                .problems
                .push(Problem::Unreadable(FsError::from_io(dir, &e))),
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

pub fn display_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{platform::StdPlatform, testutil::TempDir};

    fn tree(root: &Path) {
        fs::create_dir_all(root.join("src/docs/deep")).unwrap();
        fs::write(root.join("src/a.txt"), "aaaa").unwrap();
        fs::write(root.join("src/docs/b.txt"), "bb").unwrap();
        fs::write(root.join("src/docs/deep/c.txt"), "c").unwrap();
        fs::create_dir_all(root.join("dst")).unwrap();
    }

    #[test]
    fn plans_a_copy_with_totals() {
        let t = TempDir::new("plan-copy");
        tree(t.path());
        let p = plan(
            Kind::Copy,
            &[t.path().join("src")],
            &t.path().join("dst"),
            &StdPlatform,
            &Control::default(),
        );
        assert_eq!((p.files, p.dirs, p.bytes, p.write_bytes), (3, 3, 7, 7));
        assert!(p.conflicts.is_empty() && p.problems.is_empty());
        assert_eq!(p.steps[0], Step::MkDir(t.path().join("dst/src")));
    }

    #[test]
    fn finds_conflicts_and_self_moves() {
        let t = TempDir::new("plan-conflict");
        tree(t.path());
        fs::create_dir_all(t.path().join("dst/src/docs")).unwrap();
        fs::write(t.path().join("dst/src/docs/b.txt"), "old").unwrap();
        let p = plan(
            Kind::Copy,
            &[t.path().join("src")],
            &t.path().join("dst"),
            &StdPlatform,
            &Control::default(),
        );
        assert_eq!(p.conflicts.len(), 1);
        assert!(p.needs_review());

        let p = plan(
            Kind::Move,
            &[t.path().join("src")],
            &t.path().join("src/docs"),
            &StdPlatform,
            &Control::default(),
        );
        assert!(matches!(p.problems[..], [Problem::IntoItself(_)]));
        assert!(p.is_empty());
    }

    #[test]
    fn same_drive_move_is_one_rename_unless_merging() {
        let t = TempDir::new("plan-move");
        tree(t.path());
        let p = plan(
            Kind::Move,
            &[t.path().join("src")],
            &t.path().join("dst"),
            &StdPlatform,
            &Control::default(),
        );
        assert_eq!(p.steps.len(), 1);
        assert_eq!(p.write_bytes, 0);

        fs::create_dir_all(t.path().join("dst/src")).unwrap();
        let p = plan(
            Kind::Move,
            &[t.path().join("src")],
            &t.path().join("dst"),
            &StdPlatform,
            &Control::default(),
        );
        // a.txt and docs are renamed into the existing folder, then the emptied source is removed.
        assert_eq!(p.steps.len(), 3);
        assert_eq!(
            p.steps.last(),
            Some(&Step::RemoveDirIfEmpty(t.path().join("src")))
        );
    }

    #[test]
    fn copy_into_same_folder_makes_a_copy() {
        let t = TempDir::new("plan-dup");
        tree(t.path());
        let p = plan(
            Kind::Copy,
            &[t.path().join("src/a.txt")],
            &t.path().join("src"),
            &StdPlatform,
            &Control::default(),
        );
        assert!(matches!(&p.steps[..], [Step::Copy { dst, .. }] if dst.ends_with("a - Copy.txt")));
    }
}
