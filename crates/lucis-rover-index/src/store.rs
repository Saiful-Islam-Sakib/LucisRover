//! The index table: one fixed-size record per file or folder, names in a shared string arena,
//! and parent / first-child / next-sibling links so paths and folder contents need no hash maps.
//!
//! Records are never moved, only marked deleted, so ids handed out by [`Index::search`] stay
//! valid while the index is updated. A record is gone if it or any ancestor is deleted.

use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::query::{Item, Query};

pub const NONE: u32 = u32::MAX;
pub const UNKNOWN_SIZE: u64 = u64::MAX;

pub const F_DIR: u16 = 1;
pub const F_HIDDEN: u16 = 2;
pub const F_SYSTEM: u16 = 4;
pub const F_DELETED: u16 = 8;
/// Junctions and symlinks: listed, but never followed while walking.
pub const F_REPARSE: u16 = 16;

#[derive(Clone, Copy, Debug)]
pub struct Rec {
    pub parent: u32,
    first_child: u32,
    next_sibling: u32,
    name_off: u32,
    name_len: u16,
    pub flags: u16,
    pub size: u64,
    /// Seconds since 1970; 0 = unknown.
    pub mtime: u32,
    pub ctime: u32,
}

impl Rec {
    pub(crate) const BYTES: usize = 40;

    pub(crate) fn name_end(&self) -> usize {
        self.name_off as usize + self.name_len as usize
    }

    pub(crate) fn to_bytes(self) -> [u8; Self::BYTES] {
        let mut b = [0; Self::BYTES];
        b[0..4].copy_from_slice(&self.parent.to_le_bytes());
        b[4..8].copy_from_slice(&self.first_child.to_le_bytes());
        b[8..12].copy_from_slice(&self.next_sibling.to_le_bytes());
        b[12..16].copy_from_slice(&self.name_off.to_le_bytes());
        b[16..18].copy_from_slice(&self.name_len.to_le_bytes());
        b[18..20].copy_from_slice(&self.flags.to_le_bytes());
        b[20..28].copy_from_slice(&self.size.to_le_bytes());
        b[28..32].copy_from_slice(&self.mtime.to_le_bytes());
        b[32..36].copy_from_slice(&self.ctime.to_le_bytes());
        b
    }

    pub(crate) fn from_bytes(b: &[u8; Self::BYTES]) -> Self {
        let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let u16_at = |i: usize| u16::from_le_bytes(b[i..i + 2].try_into().unwrap());
        Rec {
            parent: u32_at(0),
            first_child: u32_at(4),
            next_sibling: u32_at(8),
            name_off: u32_at(12),
            name_len: u16_at(16),
            flags: u16_at(18),
            size: u64::from_le_bytes(b[20..28].try_into().unwrap()),
            mtime: u32_at(28),
            ctime: u32_at(32),
        }
    }
}

impl Index {
    pub(crate) fn from_parts(recs: Vec<Rec>, names: String, roots: Vec<u32>) -> Self {
        let n = recs.len();
        let links_ok = recs.iter().all(|r| {
            [r.first_child, r.next_sibling]
                .iter()
                .all(|&l| l == NONE || (l as usize) < n)
        });
        let deleted = recs.iter().filter(|r| r.flags & F_DELETED != 0).count();
        if !links_ok {
            return Self::default();
        }
        Self {
            recs,
            names,
            roots,
            deleted,
        }
    }
}

/// Metadata of one directory entry, as read from disk.
#[derive(Clone, Debug)]
pub struct FsEntry {
    pub name: String,
    pub flags: u16,
    pub size: u64,
    pub mtime: u32,
    pub ctime: u32,
}

#[derive(Default)]
pub struct Index {
    pub(crate) recs: Vec<Rec>,
    pub(crate) names: String,
    pub(crate) roots: Vec<u32>,
    deleted: usize,
}

/// What to show: hidden items, and protected operating system files (hidden + system).
#[derive(Clone, Copy, Debug, Default)]
pub struct Visibility {
    pub hidden: bool,
    pub protected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Path,
    Size,
    Modified,
}

