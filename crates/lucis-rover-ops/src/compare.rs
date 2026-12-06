//! Folder compare and sync: walks two folder trees side by side, classifies every entry
//! (same, only on one side, newer on one side, different), plans a sync for a chosen mode
//! and turns the plan into executor [`Step`]s.

use crate::osfs;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

pub use crate::dups::Progress;
use crate::step::Step;

/// FAT/exFAT store times with 2-second precision; closer times count as equal.
const TIME_SLACK: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// Compare the bytes of same-size files instead of trusting their modified times.
    pub content: bool,
    pub include_hidden: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    Same,
    LeftOnly,
    RightOnly,
    LeftNewer,
    RightNewer,
    /// Different contents but no newer side (same time), or a folder holding differences.
    Differ,
    /// A file on one side and a folder on the other.
    Conflict,
}

impl State {
    pub fn is_same(self) -> bool {
        self == State::Same
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Path relative to both roots.
    pub rel: PathBuf,
    pub depth: usize,
    pub left: Option<Meta>,
    pub right: Option<Meta>,
    pub state: State,
}

impl Item {
    pub fn is_dir(&self) -> bool {
        self.left.or(self.right).is_some_and(|m| m.is_dir)
    }

    pub fn name(&self) -> String {
        self.rel
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// Compares `left` and `right` recursively. Items come in tree order (folders first, then
/// files, by name, case-insensitively). Returns `None` when cancelled.
pub fn compare(
    left: &Path,
    right: &Path,
    opts: &Options,
    progress: &Progress,
) -> Option<Vec<Item>> {
    let mut out = Vec::new();
    walk(
        Some(left),
        Some(right),
        Path::new(""),
        0,
        opts,
        progress,
        &mut out,
    )?;
    progress.stage.store(3, Ordering::Relaxed);
    Some(out)
}

/// Appends the entries of one folder pair; returns whether anything below differs.
/// The left and right entry (original name and metadata) for one name.
type Pair = (Option<(String, Meta)>, Option<(String, Meta)>);

fn walk(
    left: Option<&Path>,
    right: Option<&Path>,
    rel: &Path,
    depth: usize,
    opts: &Options,
    progress: &Progress,
    out: &mut Vec<Item>,
) -> Option<bool> {
    if progress.cancel.load(Ordering::Relaxed) {
        return None;
    }
    // Windows names are case-insensitive: pair entries by lower-cased name.
    let mut names: BTreeMap<String, Pair> = BTreeMap::new();
    for (dir, is_left) in [(left, true), (right, false)] {
        let Some(dir) = dir else { continue };
        for (name, meta) in list(dir, opts) {
            progress.files_seen.fetch_add(1, Ordering::Relaxed);
            let slot = names.entry(name.to_lowercase()).or_default();
            if is_left {
                slot.0 = Some((name, meta));
            } else {
                slot.1 = Some((name, meta));
            }
        }
    }
    let mut entries: Vec<_> = names.into_values().collect();
    entries.sort_by_key(|(l, r)| {
        let name = &l.as_ref().or(r.as_ref()).expect("one side").0;
        let dir = [l, r]
            .iter()
            .any(|x| x.as_ref().is_some_and(|x| x.1.is_dir));
        (!dir, name.to_lowercase())
    });

    let mut differs = false;
    for (l, r) in entries {
        let name = &l.as_ref().or(r.as_ref()).expect("one side").0;
        let child = rel.join(name);
        let (lm, rm) = (l.as_ref().map(|x| x.1), r.as_ref().map(|x| x.1));
        let lp = left.map(|d| d.join(name));
        let rp = right.map(|d| d.join(name));
        let at = out.len();
        out.push(Item {
            rel: child.clone(),
            depth,
            left: lm,
            right: rm,
            state: State::Same,
        });
        let state = match (lm, rm) {
            (Some(a), Some(b)) if a.is_dir && b.is_dir => {
                let below = walk(
                    lp.as_deref(),
                    rp.as_deref(),
                    &child,
                    depth + 1,
                    opts,
                    progress,
                    out,
                )?;
                if below { State::Differ } else { State::Same }
            }
            (Some(a), Some(b)) if a.is_dir != b.is_dir => {
                // List the folder side so a mirror can recreate it.
                let (l, r) = if a.is_dir {
                    (lp.as_deref(), None)
                } else {
                    (None, rp.as_deref())
                };
                walk(l, r, &child, depth + 1, opts, progress, out)?;
                State::Conflict
            }
            (Some(a), Some(b)) => files(
                &a,
                &b,
                lp.as_deref().expect("left"),
                rp.as_deref().expect("right"),
                opts,
                progress,
            ),
            (Some(a), None) => {
                if a.is_dir {
                    walk(lp.as_deref(), None, &child, depth + 1, opts, progress, out)?;
                }
                State::LeftOnly
            }
            (None, Some(b)) => {
                if b.is_dir {
                    walk(None, rp.as_deref(), &child, depth + 1, opts, progress, out)?;
                }
                State::RightOnly
            }
            (None, None) => unreachable!("paired from at least one side"),
        };
        out[at].state = state;
        differs |= !state.is_same();
    }
    Some(differs)
}

fn files(a: &Meta, b: &Meta, lp: &Path, rp: &Path, opts: &Options, progress: &Progress) -> State {
    let newer = match (a.modified, b.modified) {
        (Some(x), Some(y)) if x > y + TIME_SLACK => Some(State::LeftNewer),
        (Some(x), Some(y)) if y > x + TIME_SLACK => Some(State::RightNewer),
        _ => None,
    };
    if a.size != b.size {
        return newer.unwrap_or(State::Differ);
    }
    if !opts.content {
        return newer.unwrap_or(State::Same);
    }
    progress
        .bytes_total
        .fetch_add(a.size * 2, Ordering::Relaxed);
    let keep_going = &mut || !progress.cancel.load(Ordering::Relaxed);
    let ha = crate::verify::hash_file(lp, keep_going);
    let hb = crate::verify::hash_file(rp, keep_going);
    progress.bytes_done.fetch_add(a.size * 2, Ordering::Relaxed);
    match (ha, hb) {
        (Ok(x), Ok(y)) if x == y => State::Same,
        _ => newer.unwrap_or(State::Differ),
    }
}

fn list(dir: &Path, opts: &Options) -> Vec<(String, Meta)> {
    let Ok(rd) = osfs::read_dir(dir) else {
        return Vec::new();
    };
    rd.flatten()
        .filter_map(|e| {
            let md = e.metadata().ok()?;
            if !opts.include_hidden && is_hidden(&e.path(), &md) {
                return None;
            }
            // Links and junctions are compared as entries, never followed.
            let link = md.file_type().is_symlink() || is_reparse(&md);
            Some((
                e.file_name().to_string_lossy().into_owned(),
                Meta {
                    is_dir: md.is_dir() && !link,
                    size: if md.is_dir() { 0 } else { md.len() },
                    modified: md.modified().ok(),
                },
            ))
        })
        .collect()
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
    md.file_attributes() & 0x6 != 0
}

#[cfg(not(windows))]
fn is_hidden(path: &Path, _: &fs::Metadata) -> bool {
    path.file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with('.'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    LeftToRight,
    RightToLeft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Copy whatever is missing or newer, in both directions.
    TwoWay,
    /// Copy missing and newer items one way; nothing is deleted.
    Update(Dir),
    /// Make the target an exact copy: replaces differing items and recycles extras.
    Mirror(Dir),
}

impl Mode {
    pub const ALL: [Mode; 4] = [
        Mode::TwoWay,
        Mode::Update(Dir::LeftToRight),
        Mode::Mirror(Dir::LeftToRight),
        Mode::Mirror(Dir::RightToLeft),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Mode::TwoWay => "Two-way (copy newer both ways)",
            Mode::Update(Dir::LeftToRight) => "Update left → right",
            Mode::Update(Dir::RightToLeft) => "Update right → left",
            Mode::Mirror(Dir::LeftToRight) => "Mirror left → right",
            Mode::Mirror(Dir::RightToLeft) => "Mirror right → left",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Mode::TwoWay => {
                "Copies missing and newer files in both directions. Nothing is deleted; \
                 files that differ without a newer side are left alone."
            }
            Mode::Update(_) => {
                "Copies missing and newer files to the other side. Nothing is deleted or \
                 replaced with an older version."
            }
            Mode::Mirror(_) => {
                "Makes the other side an exact copy: copies missing and different files and \
                 moves extra items to the Recycle Bin."
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Copy(Dir),
    /// Recycle the item on the side the direction copies *to*.
    Trash(Dir),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Planned {
    /// Index into the compared items.
    pub item: usize,
    pub action: Action,
}

/// What `mode` does to each item, in tree order. Items under a recycled or skipped folder
/// conflict are left out.
pub fn plan(items: &[Item], mode: Mode) -> Vec<Planned> {
    use State::*;
    let mut out = Vec::new();
    let mut blocked: Option<PathBuf> = None;
    for (i, it) in items.iter().enumerate() {
        if blocked.as_ref().is_some_and(|b| it.rel.starts_with(b)) {
            continue;
        }
        blocked = None;
        let mut push = |action| out.push(Planned { item: i, action });
        match mode {
            Mode::TwoWay | Mode::Update(_) => {
                let (fwd, back) = match mode {
                    Mode::Update(Dir::RightToLeft) => (RightOnly, RightNewer),
                    _ => (LeftOnly, LeftNewer),
                };
                let dir = match mode {
                    Mode::Update(d) => d,
                    _ => Dir::LeftToRight,
                };
                if it.state == fwd || (it.state == back && !it.is_dir()) {
                    push(Action::Copy(dir));
                } else if mode == Mode::TwoWay
                    && (it.state == RightOnly || (it.state == RightNewer && !it.is_dir()))
                {
                    push(Action::Copy(Dir::RightToLeft));
                } else if it.state == Conflict {
                    blocked = Some(it.rel.clone());
                }
            }
            Mode::Mirror(dir) => {
                let (src_only, dst_only) = match dir {
                    Dir::LeftToRight => (LeftOnly, RightOnly),
                    Dir::RightToLeft => (RightOnly, LeftOnly),
                };
                match it.state {
                    s if s == src_only => push(Action::Copy(dir)),
                    s if s == dst_only => {
                        push(Action::Trash(dir));
                        blocked = Some(it.rel.clone());
                    }
                    Conflict => {
                        push(Action::Trash(dir));
                        push(Action::Copy(dir));
                        let dst = match dir {
                            Dir::LeftToRight => it.right,
                            Dir::RightToLeft => it.left,
                        };
                        // A recycled folder takes its contents with it.
                        if dst.is_some_and(|m| m.is_dir) {
                            blocked = Some(it.rel.clone());
                        }
                    }
                    LeftNewer | RightNewer | Differ if !it.is_dir() => push(Action::Copy(dir)),
                    _ => {}
                }
            }
        }
    }
    out
}

/// Executor steps for the enabled planned actions: recycling first, then folders and files
/// in tree order. A disabled folder copy also drops everything planned inside it.
pub fn steps(
    items: &[Item],
    planned: &[Planned],
    enabled: &[bool],
    left: &Path,
    right: &Path,
) -> Vec<Step> {
    let roots = |d: Dir| match d {
        Dir::LeftToRight => (left, right),
        Dir::RightToLeft => (right, left),
    };
    let mut trash: [Vec<PathBuf>; 2] = Default::default();
    let mut copies = Vec::new();
    let mut skipped: Vec<&Path> = Vec::new();
    for (p, &on) in planned.iter().zip(enabled) {
        let it = &items[p.item];
        if skipped.iter().any(|s| it.rel.starts_with(s)) {
            continue;
        }
        if !on {
            if matches!(p.action, Action::Copy(_)) && it.is_dir() {
                skipped.push(&it.rel);
            }
            continue;
        }
        match p.action {
            Action::Trash(d) => {
                trash[d as usize].push(roots(d).1.join(&it.rel));
            }
            Action::Copy(d) => {
                let (src, dst) = roots(d);
                let (src, dst) = (src.join(&it.rel), dst.join(&it.rel));
                let meta = match d {
                    Dir::LeftToRight => it.left,
                    Dir::RightToLeft => it.right,
                };
                if meta.is_some_and(|m| m.is_dir) {
                    copies.push(Step::MkDir(dst));
                } else {
                    let size = meta.map_or(0, |m| m.size);
                    copies.push(Step::Copy { src, dst, size });
                }
            }
        }
    }
    trash
        .into_iter()
        .filter(|t| !t.is_empty())
        .map(Step::Trash)
        .chain(copies)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn set_time(p: &Path, secs_ago: u64) {
        let f = fs::File::options().write(true).open(p).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(secs_ago))
            .unwrap();
    }

    fn setup() -> (TempDir, PathBuf, PathBuf) {
        let t = TempDir::new("compare");
        let (l, r) = (t.path().join("L"), t.path().join("R"));
        for d in [&l, &r] {
            fs::create_dir_all(d.join("both")).unwrap();
            fs::write(d.join("same.txt"), b"x").unwrap();
            set_time(&d.join("same.txt"), 1000);
            fs::write(d.join("both").join("Edit.txt"), b"v1").unwrap();
        }
        set_time(&l.join("both").join("Edit.txt"), 500);
        set_time(&r.join("both").join("edit.txt"), 10);
        fs::create_dir_all(l.join("newdir").join("sub")).unwrap();
        fs::write(l.join("newdir").join("sub").join("f.txt"), b"abc").unwrap();
        fs::write(r.join("extra.txt"), b"e").unwrap();
        fs::write(l.join("clash"), b"file").unwrap();
        fs::create_dir(r.join("clash")).unwrap();
        fs::write(r.join("clash").join("inner.txt"), b"i").unwrap();
        (t, l, r)
    }

    fn states(items: &[Item]) -> Vec<(String, State)> {
        items
            .iter()
            .map(|i| (i.rel.to_string_lossy().replace('\\', "/"), i.state))
            .collect()
    }

    #[test]
    fn classifies_entries() {
        let (_t, l, r) = setup();
        let items = compare(&l, &r, &Options::default(), &Progress::default()).unwrap();
        use State::*;
        assert_eq!(
            states(&items),
            vec![
                ("both".into(), Differ),
                ("both/Edit.txt".into(), RightNewer),
                ("clash".into(), Conflict),
                ("clash/inner.txt".into(), RightOnly),
                ("newdir".into(), LeftOnly),
                ("newdir/sub".into(), LeftOnly),
                ("newdir/sub/f.txt".into(), LeftOnly),
                ("extra.txt".into(), RightOnly),
                ("same.txt".into(), Same),
            ]
        );
        assert_eq!(items[1].depth, 1);
    }

    #[test]
    fn content_mode_sees_equal_bytes() {
        let (_t, l, r) = setup();
        let opts = Options {
            content: true,
            ..Options::default()
        };
        let items = compare(&l, &r, &opts, &Progress::default()).unwrap();
        // Same bytes despite different times.
        assert_eq!(items[1].state, State::Same);
    }

    #[test]
    fn plans_each_mode() {
        let (_t, l, r) = setup();
        let items = compare(&l, &r, &Options::default(), &Progress::default()).unwrap();
        let names = |m| {
            plan(&items, m)
                .iter()
                .map(|p| {
                    (
                        items[p.item].rel.to_string_lossy().replace('\\', "/"),
                        p.action,
                    )
                })
                .collect::<Vec<_>>()
        };
        use Action::*;
        use Dir::*;
        assert_eq!(
            names(Mode::TwoWay),
            vec![
                ("both/Edit.txt".into(), Copy(RightToLeft)),
                ("newdir".into(), Copy(LeftToRight)),
                ("newdir/sub".into(), Copy(LeftToRight)),
                ("newdir/sub/f.txt".into(), Copy(LeftToRight)),
                ("extra.txt".into(), Copy(RightToLeft)),
            ]
        );
        assert_eq!(
            names(Mode::Update(LeftToRight)),
            vec![
                ("newdir".into(), Copy(LeftToRight)),
                ("newdir/sub".into(), Copy(LeftToRight)),
                ("newdir/sub/f.txt".into(), Copy(LeftToRight)),
            ]
        );
        assert_eq!(
            names(Mode::Mirror(LeftToRight)),
            vec![
                ("both/Edit.txt".into(), Copy(LeftToRight)),
                ("clash".into(), Trash(LeftToRight)),
                ("clash".into(), Copy(LeftToRight)),
                ("newdir".into(), Copy(LeftToRight)),
                ("newdir/sub".into(), Copy(LeftToRight)),
                ("newdir/sub/f.txt".into(), Copy(LeftToRight)),
                ("extra.txt".into(), Trash(LeftToRight)),
            ]
        );
    }

    #[test]
    fn steps_put_trash_first_and_honour_disabled_folders() {
        let (_t, l, r) = setup();
        let items = compare(&l, &r, &Options::default(), &Progress::default()).unwrap();
        let planned = plan(&items, Mode::Mirror(Dir::LeftToRight));
        let mut enabled = vec![true; planned.len()];
        let newdir = planned
            .iter()
            .position(|p| items[p.item].rel == Path::new("newdir"))
            .unwrap();
        enabled[newdir] = false;
        let s = steps(&items, &planned, &enabled, &l, &r);
        assert_eq!(
            s[0],
            Step::Trash(vec![r.join("clash"), r.join("extra.txt")])
        );
        assert_eq!(
            s[1..].to_vec(),
            vec![
                Step::Copy {
                    src: l.join("both").join("Edit.txt"),
                    dst: r.join("both").join("Edit.txt"),
                    size: 2
                },
                Step::Copy {
                    src: l.join("clash"),
                    dst: r.join("clash"),
                    size: 4
                },
            ]
        );
    }

    #[test]
    fn cancel_returns_none() {
        let (_t, l, r) = setup();
        let p = Progress::default();
        p.cancel.store(true, Ordering::Relaxed);
        assert!(compare(&l, &r, &Options::default(), &p).is_none());
    }
}
