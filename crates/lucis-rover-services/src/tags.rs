//! File tags, Finder-style: seven renamable colour tags plus any number of custom named tags.
//! Stored centrally in `tags.json` (works on every drive and filesystem). Renames and moves made
//! inside the app carry tags along; changes made by other programs don't.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TagDef {
    pub name: String,
    /// `None` for a custom tag without a colour (drawn as a hollow dot).
    pub color: Option<[u8; 3]>,
}

/// Colours offered for tags (Finder's palette).
pub const PALETTE: [(&str, [u8; 3]); 7] = [
    ("Red", [0xff, 0x5f, 0x57]),
    ("Orange", [0xff, 0x9f, 0x0a]),
    ("Yellow", [0xff, 0xd6, 0x0a]),
    ("Green", [0x32, 0xd7, 0x4b]),
    ("Blue", [0x0a, 0x84, 0xff]),
    ("Purple", [0xbf, 0x5a, 0xf2]),
    ("Gray", [0x98, 0x98, 0x9d]),
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tagged {
    #[serde(with = "lucis_rover_core::path_serde")]
    pub path: PathBuf,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tags {
    pub version: u32,
    pub defs: Vec<TagDef>,
    /// Keyed by the lower-cased path (Windows paths are case-insensitive).
    files: BTreeMap<String, Tagged>,
    /// Bumped on every change so searches showing tags refresh.
    #[serde(skip)]
    pub rev: u64,
}

impl Default for Tags {
    fn default() -> Self {
        Self {
            version: Self::VERSION,
            defs: PALETTE
                .iter()
                .map(|(n, c)| TagDef {
                    name: (*n).to_owned(),
                    color: Some(*c),
                })
                .collect(),
            files: BTreeMap::new(),
            rev: 0,
        }
    }
}

fn key(p: &Path) -> String {
    let mut key = String::new();
    for chunk in p.as_os_str().as_encoded_bytes().utf8_chunks() {
        key.push_str(&chunk.valid().to_lowercase());
        if !chunk.invalid().is_empty() {
            // NUL cannot occur in a valid path, so native units cannot alias display text.
            key.push('\0');
            for byte in chunk.invalid() {
                key.push_str(&format!("{byte:02x}"));
            }
            key.push('\0');
        }
    }
    key
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

impl Tags {
    pub const VERSION: u32 = 1;
    /// Windows saving at once keep each other's tag definitions: one per name. Tagged files are
    /// keyed by path already, so they merge file by file.
    pub const ITEMS: crate::persistence::ItemKeys = &[("defs", &["name"])];

    pub fn normalized(mut self) -> Result<Self, String> {
        if self.version > Self::VERSION {
            return Err(format!(
                "Configuration version {} is newer than supported version {}. The original file was kept.",
                self.version,
                Self::VERSION
            ));
        }
        self.version = Self::VERSION;
        self.sanitize();
        Ok(self)
    }

    #[cfg(test)]
    pub fn from_json(s: &str) -> Result<Self, String> {
        serde_json::from_str::<Self>(s)
            .map_err(|error| error.to_string())?
            .normalized()
    }

    fn sanitize(&mut self) {
        let mut seen: Vec<String> = Vec::new();
        self.defs.retain(|d| {
            let n = d.name.trim().to_lowercase();
            let keep = !n.is_empty() && !seen.contains(&n);
            seen.push(n);
            keep
        });
        let defs = self.defs.clone();
        let files = std::mem::take(&mut self.files);
        for (_, mut f) in files {
            f.tags.retain(|t| defs.iter().any(|d| same(&d.name, t)));
            f.tags.dedup_by(|a, b| same(a, b));
            if !f.tags.is_empty() && !f.path.as_os_str().is_empty() {
                self.files.insert(key(&f.path), f);
            }
        }
    }

    #[cfg(test)]
    pub fn to_json(&self) -> std::io::Result<String> {
        serde_json::to_string_pretty(self).map_err(std::io::Error::other)
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn def(&self, name: &str) -> Option<&TagDef> {
        self.defs.iter().find(|d| same(&d.name, name))
    }

    /// Tag names on `path`, in tag-definition order.
    pub fn of(&self, path: &Path) -> Vec<&TagDef> {
        if self.files.is_empty() {
            return Vec::new();
        }
        match self.files.get(&key(path)) {
            Some(f) => self
                .defs
                .iter()
                .filter(|d| f.tags.iter().any(|t| same(t, &d.name)))
                .collect(),
            None => Vec::new(),
        }
    }

    pub fn has(&self, path: &Path, tag: &str) -> bool {
        self.files
            .get(&key(path))
            .is_some_and(|f| f.tags.iter().any(|t| same(t, tag)))
    }

    /// Adds or removes `tag` on every path.
    pub fn set(&mut self, paths: &[PathBuf], tag: &str, on: bool) {
        let Some(name) = self.def(tag).map(|d| d.name.clone()) else {
            return;
        };
        for p in paths {
            let k = key(p);
            if on {
                let f = self.files.entry(k).or_insert_with(|| Tagged {
                    path: p.clone(),
                    tags: Vec::new(),
                });
                if !f.tags.iter().any(|t| same(t, &name)) {
                    f.tags.push(name.clone());
                }
            } else if let Some(f) = self.files.get_mut(&k) {
                f.tags.retain(|t| !same(t, &name));
                if f.tags.is_empty() {
                    self.files.remove(&k);
                }
            }
        }
        self.rev += 1;
    }

    /// Creates a tag; returns false when the name is empty or taken.
    pub fn create(&mut self, name: &str, color: Option<[u8; 3]>) -> bool {
        let name = name.trim();
        if name.is_empty() || self.def(name).is_some() {
            return false;
        }
        self.defs.push(TagDef {
            name: name.to_owned(),
            color,
        });
        self.rev += 1;
        true
    }

    /// Renames and/or recolours a tag; returns false when the new name clashes with another tag.
    pub fn edit(&mut self, old: &str, name: &str, color: Option<[u8; 3]>) -> bool {
        let name = name.trim();
        if name.is_empty() || self.def(name).is_some_and(|d| !same(&d.name, old)) {
            return false;
        }
        let Some(d) = self.defs.iter_mut().find(|d| same(&d.name, old)) else {
            return false;
        };
        d.name = name.to_owned();
        d.color = color;
        for f in self.files.values_mut() {
            for t in &mut f.tags {
                if same(t, old) {
                    *t = name.to_owned();
                }
            }
        }
        self.rev += 1;
        true
    }

    pub fn delete(&mut self, name: &str) {
        self.defs.retain(|d| !same(&d.name, name));
        self.files.retain(|_, f| {
            f.tags.retain(|t| !same(t, name));
            !f.tags.is_empty()
        });
        self.rev += 1;
    }

    pub fn count(&self, tag: &str) -> usize {
        self.files
            .values()
            .filter(|f| f.tags.iter().any(|t| same(t, tag)))
            .count()
    }

    /// Paths carrying every tag in `all` (each entry may list alternatives: any of them).
    pub fn matching(&self, all: &[Vec<String>]) -> Vec<PathBuf> {
        self.files
            .values()
            .filter(|f| {
                all.iter()
                    .all(|any| any.iter().any(|a| f.tags.iter().any(|t| same(t, a))))
            })
            .map(|f| f.path.clone())
            .collect()
    }

    /// Follows a rename or move of `from` (a file, or a folder with tagged items inside).
    pub fn moved(&mut self, from: &Path, to: &Path) {
        if self.files.is_empty() {
            return;
        }
        let k = key(from);
        let prefix = format!("{}\\", k.trim_end_matches('\\'));
        let hits: Vec<String> = self
            .files
            .range(k.clone()..)
            .take_while(|(fk, _)| fk.starts_with(&k))
            .filter(|(fk, _)| **fk == k || fk.starts_with(&prefix))
            .map(|(fk, _)| fk.clone())
            .collect();
        for fk in hits {
            let Some(mut f) = self.files.remove(&fk) else {
                continue;
            };
            let rest = f.path.strip_prefix(from).map(Path::to_path_buf);
            f.path = match rest {
                Ok(r) if r.as_os_str().is_empty() => to.to_path_buf(),
                Ok(r) => to.join(r),
                Err(_) => continue,
            };
            let nk = key(&f.path);
            match self.files.get_mut(&nk) {
                Some(existing) => {
                    for t in f.tags {
                        if !existing.tags.iter().any(|e| same(e, &t)) {
                            existing.tags.push(t);
                        }
                    }
                }
                None => {
                    self.files.insert(nk, f);
                }
            }
        }
        self.rev += 1;
    }
}

/// Pulls `tag:` terms out of a search: `tag:red tag:"Project X";blue *.pdf` → the tag terms
/// (each a list of alternatives) and the rest of the query.
pub fn split_query(text: &str) -> (Vec<Vec<String>>, String) {
    let mut tags = Vec::new();
    let mut rest = String::new();
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let at_word = i == 0 || text[..i].ends_with(char::is_whitespace);
        if at_word
            && text[i..]
                .get(..4)
                .is_some_and(|s| s.eq_ignore_ascii_case("tag:"))
        {
            for _ in 0..3 {
                chars.next();
            }
            let mut any = Vec::new();
            let mut cur = String::new();
            let mut quoted = false;
            while let Some(&(_, c)) = chars.peek() {
                if c == '"' {
                    quoted = !quoted;
                } else if c == ';' && !quoted {
                    any.push(std::mem::take(&mut cur));
                } else if c.is_whitespace() && !quoted {
                    break;
                } else {
                    cur.push(c);
                }
                chars.next();
            }
            any.push(cur);
            any.retain(|s| !s.trim().is_empty());
            if !any.is_empty() {
                tags.push(any);
            }
        } else {
            rest.push(c);
        }
    }
    (tags, rest.trim().to_owned())
}

/// The search text that shows everything tagged `name`.
/// Whether a search text has `tag:` terms (its results come from every drive).
pub fn is_tag_query(text: &str) -> bool {
    text.contains(':') && !split_query(text).0.is_empty()
}

pub fn query_for(name: &str) -> String {
    if name.contains(char::is_whitespace) || name.contains(';') {
        format!("tag:\"{name}\"")
    } else {
        format!("tag:{name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn set_rename_delete_and_round_trip() {
        let mut t = Tags::default();
        assert!(t.create("Project X", None));
        assert!(!t.create("project x", None));
        t.set(&[p(r"C:\a.txt"), p(r"C:\B.txt")], "red", true);
        t.set(&[p(r"C:\a.txt")], "Project X", true);
        assert!(t.has(&p(r"c:\A.TXT"), "Red"));
        assert_eq!(t.count("Red"), 2);
        assert!(t.edit("Red", "Urgent", Some([1, 2, 3])));
        assert!(t.has(&p(r"C:\a.txt"), "urgent"));
        let back = Tags::from_json(&t.to_json().unwrap()).unwrap();
        assert_eq!(back.of(&p(r"C:\a.txt")).len(), 2);
        t.delete("Urgent");
        assert!(t.of(&p(r"C:\B.txt")).is_empty());
        assert_eq!(
            t.matching(&[vec!["project x".into()]]),
            vec![p(r"C:\a.txt")]
        );
    }

    #[test]
    fn moves_follow_files_and_folder_contents() {
        let mut t = Tags::default();
        t.set(
            &[p(r"C:\dir"), p(r"C:\dir\x.txt"), p(r"C:\dir2\y.txt")],
            "Blue",
            true,
        );
        t.moved(&p(r"C:\dir"), &p(r"D:\new"));
        assert!(t.has(&p(r"D:\new"), "Blue"));
        assert!(t.has(&p(r"D:\new\x.txt"), "Blue"));
        assert!(
            t.has(&p(r"C:\dir2\y.txt"), "Blue"),
            "sibling with same prefix untouched"
        );
        assert!(!t.has(&p(r"C:\dir\x.txt"), "Blue"));
    }

    #[test]
    fn splits_tag_terms_from_queries() {
        let (tags, rest) = split_query(r#"tag:red *.pdf TAG:"Project X";blue"#);
        assert_eq!(
            tags,
            vec![
                vec!["red".to_owned()],
                vec!["Project X".into(), "blue".into()]
            ]
        );
        assert_eq!(rest, "*.pdf");
        assert_eq!(split_query("notag:x").0.len(), 0);
        assert_eq!(query_for("Project X"), "tag:\"Project X\"");
    }
}