impl Index {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records ever added, including deleted ones.
    pub fn len(&self) -> usize {
        self.recs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.recs.is_empty()
    }

    /// Approximate number of live items.
    pub fn live(&self) -> usize {
        self.recs.len() - self.deleted
    }

    pub fn roots(&self) -> &[u32] {
        &self.roots
    }

    pub fn rec(&self, i: u32) -> &Rec {
        &self.recs[i as usize]
    }

    pub fn name(&self, i: u32) -> &str {
        let r = &self.recs[i as usize];
        &self.names[r.name_off as usize..r.name_off as usize + r.name_len as usize]
    }

    pub fn is_dir(&self, i: u32) -> bool {
        self.recs[i as usize].flags & F_DIR != 0
    }

    /// A drive root such as `C:`.
    pub fn add_root(&mut self, name: &str) -> u32 {
        if let Some(&r) = self
            .roots
            .iter()
            .find(|&&r| self.name(r).eq_ignore_ascii_case(name))
        {
            return r;
        }
        let i = self.push(name, F_DIR, 0, 0, 0);
        self.roots.push(i);
        i
    }

    fn push(&mut self, name: &str, flags: u16, size: u64, mtime: u32, ctime: u32) -> u32 {
        let name = &name[..floor_boundary(name, u16::MAX as usize)];
        let i = self.recs.len() as u32;
        self.recs.push(Rec {
            parent: NONE,
            first_child: NONE,
            next_sibling: NONE,
            name_off: self.names.len() as u32,
            name_len: name.len() as u16,
            flags,
            size,
            mtime,
            ctime,
        });
        self.names.push_str(name);
        i
    }

    /// Adds a record without a parent yet (for MFT enumeration, where parents may come later).
    pub fn add_unlinked(&mut self, e: &FsEntry) -> u32 {
        self.push(&e.name, e.flags, e.size, e.mtime, e.ctime)
    }

    pub fn link(&mut self, child: u32, parent: u32) {
        let first = self.recs[parent as usize].first_child;
        let c = &mut self.recs[child as usize];
        c.parent = parent;
        c.next_sibling = first;
        self.recs[parent as usize].first_child = child;
    }

    pub fn add(&mut self, parent: u32, e: &FsEntry) -> u32 {
        let i = self.add_unlinked(e);
        self.link(i, parent);
        i
    }

    pub fn delete(&mut self, i: u32) {
        let r = &mut self.recs[i as usize];
        if r.flags & F_DELETED == 0 {
            r.flags |= F_DELETED;
            self.deleted += 1;
        }
    }

