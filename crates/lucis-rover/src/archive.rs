//! Read-only, bounded ZIP archive directory listings.

use std::{
    collections::BTreeMap,
    fs::File,
    path::{Path, PathBuf},
};

const MAX_ARCHIVE_ITEMS: usize = 10_000;

#[derive(Debug, Clone)]
pub(crate) struct ArchiveEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
}

#[derive(Debug)]
pub(crate) struct ArchiveListing {
    pub entries: Vec<ArchiveEntry>,
    pub skipped_unsafe: usize,
    pub truncated: bool,
}

pub(crate) fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
}

pub(crate) fn list(path: PathBuf, prefix: String) -> Result<ArchiveListing, String> {
    let file =
        File::open(&path).map_err(|error| format!("Couldn't open {}: {error}", path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|error| format!("Couldn't read ZIP archive {}: {error}", path.display()))?;
    let prefix = prefix.trim_matches('/');
    let mut children = BTreeMap::<String, ArchiveEntry>::new();
    let mut skipped_unsafe = 0;
    let mut truncated = false;
    let archive_len = archive.len();

    for index in 0..archive_len {
        let entry = archive
            .by_index(index)
            .map_err(|error| format!("Couldn't read ZIP entry {index}: {error}"))?;
        let Some(normalized) = safe_archive_name(entry.name()) else {
            skipped_unsafe += 1;
            continue;
        };
        let relative = normalized.as_str();
        let relative = if prefix.is_empty() {
            relative
        } else if let Some(relative) = relative
            .strip_prefix(prefix)
            .and_then(|s| s.strip_prefix('/'))
        {
            relative
        } else {
            continue;
        };
        if relative.is_empty() {
            continue;
        }
        let (name, nested) = relative
            .split_once('/')
            .map_or((relative, false), |(name, _)| (name, true));
        if name.is_empty() {
            skipped_unsafe += 1;
            continue;
        }
        let is_dir = nested || entry.is_dir();
        let child = children
            .entry(name.to_owned())
            .or_insert_with(|| ArchiveEntry {
                name: name.to_owned(),
                is_dir,
                size: (!is_dir).then_some(entry.size()),
            });
        if is_dir {
            child.is_dir = true;
            child.size = None;
        }
        if children.len() >= MAX_ARCHIVE_ITEMS {
            truncated = index + 1 < archive_len;
            break;
        }
    }

    Ok(ArchiveListing {
        entries: children.into_values().collect(),
        skipped_unsafe,
        truncated,
    })
}

pub(crate) fn safe_archive_name(raw_name: &str) -> Option<String> {
    let normalized = raw_name.replace('\\', "/");
    let relative = normalized.trim_end_matches('/');
    if normalized.starts_with('/')
        || relative.is_empty()
        || relative
            .split('/')
            .any(|component| component.is_empty() || component == "." || component == "..")
    {
        None
    } else {
        Some(relative.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn recognizes_zip_extensions_without_case_sensitivity() {
        assert!(is_supported(Path::new("backup.ZIP")));
        assert!(!is_supported(Path::new("backup.7z")));
        assert!(!is_supported(Path::new("zip")));
    }

    #[test]
    fn lists_nested_entries_and_skips_traversal_paths() {
        let temp = std::env::temp_dir().join(format!(
            "lucis-rover-archive-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&temp).unwrap();
        let path = temp.join("sample.zip");
        let file = File::create(&path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("docs/readme.txt", options).unwrap();
        writer.write_all(b"read me").unwrap();
        writer.start_file("../outside.txt", options).unwrap();
        writer.write_all(b"unsafe").unwrap();
        writer.finish().unwrap();

        let root = list(path.clone(), String::new()).unwrap();
        assert_eq!(root.entries.len(), 1);
        assert_eq!(root.entries[0].name, "docs");
        assert!(root.entries[0].is_dir);
        assert_eq!(root.skipped_unsafe, 1);

        let nested = list(path, "docs/".into()).unwrap();
        assert_eq!(nested.entries.len(), 1);
        assert_eq!(nested.entries[0].name, "readme.txt");
        assert_eq!(nested.entries[0].size, Some(7));

        std::fs::remove_dir_all(temp).unwrap();
    }
}
