use std::{ffi::OsString, fs, io, path::PathBuf, time::SystemTime};

/// One item in a directory listing. `name`/`path` are lossless; `display_name` is for rendering only.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: OsString,
    pub display_name: String,
    /// Lowercased display name used for sorting and filtering.
    pub sort_name: String,
    /// Lowercased extension without the dot; empty for folders.
    pub extension: String,
    pub path: PathBuf,
    /// True for folders and for links/junctions that point at folders.
    pub is_dir: bool,
    /// Symlink, junction or other name-surrogate reparse point.
    pub is_link: bool,
    pub hidden: bool,
    pub system: bool,
    pub readonly: bool,
    /// NTFS-encrypted (EFS).
    pub encrypted: bool,
    /// NTFS-compressed.
    pub compressed: bool,
    /// `None` for folders.
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

impl Entry {
    /// Builds an entry without following links (cheap on Windows: data comes from the directory enumeration).
    pub fn from_dir_entry(de: &fs::DirEntry) -> io::Result<Self> {
        Ok(Self::build(de.metadata()?, de.file_name(), de.path()))
    }

    /// Like [`Self::from_dir_entry`], but the path is built from `parent` so a listing read through
    /// a `\\?\` path still shows the ordinary form.
    pub fn from_dir_entry_in(de: &fs::DirEntry, parent: &std::path::Path) -> io::Result<Self> {
        let name = de.file_name();
        Ok(Self::build(de.metadata()?, name.clone(), parent.join(name)))
    }

    /// Builds an entry for a single path (not following links), e.g. a search hit.
    pub fn from_path(path: &std::path::Path) -> io::Result<Self> {
        let md = fs::symlink_metadata(crate::path::os_path(path))?;
        let name = path
            .file_name()
            .map(OsString::from)
            .unwrap_or_else(|| path.as_os_str().to_owned());
        Ok(Self::build(md, name, path.to_path_buf()))
    }

    fn build(md: fs::Metadata, name: OsString, path: PathBuf) -> Self {
        let is_link = md.file_type().is_symlink();
        let Attributes {
            is_dir,
            hidden,
            system,
            encrypted,
            compressed,
        } = attributes(&md, &name);
        let display_name = name.to_string_lossy().into_owned();
        let extension = if is_dir {
            String::new()
        } else {
            std::path::Path::new(&name)
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        };
        Self {
            sort_name: display_name.to_lowercase(),
            display_name,
            extension,
            path,
            is_dir,
            is_link,
            hidden,
            system,
            readonly: md.permissions().readonly(),
            encrypted,
            compressed,
            size: (!is_dir).then_some(md.len()),
            modified: md.modified().ok(),
            name,
        }
    }

    /// Explorer-like type description, e.g. "File folder" or "TXT File".
    pub fn type_label(&self) -> String {
        match (self.is_dir, self.extension.is_empty()) {
            (true, _) => "File folder".to_owned(),
            (false, true) => "File".to_owned(),
            (false, false) => format!("{} File", self.extension.to_uppercase()),
        }
    }
}

struct Attributes {
    is_dir: bool,
    hidden: bool,
    system: bool,
    encrypted: bool,
    compressed: bool,
}

#[cfg(windows)]
fn attributes(md: &fs::Metadata, _name: &std::ffi::OsStr) -> Attributes {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    const DIRECTORY: u32 = 0x10;
    const COMPRESSED: u32 = 0x800;
    const ENCRYPTED: u32 = 0x4000;
    let a = md.file_attributes();
    Attributes {
        is_dir: a & DIRECTORY != 0,
        hidden: a & HIDDEN != 0,
        system: a & SYSTEM != 0,
        encrypted: a & ENCRYPTED != 0,
        compressed: a & COMPRESSED != 0,
    }
}

#[cfg(not(windows))]
fn attributes(md: &fs::Metadata, name: &std::ffi::OsStr) -> Attributes {
    Attributes {
        is_dir: md.is_dir(),
        hidden: name.as_encoded_bytes().first() == Some(&b'.'),
        system: false,
        encrypted: false,
        compressed: false,
    }
}