    /// Children of `i`, including deleted ones.
    pub fn children(&self, i: u32) -> impl Iterator<Item = u32> + '_ {
        let mut c = self.recs[i as usize].first_child;
        std::iter::from_fn(move || {
            (c != NONE).then(|| {
                let cur = c;
                c = self.recs[cur as usize].next_sibling;
                cur
            })
        })
    }

    /// Not deleted, and no ancestor deleted.
    pub fn is_live(&self, mut i: u32) -> bool {
        loop {
            let r = &self.recs[i as usize];
            if r.flags & F_DELETED != 0 {
                return false;
            }
            if r.parent == NONE {
                return self.roots.contains(&i);
            }
            i = r.parent;
        }
    }

    /// Writes the full path of `i` into `buf` (cleared first).
    pub fn path_into(&self, i: u32, buf: &mut String) {
        buf.clear();
        let mut chain = Vec::with_capacity(16);
        let mut cur = i;
        while cur != NONE {
            chain.push(cur);
            cur = self.recs[cur as usize].parent;
        }
        for (k, &c) in chain.iter().rev().enumerate() {
            if k > 0 {
                buf.push('\\');
            }
            buf.push_str(self.name(c));
        }
        if chain.len() == 1 {
            buf.push('\\');
        }
    }

    pub fn path(&self, i: u32) -> String {
        let mut s = String::new();
        self.path_into(i, &mut s);
        s
    }

    pub fn find_child(&self, parent: u32, name: &str) -> Option<u32> {
        let ascii = name.is_ascii();
        self.children(parent).find(|&c| {
            self.recs[c as usize].flags & F_DELETED == 0 && {
                let n = self.name(c);
                if ascii {
                    n.eq_ignore_ascii_case(name)
                } else {
                    n.to_lowercase() == name.to_lowercase()
                }
            }
        })
    }

    /// The live record for an absolute path like `C:\Users\me`.
    pub fn lookup(&self, path: &str) -> Option<u32> {
        let path = path.trim_end_matches(['\\', '/']);
        let (mut cur, rest) = self.roots.iter().find_map(|&r| {
            let name = self.name(r);
            let head = path.get(..name.len())?;
            let rest = &path[name.len()..];
            (head.eq_ignore_ascii_case(name) && (rest.is_empty() || rest.starts_with(['\\', '/'])))
                .then_some((r, rest))
        })?;
        for p in rest.split(['\\', '/']).filter(|p| !p.is_empty()) {
            cur = self.find_child(cur, p)?;
        }
        Some(cur)
    }

    /// Brings folder `dir` in line with what's on disk. Returns the ids and names of folders that
    /// are new, whose contents still need reading.
    pub fn rescan_dir(&mut self, dir: u32, entries: &[FsEntry]) -> Vec<u32> {
        let mut existing: HashMap<String, u32> = self
            .children(dir)
            .filter(|&c| self.recs[c as usize].flags & F_DELETED == 0)
            .map(|c| (self.name(c).to_lowercase(), c))
            .collect();
        let mut new_dirs = Vec::new();
        for e in entries {
            match existing.remove(&e.name.to_lowercase()) {
                Some(c) if (self.recs[c as usize].flags & F_DIR) == (e.flags & F_DIR) => {
                    if self.name(c) != e.name {
                        // Renamed to a different case: store the new spelling.
                        let off = self.names.len() as u32;
                        self.names.push_str(&e.name);
                        let r = &mut self.recs[c as usize];
                        r.name_off = off;
                        r.name_len = e.name.len() as u16;
                    }
                    let r = &mut self.recs[c as usize];
                    r.flags = e.flags;
                    r.size = e.size;
                    r.mtime = e.mtime;
                    r.ctime = e.ctime;
                }
                old => {
                    if let Some(c) = old {
                        self.delete(c);
                    }
                    let c = self.add(dir, e);
                    if e.flags & F_DIR != 0 && e.flags & F_REPARSE == 0 {
                        new_dirs.push(c);
                    }
                }
            }
        }
        for (_, c) in existing {
            self.delete(c);
        }
        new_dirs
    }

    /// Ids of live items matching `q`, optionally only inside folder `scope`.
    /// Runs on all cores; returns `None` if cancelled.
    pub fn search(
        &self,
        q: &Query,
        scope: Option<u32>,
        vis: Visibility,
        cancel: &AtomicBool,
    ) -> Option<Vec<u32>> {
        let n = self.recs.len();
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 16);
        let chunk = n.div_ceil(threads).max(1);
        let parts: Vec<Option<Vec<u32>>> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..n)
                .step_by(chunk)
                .map(|start| {
                    let end = (start + chunk).min(n);
                    s.spawn(move || self.search_range(q, scope, vis, cancel, start..end))
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().ok().flatten())
                .collect()
        });
        let mut out = Vec::new();
        for p in parts {
            out.extend(p?);
        }
        Some(out)
    }

    fn search_range(
        &self,
        q: &Query,
        scope: Option<u32>,
        vis: Visibility,
        cancel: &AtomicBool,
        range: std::ops::Range<usize>,
    ) -> Option<Vec<u32>> {
        let mut out = Vec::new();
        let mut cand = Cand {
            ix: self,
            i: 0,
            path: String::new(),
            path_ok: false,
        };
        for i in range {
            if i % 65_536 == 0 && cancel.load(Ordering::Relaxed) {
                return None;
            }
            if self.accepts(q, scope, vis, &mut cand, i as u32) {
                out.push(i as u32);
            }
        }
        Some(out)
    }

    /// Whether [`Index::search`] would find item `i`.
    pub fn matches(&self, q: &Query, scope: Option<u32>, vis: Visibility, i: u32) -> bool {
        let mut cand = Cand {
            ix: self,
            i,
            path: String::new(),
            path_ok: false,
        };
        self.accepts(q, scope, vis, &mut cand, i)
    }

    fn accepts(
        &self,
        q: &Query,
        scope: Option<u32>,
        vis: Visibility,
        cand: &mut Cand<'_>,
        i: u32,
    ) -> bool {
        let r = &self.recs[i as usize];
        if r.flags & F_DELETED != 0 || r.parent == NONE {
            return false;
        }
        let hidden = r.flags & F_HIDDEN != 0;
        if hidden && !vis.hidden || hidden && r.flags & F_SYSTEM != 0 && !vis.protected {
            return false;
        }
        cand.i = i;
        cand.path_ok = false;
        q.matches(cand) && scope.is_none_or(|s| self.is_within(i, s)) && self.is_live(i)
    }

    /// True if `ancestor` is a (strict) ancestor of `i`.
    pub fn is_within(&self, i: u32, ancestor: u32) -> bool {
        let mut cur = self.recs[i as usize].parent;
        while cur != NONE {
            if cur == ancestor {
                return true;
            }
            cur = self.recs[cur as usize].parent;
        }
        false
    }

    pub fn sort(&self, ids: &mut [u32], by: SortBy, ascending: bool) {
        match by {
            SortBy::Name => {
                // An 8-byte lowercase prefix decides most comparisons without touching names.
                let mut keyed: Vec<(u64, u32)> = ids
                    .iter()
                    .map(|&i| {
                        let mut k = [0u8; 8];
                        for (d, s) in k.iter_mut().zip(self.name(i).bytes()) {
                            *d = s.to_ascii_lowercase();
                        }
                        (u64::from_be_bytes(k), i)
                    })
                    .collect();
                keyed.sort_unstable_by(|a, b| {
                    a.0.cmp(&b.0)
                        .then_with(|| name_cmp(self.name(a.1), self.name(b.1)))
                });
                for (slot, (_, i)) in ids.iter_mut().zip(keyed) {
                    *slot = i;
                }
            }
            SortBy::Size => ids.sort_unstable_by_key(|&i| {
                let s = self.recs[i as usize].size;
                if self.is_dir(i) || s == UNKNOWN_SIZE {
                    0
                } else {
                    s
                }
            }),
            SortBy::Modified => ids.sort_unstable_by_key(|&i| self.recs[i as usize].mtime),
            SortBy::Path => {
                let mut keyed: Vec<(String, u32)> = ids
                    .iter()
                    .map(|&i| {
                        let r = &self.recs[i as usize];
                        let p = if r.parent == NONE {
                            String::new()
                        } else {
                            self.path(r.parent).to_lowercase()
                        };
                        (p, i)
                    })
                    .collect();
                keyed.sort_unstable_by(|a, b| {
                    a.0.cmp(&b.0)
                        .then_with(|| name_cmp(self.name(a.1), self.name(b.1)))
                });
                for (slot, (_, i)) in ids.iter_mut().zip(keyed) {
                    *slot = i;
                }
            }
        }
        if !ascending {
            ids.reverse();
        }
    }
}

