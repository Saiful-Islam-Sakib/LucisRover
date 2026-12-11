use crate::osfs;
use crate::{
    exec::Control,
    names::{UniqueStyle, is_within, same_entry, unique_path},
    platform::{Platform, is_dir_link},
    step::{OwnedFile, Step},
};
use lucis_rover_core::error::FsError;
use lucis_rover_platform::fs::FileReference;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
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

pub(crate) struct MoveSource {
    pub path: PathBuf,
    pub reference: FileReference,
    pub metadata: fs::Metadata,
}

impl MoveSource {
    pub fn open(path: &Path) -> Result<Self, FsError> {
        let reference =
            FileReference::open(path).map_err(|error| FsError::from_io(path, &error))?;
        Self::from_reference(path.to_path_buf(), reference)
    }

    fn from_reference(path: PathBuf, reference: FileReference) -> Result<Self, FsError> {
        let metadata = reference
            .metadata()
            .map_err(|error| FsError::from_io(&path, &error))?;
        Ok(Self {
            path,
            reference,
            metadata,
        })
    }

    pub fn owned(&self) -> OwnedFile {
        OwnedFile {
            path: self.path.clone(),
            identity: self.reference.identity(),
        }
    }

    /// Pins enumeration while retaining only traversal-depth handles, not every child's handle.
    pub fn for_each_child(
        &self,
        control: &Control,
        mut visit: impl FnMut(Self),
    ) -> Result<(), FsError> {
        let _lease = self
            .reference
            .pin_path(&self.path)
            .map_err(|error| FsError::from_io(&self.path, &error))?;
        let entries =
            osfs::read_dir(&self.path).map_err(|error| FsError::from_io(&self.path, &error))?;
        let mut names = Vec::new();
        for entry in entries {
            if !control.checkpoint() {
                return Err(cancelled_move(&self.path));
            }
            let entry = entry.map_err(|error| FsError::from_io(&self.path, &error))?;
            names.push(entry.file_name());
        }
        names.sort();
        for name in names {
            if !control.checkpoint() {
                return Err(cancelled_move(&self.path));
            }
            let path = self.path.join(&name);
            let reference = self
                .reference
                .open_child_entry(&name)
                .map_err(|error| FsError::from_io(&path, &error))?;
            visit(Self::from_reference(path, reference)?);
        }
        Ok(())
    }
}

fn cancelled_move(path: &Path) -> FsError {
    FsError::from_io(
        path,
        &io::Error::new(
            io::ErrorKind::Interrupted,
            "Directory move planning was cancelled",
        ),
    )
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
        let move_source = match kind {
            Kind::Copy => None,
            Kind::Move => match MoveSource::open(src) {
                Ok(source) => Some(source),
                Err(error) => {
                    p.plan.problems.push(Problem::Unreadable(error));
                    continue;
                }
            },
        };
        let meta = match &move_source {
            Some(source) => source.metadata.clone(),
            None => match osfs::symlink_metadata(src) {
                Ok(metadata) => metadata,
                Err(error) => {
                    p.plan
                        .problems
                        .push(Problem::Unreadable(FsError::from_io(src, &error)));
                    continue;
                }
            },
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
        let in_dest = src.parent().is_some_and(|parent| same_entry(parent, dest));
        match move_source {
            Some(_) if in_dest => p.plan.problems.push(Problem::AlreadyThere(src.clone())),
            Some(source) => {
                if dest_volume.is_some() && platform.volume_id(src) == dest_volume {
                    p.fast_move(&source, dest.join(name));
                } else {
                    p.walk_move(&source, dest.join(name), false);
                }
            }
            None if in_dest => {
                let dst = unique_path(dest, name, is_dir, UniqueStyle::Copy);
                p.walk_copy(src, dst, &meta, true);
            }
            None => p.walk_copy(src, dest.join(name), &meta, false),
        }
    }
    if p.plan.write_bytes > 0 {
        p.plan.free_space = platform.free_space(dest);
    }
    p.plan
}

