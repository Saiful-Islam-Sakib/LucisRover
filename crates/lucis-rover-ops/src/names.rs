use std::path::{Path, PathBuf};

/// Why a name can't be used for a file or folder on Windows, or `None` when it's fine.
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
    if name.ends_with('.') || name.ends_with(' ') {
        return Some("A name can't end with a dot or a space.");
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    if reserved {
        return Some("This name is reserved by Windows for a device.");
    }
    if name.chars().count() > 255 {
        return Some("The name is longer than 255 characters.");
    }
    None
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
pub fn unique_path(dir: &Path, name: &str, is_dir: bool, style: UniqueStyle) -> PathBuf {
    let (stem, ext) = split_ext(name, is_dir);
    let candidate = |n: u32| -> String {
        match (style, n) {
            (UniqueStyle::Numbered, n) => format!("{stem} ({n}){ext}"),
            (UniqueStyle::Copy, 1) => format!("{stem} - Copy{ext}"),
            (UniqueStyle::Copy, n) => format!("{stem} - Copy ({n}){ext}"),
        }
    };
    let first = if style == UniqueStyle::Numbered { 2 } else { 1 };
    (first..)
        .map(|n| dir.join(candidate(n)))
        .find(|p| std::fs::symlink_metadata(p).is_err())
        .expect("an unused name exists")
}

/// Case-insensitive path equality, the way Windows compares names.
pub fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// True when `inner` is `outer` or lies inside it (case-insensitive).
pub fn is_within(inner: &Path, outer: &Path) -> bool {
    let inner = inner.to_string_lossy().to_lowercase();
    let outer = outer.to_string_lossy().to_lowercase();
    let outer = outer.trim_end_matches(['\\', '/']);
    inner == outer
        || (inner.starts_with(outer)
            && matches!(inner.as_bytes().get(outer.len()), Some(b'\\' | b'/')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_names() {
        assert!(invalid_name_reason("report.txt").is_none());
        assert!(invalid_name_reason(".gitignore").is_none());
        assert!(invalid_name_reason("a:b").is_some());
        assert!(invalid_name_reason("trailing.").is_some());
        assert!(invalid_name_reason("CON").is_some());
        assert!(invalid_name_reason("com1.txt").is_some());
        assert!(invalid_name_reason("COM0").is_none());
        assert!(invalid_name_reason("console").is_none());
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
    fn containment() {
        assert!(is_within(Path::new(r"C:\A\b"), Path::new(r"c:\a")));
        assert!(is_within(Path::new(r"C:\A"), Path::new(r"C:\a\")));
        assert!(!is_within(Path::new(r"C:\Ab"), Path::new(r"C:\A")));
        assert!(same_path(
            Path::new(r"C:\X\a.txt"),
            Path::new(r"c:\x\A.TXT")
        ));
    }
}