fn name_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (x, y) = (a.as_bytes(), b.as_bytes());
    for (p, q) in x.iter().zip(y) {
        match p.to_ascii_lowercase().cmp(&q.to_ascii_lowercase()) {
            std::cmp::Ordering::Equal => {}
            o => return o,
        }
    }
    x.len().cmp(&y.len())
}

fn floor_boundary(s: &str, max: usize) -> usize {
    if s.len() <= max {
        return s.len();
    }
    let mut i = max;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

struct Cand<'a> {
    ix: &'a Index,
    i: u32,
    path: String,
    path_ok: bool,
}

impl Item for Cand<'_> {
    fn name(&self) -> &str {
        self.ix.name(self.i)
    }
    fn is_dir(&self) -> bool {
        self.ix.is_dir(self.i)
    }
    fn path(&mut self) -> &str {
        if !self.path_ok {
            self.ix.path_into(self.i, &mut self.path);
            self.path_ok = true;
        }
        &self.path
    }
    fn size(&mut self) -> Option<u64> {
        let s = self.ix.rec(self.i).size;
        (s != UNKNOWN_SIZE).then_some(s)
    }
    fn modified(&mut self) -> Option<i64> {
        let t = self.ix.rec(self.i).mtime;
        (t != 0).then_some(t as i64)
    }
    fn created(&mut self) -> Option<i64> {
        let t = self.ix.rec(self.i).ctime;
        (t != 0).then_some(t as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn fe(name: &str, dir: bool) -> FsEntry {
        FsEntry {
            name: name.into(),
            flags: if dir { F_DIR } else { 0 },
            size: 10,
            mtime: 1_700_000_000,
            ctime: 1_700_000_000,
        }
    }

    fn sample() -> (Index, u32, u32) {
        let mut ix = Index::new();
        let c = ix.add_root("C:");
        let users = ix.add(c, &fe("Users", true));
        let me = ix.add(users, &fe("Me", true));
        ix.add(me, &fe("notes.txt", false));
        ix.add(me, &fe("Photo.JPG", false));
        ix.add(c, &fe("readme.txt", false));
        (ix, users, me)
    }

    fn find(ix: &Index, q: &str, scope: Option<u32>) -> Vec<String> {
        let q = Query::parse(q).unwrap();
        let mut ids = ix
            .search(&q, scope, Visibility::default(), &AtomicBool::new(false))
            .unwrap();
        ix.sort(&mut ids, SortBy::Name, true);
        ids.iter().map(|&i| ix.path(i)).collect()
    }

    #[test]
    fn paths_lookup_and_search() {
        let (ix, _, me) = sample();
        assert_eq!(ix.path(me), r"C:\Users\Me");
        assert_eq!(ix.path(ix.roots()[0]), r"C:\");
        assert_eq!(ix.lookup(r"c:\users\ME"), Some(me));
        assert_eq!(
            find(&ix, "*.txt", None),
            [r"C:\Users\Me\notes.txt", r"C:\readme.txt"]
        );
        assert_eq!(find(&ix, "txt", Some(me)), [r"C:\Users\Me\notes.txt"]);
        assert_eq!(find(&ix, r"users\me\", None).len(), 2);
    }

    #[test]
    fn rescan_adds_updates_and_deletes() {
        let (mut ix, users, me) = sample();
        let new_dirs = ix.rescan_dir(
            me,
            &[
                fe("notes.txt", false),
                fe("photo.jpg", false),
                fe("Sub", true),
            ],
        );
        assert_eq!(new_dirs.len(), 1);
        assert_eq!(
            ix.name(ix.lookup(r"C:\Users\Me\photo.jpg").unwrap()),
            "photo.jpg"
        );
        // Deleting a folder hides everything below it.
        ix.rescan_dir(users, &[]);
        assert!(find(&ix, "notes", None).is_empty());
        assert_eq!(find(&ix, "txt", None), [r"C:\readme.txt"]);
    }

    #[test]
    fn hidden_items_follow_visibility() {
        let (mut ix, _, me) = sample();
        let mut h = fe("secret.txt", false);
        h.flags |= F_HIDDEN;
        ix.add(me, &h);
        assert_eq!(find(&ix, "secret", None).len(), 0);
        let q = Query::parse("secret").unwrap();
        let vis = Visibility {
            hidden: true,
            protected: false,
        };
        assert_eq!(
            ix.search(&q, None, vis, &AtomicBool::new(false))
                .unwrap()
                .len(),
            1
        );
    }
}
