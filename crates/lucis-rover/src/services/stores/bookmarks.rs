//! Bookmarks: folders and files saved with the address-bar star, grouped into nested folders in
//! the sidebar, with an optional color tag, note and Ctrl+Alt+1..9 shortcut. Stored as plain
//! JSON in `bookmarks.json` (written atomically). Replaces the old Favorites list, which is
//! migrated once.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::session::Session;

pub const FILE: &str = "bookmarks.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tag {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Gray,
}

impl Tag {
    pub const ALL: [Tag; 7] = [
        Tag::Red,
        Tag::Orange,
        Tag::Yellow,
        Tag::Green,
        Tag::Blue,
        Tag::Purple,
        Tag::Gray,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Tag::Red => "Red",
            Tag::Orange => "Orange",
            Tag::Yellow => "Yellow",
            Tag::Green => "Green",
            Tag::Blue => "Blue",
            Tag::Purple => "Purple",
            Tag::Gray => "Gray",
        }
    }

    pub fn rgb(self) -> [u8; 3] {
        match self {
            Tag::Red => [0xff, 0x5f, 0x57],
            Tag::Orange => [0xff, 0x9f, 0x0a],
            Tag::Yellow => [0xff, 0xd6, 0x0a],
            Tag::Green => [0x32, 0xd7, 0x4b],
            Tag::Blue => [0x0a, 0x84, 0xff],
            Tag::Purple => [0xbf, 0x5a, 0xf2],
            Tag::Gray => [0x98, 0x98, 0x9d],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bookmark {
    #[serde(with = "lucis_rover_core::path_serde")]
    pub path: PathBuf,
    pub name: String,
    /// Sidebar group, nested with `/` (e.g. `Work/Clients`); empty = top level.
    pub folder: String,
    pub color: Option<Tag>,
    pub note: String,
    /// 1..=9 for Ctrl+Alt+1..9.
    pub shortcut: Option<u8>,
}

impl Default for Bookmark {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            name: String::new(),
            folder: String::new(),
            color: None,
            note: String::new(),
            shortcut: None,
        }
    }
}

impl Bookmark {
    pub fn new(path: PathBuf) -> Self {
        let name = default_name(&path);
        Self {
            path,
            name,
            ..Self::default()
        }
    }
}

pub fn default_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| lucis_rover_core::path::display_path(p))
}