/// Plans a cross-volume fallback using the already confirmed source object.
pub(crate) fn walk_move_steps(
    source: &MoveSource,
    dst: &Path,
    control: &Control,
) -> Result<Vec<Step>, FsError> {
    let kind = Kind::Move;
    let mut p = Planner {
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
    p.walk_move(source, dst.to_path_buf(), false);
    if control.is_cancelled() {
        return Err(cancelled_move(&source.path));
    }
    match p.plan.problems.into_iter().next() {
        None => Ok(p.plan.steps),
        Some(Problem::Unreadable(error)) => Err(error),
        Some(problem) => Err(FsError::from_io(
            &source.path,
            &io::Error::other(problem.message()),
        )),
    }
}

struct Planner<'a> {
    control: &'a Control,
    plan: Plan,
}

impl Planner<'_> {
    fn move_error(&mut self, error: FsError) {
        if !self.control.is_cancelled() {
            self.plan.problems.push(Problem::Unreadable(error));
        }
    }

    /// Same-drive move: one rename per item, merging into folders that already exist.
    fn fast_move(&mut self, source: &MoveSource, dst: PathBuf) {
        if self.control.is_cancelled() {
            return;
        }
        self.control.count_planned();
        let src = &source.path;
        let meta = &source.metadata;
        let is_dir = meta.is_dir();
        let size = if is_dir { 0 } else { meta.len() };
        match osfs::symlink_metadata(&dst) {
            Ok(existing) if !same_entry(src, &dst) => {
                if is_dir && !is_dir_link(meta) && existing.is_dir() {
                    if let Err(error) = source.for_each_child(self.control, |child| {
                        let name = child.path.file_name().expect("child has a name").to_owned();
                        self.fast_move(&child, dst.join(name));
                    }) {
                        self.move_error(error);
                        return;
                    }
                    self.plan
                        .steps
                        .push(Step::RemoveDirOwnedIfEmpty(source.owned()));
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
        self.plan.steps.push(Step::MoveOwned {
            src: source.owned(),
            dst,
            size,
        });
    }

    fn walk_move(&mut self, source: &MoveSource, dst: PathBuf, dst_parent_new: bool) {
        if self.control.is_cancelled() {
            return;
        }
        self.control.count_planned();
        let meta = &source.metadata;
        let exists = !dst_parent_new && osfs::symlink_metadata(&dst).is_ok();
        if meta.is_dir() && !is_dir_link(meta) {
            self.plan.dirs += 1;
            self.plan.steps.push(Step::MkDir(dst.clone()));
            if let Err(error) = source.for_each_child(self.control, |child| {
                let name = child.path.file_name().expect("child has a name").to_owned();
                self.walk_move(&child, dst.join(name), !exists);
            }) {
                self.move_error(error);
                return;
            }
            self.plan
                .steps
                .push(Step::RemoveDirOwnedIfEmpty(source.owned()));
            return;
        }
        if exists {
            self.plan.conflicts.push((source.path.clone(), dst.clone()));
        }
        let size = if meta.file_type().is_symlink() || is_dir_link(meta) {
            0
        } else {
            meta.len()
        };
        self.plan.files += 1;
        self.plan.bytes += size;
        self.plan.write_bytes += size;
        self.plan.steps.push(Step::MoveOwned {
            src: source.owned(),
            dst,
            size,
        });
    }

    /// Item-by-item copy. New destination parents cannot contain existing conflicts.
    fn walk_copy(&mut self, src: &Path, dst: PathBuf, meta: &fs::Metadata, dst_parent_new: bool) {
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
            self.plan.steps.push(Step::Link {
                src: src.to_path_buf(),
                dst,
            });
            return;
        }
        if meta.is_dir() {
            self.plan.dirs += 1;
            self.plan.steps.push(Step::MkDir(dst.clone()));
            for (child, child_meta) in self.children(src) {
                let name = child.file_name().expect("child has a name").to_owned();
                self.walk_copy(&child, dst.join(name), &child_meta, !exists);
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
        self.plan.steps.push(Step::Copy {
            src: src.to_path_buf(),
            dst,
            size,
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
            Some(&Step::RemoveDirOwnedIfEmpty(OwnedFile {
                path: t.path().join("src"),
                identity: FileReference::open(&t.path().join("src"))
                    .unwrap()
                    .identity(),
            }))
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
