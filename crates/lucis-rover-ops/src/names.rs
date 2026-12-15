use crate::osfs;
use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

/// Why a name can't be used for a file or folder at all, or `None` when it's fine.
///
/// Device names (`CON`, `nul.txt`) and names ending in a dot or space are allowed: NTFS
/// stores them and we reach them through `\\?\` paths. See [`special_name_warning`].
pub fn invalid_name_reason(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        return Some("The name can't be empty.");
    }
    if name == "." || name == ".." {
        return Some("\".\" and \"..\" are reserved names.");
    }
    if name
        .chars()
        .any(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c < ' ')
    {
        return Some("A name can't contain any of these characters: < > : \" / \\ | ? *");
    }
    if name.chars().count() > 255 {
        return Some("The name is longer than 255 characters.");
    }
    None
}

/// A warning for names that work here but that Explorer and most other programs can't open.
pub fn special_name_warning(name: &str) -> Option<&'static str> {
    lucis_rover_core::path::is_special_name(name).then_some(
        "Device names (CON, NUL, COM1…) and names ending in a dot or space work here, but Explorer and most other apps can't open them.",
    )
}

/// Splits "report.final.pdf" into ("report.final", ".pdf"). Folders and dotfiles have no extension.
pub fn split_ext(name: &str, is_dir: bool) -> (&str, &str) {
    if is_dir {
        return (name, "");
    }
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UniqueStyle {
    /// "name (2).ext", "name (3).ext" — for "keep both".
    Numbered,
    /// "name - Copy.ext", "name - Copy (2).ext" — for duplicating inside the same folder.
    Copy,
}

/// First path in `dir` derived from `name` that doesn't exist yet.
pub fn unique_path(
    dir: &Path,
    name: impl AsRef<OsStr>,
    is_dir: bool,
    style: UniqueStyle,
) -> PathBuf {
    let name = name.as_ref();
    let path = Path::new(name);
    let (stem, ext) = if is_dir {
        (name, None)
    } else {
        (path.file_stem().unwrap_or(name), path.extension())
    };
    let candidate = |n: u32| -> OsString {
        let mut name = stem.to_owned();
        match (style, n) {
            (UniqueStyle::Numbered, n) => name.push(format!(" ({n})")),
            (UniqueStyle::Copy, 1) => name.push(" - Copy"),
            (UniqueStyle::Copy, n) => name.push(format!(" - Copy ({n})")),
        }
        if let Some(ext) = ext {
            name.push(".");
            name.push(ext);
        }
        name
    };
    let first = if style == UniqueStyle::Numbered { 2 } else { 1 };
    (first..)
        .map(|n| dir.join(candidate(n)))
        .find(|p| osfs::symlink_metadata(p).is_err())
        .expect("an unused name exists")
}

/// Case-insensitive lexical path equality without substituting native name units.
pub fn same_path(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

/// Whether two paths name the same directory entry, for mutation decisions.
///
/// The case-insensitive lexical key must match (so hard links and junction aliases stay
/// distinct entries, as before). When both entries can be inspected, their native object
/// identities must also match: case-sensitive directories (WSL, per-directory NTFS) can hold
/// `a` and `A` as different objects, which the lexical key alone would merge. When either
/// side can't be inspected, the lexical answer is kept.
pub fn same_entry(a: &Path, b: &Path) -> bool {
    same_entry_with(a, b, lucis_rover_platform::fs::entry_identity)
}

fn same_entry_with<I: PartialEq>(
    a: &Path,
    b: &Path,
    identity: impl Fn(&Path) -> std::io::Result<I>,
) -> bool {
    if !same_path(a, b) {
        return false;
    }
    if a.as_os_str() == b.as_os_str() {
        return true;
    }
    match (identity(a), identity(b)) {
        (Ok(left), Ok(right)) => left == right,
        _ => true,
    }
}

/// True when `inner` is `outer` or lies inside it (case-insensitive).
///
/// Lexical: on case-sensitive filesystems it may report containment for differently cased
/// siblings (blocking a recursive operation), and it does not resolve link/junction aliases.
pub fn is_within(inner: &Path, outer: &Path) -> bool {
    let inner = path_key(inner);
    let mut outer = path_key(outer);
    while matches!(outer.last(), Some(b'\\' | b'/')) {
        outer.pop();
    }
    inner == outer
        || (inner.starts_with(&outer) && matches!(inner.get(outer.len()), Some(b'\\' | b'/')))
}

/// Case-insensitive lexical key retaining native units; not a resolved filesystem identity.
pub fn path_key(path: &Path) -> Vec<u8> {
    let plain = lucis_rover_core::path::plain_path(path.to_path_buf());
    let path: PathBuf = plain.components().collect();
    let bytes = path.as_os_str().as_encoded_bytes();
    let mut key = Vec::with_capacity(bytes.len());
    // Native non-Unicode bytes must survive; replacement text would merge different names.
    for chunk in bytes.utf8_chunks() {
        key.extend_from_slice(chunk.valid().to_lowercase().as_bytes());
        key.extend_from_slice(chunk.invalid());
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_names() {
        assert!(invalid_name_reason("report.txt").is_none());
        assert!(invalid_name_reason(".gitignore").is_none());
        assert!(invalid_name_reason("a:b").is_some());
        assert!(invalid_name_reason("trailing.").is_none());
        assert!(special_name_warning("trailing.").is_some());
        assert!(special_name_warning("CON").is_some());
        assert!(special_name_warning("report.txt").is_none());
        assert!(invalid_name_reason("CON").is_none());
        assert!(invalid_name_reason("com1.txt").is_none());

        assert!(special_name_warning("console").is_none());
        assert!(invalid_name_reason("  ").is_some());
    }

    #[test]
    fn splits_extensions() {
        assert_eq!(split_ext("a.tar.gz", false), ("a.tar", ".gz"));
        assert_eq!(split_ext(".bashrc", false), (".bashrc", ""));
        assert_eq!(split_ext("v1.2", true), ("v1.2", ""));
    }

    #[test]
    fn unique_names() {
        let dir = crate::testutil::TempDir::new("names");
        std::fs::write(dir.path().join("a.txt"), "").unwrap();
        let p = unique_path(dir.path(), "a.txt", false, UniqueStyle::Numbered);
        assert_eq!(p.file_name().unwrap(), "a (2).txt");
        let p = unique_path(dir.path(), "a.txt", false, UniqueStyle::Copy);
        assert_eq!(p.file_name().unwrap(), "a - Copy.txt");
        std::fs::write(&p, "").unwrap();
        let p = unique_path(dir.path(), "a.txt", false, UniqueStyle::Copy);
        assert_eq!(p.file_name().unwrap(), "a - Copy (2).txt");
    }

    #[test]
    fn filesystem_identity_vetoes_case_insensitive_matches_only() {
        let fixed = |left: u8, right: u8| {
            move |path: &Path| -> std::io::Result<u8> {
                Ok(if path.ends_with("a") { left } else { right })
            }
        };
        let lower = Path::new(r"C:\case\a");
        let upper = Path::new(r"C:\case\A");
        // Case-insensitive directory: both spellings open one object.
        assert!(same_entry_with(lower, upper, fixed(1, 1)));
        // Case-sensitive directory: distinct objects share the lexical key.
        assert!(!same_entry_with(lower, upper, fixed(1, 2)));
        // Uninspectable entries keep the lexical answer.
        assert!(same_entry_with(
            lower,
            upper,
            |_: &Path| -> std::io::Result<u8> { Err(std::io::ErrorKind::NotFound.into()) }
        ));
        // Hard links/aliases with different keys remain different entries.
        assert!(!same_entry_with(
            lower,
            Path::new(r"C:\case\b"),
            fixed(1, 1)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn real_case_insensitive_folder_spellings_are_one_entry() {
        let dir = crate::testutil::TempDir::new("same-entry-case");
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "").unwrap();
        std::fs::write(dir.path().join("b.txt"), "").unwrap();
        assert!(same_entry(&file, &dir.path().join("A.TXT")));
        assert!(!same_entry(&file, &dir.path().join("b.txt")));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "enables NTFS per-directory case sensitivity; requires LUCIS_ROVER_ALLOW_CASE_SENSITIVE_TESTS=1"]
    fn real_case_sensitive_folder_keeps_differently_cased_entries_distinct() {
        let temp = crate::testutil::TempDir::new("same-entry-case-sensitive");
        let dir = temp.path().join("cs");
        crate::testutil::case_sensitive_dir(&dir);
        let lower = dir.join("a.txt");
        let upper = dir.join("A.txt");
        std::fs::write(&lower, "lower").unwrap();
        std::fs::write(&upper, "upper").unwrap();
        assert_eq!(std::fs::read(&lower).unwrap(), b"lower");
        assert_eq!(std::fs::read(&upper).unwrap(), b"upper");
        assert!(!same_entry(&lower, &upper));
        assert!(same_entry(&lower, &dir.join("a.txt")));
    }

    #[test]
    fn containment() {
        assert!(is_within(Path::new(r"C:\A\b"), Path::new(r"c:\a")));
        assert!(is_within(Path::new(r"C:\A"), Path::new(r"C:\a\")));
        assert!(!is_within(Path::new(r"C:\Ab"), Path::new(r"C:\A")));
        assert!(same_path(
            Path::new(r"C:\X\a.txt"),
            Path::new(r"c:\x\A.TXT")
        ));
    }

    #[cfg(windows)]
    #[test]
    fn native_identity_and_containment_never_use_replacement_display_text() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let name = |unit| Path::new(r"C:\owner").join(OsString::from_wide(&[unit]));
        let first = name(0xd800);
        let other = name(0xd801);
        let display = name(0xfffd);
        assert_eq!(first.to_string_lossy(), display.to_string_lossy());
        assert!(!same_path(&first, &other));
        assert!(!same_path(&first, &display));
        assert!(!is_within(&first.join("child"), &other));
        assert!(is_within(&first.join("child"), &first));
    }

    #[cfg(windows)]
    #[test]
    fn native_drive_unc_and_separator_aliases_compare_without_losing_names() {
        assert!(same_path(
            Path::new(r"\\?\C:\owner\a"),
            Path::new(r"c:/owner/a")
        ));
        assert!(is_within(
            Path::new(r"\\?\UNC\server\share\owner\a"),
            Path::new(r"\\SERVER\share\owner")
        ));
        assert!(!same_path(
            Path::new(r"\\?\Volume{first}\owner\a"),
            Path::new(r"\\?\Volume{second}\owner\a")
        ));
    }
}