/// Cleans a typed group path: trims each level and drops empty ones (`" a// b/"` → `a/b`).
pub fn normalize_folder(f: &str) -> String {
    f.split(['/', '\\'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bookmarks {
    pub version: u32,
    pub items: Vec<Bookmark>,
}

impl Bookmarks {
    pub const VERSION: u32 = 1;

    /// Loads `bookmarks.json`; on first run, migrates the old Favorites list.
    pub fn load(old_favorites: &[PathBuf]) -> Self {
        match Session::read_config(FILE) {
            Some(s) => Self::from_json(&s),
            None => Self::migrate(old_favorites),
        }
    }

    pub fn from_json(s: &str) -> Self {
        let mut b: Self = serde_json::from_str(s).unwrap_or_default();
        b.sanitize();
        b
    }

    pub fn migrate(favorites: &[PathBuf]) -> Self {
        let mut b = Self::default();
        for p in favorites {
            b.add(p.clone());
        }
        b
    }

    fn sanitize(&mut self) {
        let mut seen = Vec::new();
        self.items.retain(|b| {
            let keep = !b.path.as_os_str().is_empty() && !seen.contains(&b.path);
            seen.push(b.path.clone());
            keep
        });
        let mut used = [false; 10];
        for b in &mut self.items {
            b.folder = normalize_folder(&b.folder);
            if b.name.trim().is_empty() {
                b.name = default_name(&b.path);
            }
            b.shortcut = b.shortcut.filter(|&n| {
                let ok = (1..=9).contains(&n) && !used[n as usize];
                if ok {
                    used[n as usize] = true;
                }
                ok
            });
        }
    }

    pub fn to_json(&self) -> std::io::Result<String> {
        let mut b = self.clone();
        b.version = Self::VERSION;
        serde_json::to_string_pretty(&b).map_err(std::io::Error::other)
    }

    pub fn save_json(json: &str) -> std::io::Result<()> {
        Session::write_config(FILE, json)
    }

    pub fn find(&self, path: &Path) -> Option<usize> {
        self.items.iter().position(|b| b.path == path)
    }

    pub fn contains(&self, path: Option<&Path>) -> bool {
        path.is_some_and(|p| self.find(p).is_some())
    }

    /// Adds `path` (or returns the existing bookmark's index).
    pub fn add(&mut self, path: PathBuf) -> usize {
        if let Some(i) = self.find(&path) {
            return i;
        }
        self.items.push(Bookmark::new(path));
        self.items.len() - 1
    }

    pub fn remove(&mut self, i: usize) -> Option<Bookmark> {
        (i < self.items.len()).then(|| self.items.remove(i))
    }

    /// Replaces bookmark `i`, normalizing it; a shortcut taken by another bookmark moves here.
    pub fn update(&mut self, i: usize, mut b: Bookmark) {
        if i >= self.items.len() {
            return;
        }
        b.folder = normalize_folder(&b.folder);
        if b.name.trim().is_empty() {
            b.name = default_name(&b.path);
        }
        b.shortcut = b.shortcut.filter(|n| (1..=9).contains(n));
        if let Some(n) = b.shortcut {
            for (j, o) in self.items.iter_mut().enumerate() {
                if j != i && o.shortcut == Some(n) {
                    o.shortcut = None;
                }
            }
        }
        self.items[i] = b;
    }

    pub fn by_shortcut(&self, n: u8) -> Option<&Bookmark> {
        self.items.iter().find(|b| b.shortcut == Some(n))
    }

    /// Who holds shortcut `n`, other than bookmark `except`.
    pub fn shortcut_owner(&self, n: u8, except: usize) -> Option<&Bookmark> {
        self.items
            .iter()
            .enumerate()
            .find(|(j, b)| *j != except && b.shortcut == Some(n))
            .map(|(_, b)| b)
    }

    /// All group paths in use, including parents (`a/b` also yields `a`), sorted.
    pub fn folders(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for b in &self.items {
            let mut acc = String::new();
            for part in b.folder.split('/').filter(|s| !s.is_empty()) {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                if !out.contains(&acc) {
                    out.push(acc.clone());
                }
            }
        }
        out.sort_by_key(|s| s.to_lowercase());
        out
    }

    /// Direct subgroups of `parent` ("" = top level), by name.
    pub fn subfolders(&self, parent: &str) -> Vec<String> {
        self.folders()
            .into_iter()
            .filter(|f| match f.rsplit_once('/') {
                Some((p, _)) => p == parent,
                None => parent.is_empty(),
            })
            .collect()
    }

    /// Indexes of the bookmarks directly in group `folder`, in saved order.
    pub fn in_folder(&self, folder: &str) -> Vec<usize> {
        (0..self.items.len())
            .filter(|&i| self.items[i].folder == folder)
            .collect()
    }

    /// Moves bookmark `i` one place up/down among the bookmarks in the same group.
    pub fn shift(&mut self, i: usize, delta: isize) {
        let Some(b) = self.items.get(i) else { return };
        let peers = self.in_folder(&b.folder.clone());
        let Some(k) = peers.iter().position(|&j| j == i) else {
            return;
        };
        let Some(&j) = k.checked_add_signed(delta).and_then(|n| peers.get(n)) else {
            return;
        };
        self.items.swap(i, j);
    }

    /// Renames the last level of group `from` (`Work/Clients` → `Work/Customers`), keeping its
    /// subgroups. Refuses empty names, `/`, and names a sibling group already has.
    pub fn rename_group(&mut self, from: &str, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Give the group a name.".into());
        }
        if name.contains('/') {
            return Err("Group names can't contain \"/\".".into());
        }
        let parent = from.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        let to = if parent.is_empty() {
            name.to_owned()
        } else {
            format!("{parent}/{name}")
        };
        if to == from {
            return Ok(());
        }
        if self.subfolders(parent).contains(&to) {
            return Err(format!("There's already a group called \"{name}\" here."));
        }
        self.rename_folder(from, &to);
        Ok(())
    }

    /// Renames a group (and its subgroups); `to` empty moves its contents to the parent.
    pub fn rename_folder(&mut self, from: &str, to: &str) {
        let to = normalize_folder(to);
        let parent = from.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
        let target = if to.is_empty() { parent.to_owned() } else { to };
        for b in &mut self.items {
            if b.folder == from {
                b.folder = target.clone();
            } else if let Some(rest) = b.folder.strip_prefix(&format!("{from}/")) {
                b.folder = normalize_folder(&format!("{target}/{rest}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bm(p: &str, folder: &str) -> Bookmark {
        Bookmark {
            folder: folder.into(),
            ..Bookmark::new(p.into())
        }
    }

    #[test]
    fn migrate_round_trip_and_sanitize() {
        let b = Bookmarks::migrate(&[r"C:\a".into(), r"C:\b\c.txt".into(), r"C:\a".into()]);
        assert_eq!(b.items.len(), 2);
        assert_eq!(b.items[1].name, "c.txt");
        let back = Bookmarks::from_json(&b.to_json().unwrap());
        assert_eq!(back.items, b.items);

        let raw = r#"{"items":[
            {"path":"C:\\x","name":" ","folder":" Work // Clients/ ","shortcut":3},
            {"path":"C:\\y","shortcut":3},
            {"path":"C:\\x"},
            {"path":"C:\\z","shortcut":12}
        ]}"#;
        let b = Bookmarks::from_json(raw);
        assert_eq!(b.items.len(), 3);
        assert_eq!(b.items[0].name, "x");
        assert_eq!(b.items[0].folder, "Work/Clients");
        assert_eq!(b.items[0].shortcut, Some(3));
        assert_eq!(b.items[1].shortcut, None);
        assert_eq!(b.items[2].shortcut, None);
        assert!(Bookmarks::from_json("not json").items.is_empty());
    }

    #[test]
    fn shortcuts_move_to_the_latest_owner() {
        let mut b = Bookmarks::migrate(&[r"C:\a".into(), r"C:\b".into()]);
        let mut a = b.items[0].clone();
        a.shortcut = Some(1);
        b.update(0, a);
        let mut c = b.items[1].clone();
        c.shortcut = Some(1);
        assert_eq!(b.shortcut_owner(1, 1).map(|x| x.name.as_str()), Some("a"));
        b.update(1, c);
        assert_eq!(b.items[0].shortcut, None);
        assert_eq!(b.by_shortcut(1).map(|x| x.name.as_str()), Some("b"));
    }

    #[test]
    fn groups_nest_reorder_and_rename() {
        let mut b = Bookmarks {
            version: 1,
            items: vec![
                bm(r"C:\1", ""),
                bm(r"C:\2", "Work/Clients"),
                bm(r"C:\3", "work2"),
                bm(r"C:\4", ""),
            ],
        };
        assert_eq!(b.folders(), ["Work", "Work/Clients", "work2"]);
        assert_eq!(b.subfolders(""), ["Work", "work2"]);
        assert_eq!(b.subfolders("Work"), ["Work/Clients"]);
        assert_eq!(b.in_folder(""), [0, 3]);
        b.shift(3, -1);
        assert_eq!(b.items[0].path, PathBuf::from(r"C:\4"));
        b.shift(0, -1);
        assert_eq!(b.items[0].path, PathBuf::from(r"C:\4"));
        b.rename_folder("Work", "Jobs");
        assert_eq!(b.items[1].folder, "Jobs/Clients");
        b.rename_folder("Jobs/Clients", "");
        assert_eq!(b.items[1].folder, "Jobs");
    }

    #[test]
    fn rename_group_keeps_the_parent_and_refuses_clashes() {
        let mut b = Bookmarks {
            version: 1,
            items: vec![
                bm(r"C:\1", "Work/Clients"),
                bm(r"C:\2", "Work/Clients/Old"),
                bm(r"C:\3", "Work/Internal"),
            ],
        };
        b.rename_group("Work/Clients", " Customers ").unwrap();
        assert_eq!(b.items[0].folder, "Work/Customers");
        assert_eq!(b.items[1].folder, "Work/Customers/Old");
        assert!(b.rename_group("Work/Customers", "Internal").is_err());
        assert!(b.rename_group("Work/Customers", "a/b").is_err());
        assert!(b.rename_group("Work", "  ").is_err());
        b.rename_group("Work", "Jobs").unwrap();
        assert_eq!(b.items[2].folder, "Jobs/Internal");
    }
}
