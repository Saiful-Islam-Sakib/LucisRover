use std::path::{Component, Path, PathBuf, Prefix};

/// Explorer's shell name for This PC. It can't exist on disk, so it doubles as the address of the
/// app's drives page (and Windows Explorer understands it too).
pub const THIS_PC: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";

pub fn this_pc() -> PathBuf {
    PathBuf::from(THIS_PC)
}

pub fn is_this_pc(path: &Path) -> bool {
    path.as_os_str() == THIS_PC
}

/// `C:\` or `\\?\C:\` — a drive's root, whose parent is This PC.
pub fn is_drive_root(path: &Path) -> bool {
    let mut c = path.components();
    matches!(
        c.next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    ) && matches!(c.next(), Some(Component::RootDir))
        && c.next().is_none()
}

/// Turns address-bar text into a path without touching the filesystem (so it never blocks).
///
/// Supports surrounding quotes, `%VAR%` expansion, `~` for the home folder, `/` separators,
/// bare drive letters (`D:`), and paths relative to `cwd` including `..`.
pub fn resolve_input(input: &str, cwd: Option<&Path>) -> Result<PathBuf, String> {
    resolve_input_with(input, cwd, |k| std::env::var(k).ok())
}

pub fn resolve_input_with(
    input: &str,
    cwd: Option<&Path>,
    env: impl Fn(&str) -> Option<String>,
) -> Result<PathBuf, String> {
    let mut s = input.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s = &s[1..s.len() - 1];
    }
    if s.is_empty() {
        return Err("Enter a path.".into());
    }
    if [
        "this pc",
        "computer",
        "my computer",
        "shell:mycomputerfolder",
        THIS_PC,
    ]
    .iter()
    .any(|n| s.eq_ignore_ascii_case(n))
    {
        return Ok(this_pc());
    }
    let mut s = expand_env(s, &env);
    if s == "~" || s.starts_with("~/") || s.starts_with("~\\") {
        let home = env("USERPROFILE")
            .or_else(|| env("HOME"))
            .ok_or("Home folder is unknown.")?;
        s = format!("{home}{}", &s[1..]);
    }
    if cfg!(windows) {
        s = s.replace('/', "\\");
        if s.len() == 2 && s.as_bytes()[0].is_ascii_alphabetic() && s.as_bytes()[1] == b':' {
            s.push('\\');
        }
    }
    let path = PathBuf::from(s);
    let path = if path.is_absolute() {
        path
    } else {
        match cwd {
            Some(c) => c.join(path),
            None => return Err("Relative path with no current folder.".into()),
        }
    };
    Ok(normalize(&path))
}

fn expand_env(s: &str, env: &impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => {
                let name = &after[..end];
                out.push_str(&rest[..start]);
                match env(name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push_str(&rest[..=start]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Resolves `.` and `..` lexically. Verbatim (`\\?\`) paths are returned unchanged.
pub fn normalize(path: &Path) -> PathBuf {
    if let Some(Component::Prefix(p)) = path.components().next()
        && p.kind().is_verbatim()
    {
        return path.to_path_buf();
    }
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !out.has_root() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Path text for display: hides the `\\?\` long-path prefix.
pub fn display_path(path: &Path) -> String {
    if is_this_pc(path) {
        return "This PC".into();
    }
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        s.into_owned()
    }
}

/// Breadcrumb segments as (label, target path). The root segment is e.g. `C:` or `\\server\share`;
/// drive paths start with This PC, like Explorer.
pub fn breadcrumbs(path: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if is_this_pc(path) || path.ancestors().last().is_some_and(is_drive_root) {
        out.push(("This PC".to_owned(), this_pc()));
    }
    if is_this_pc(path) {
        return out;
    }
    let mut acc = PathBuf::new();
    let mut pending_prefix: Option<String> = None;
    for c in path.components() {
        acc.push(c.as_os_str());
        match c {
            Component::Prefix(p) => pending_prefix = Some(display_path(Path::new(p.as_os_str()))),
            Component::RootDir => {
                let label = pending_prefix.take().unwrap_or_else(|| "\\".into());
                out.push((label, acc.clone()));
            }
            Component::Normal(n) => out.push((n.to_string_lossy().into_owned(), acc.clone())),
            Component::CurDir | Component::ParentDir => {}
        }
    }
    if let Some(label) = pending_prefix {
        out.push((label, acc));
    }
    out
}

/// For a path inside a WSL distro (`\\wsl.localhost\Ubuntu\home\me` or `\\wsl$\...`),
/// returns the distro name and the Linux path (`/home/me`).
pub fn wsl_location(path: &Path) -> Option<(String, String)> {
    let s = display_path(path);
    let lower = s.to_ascii_lowercase();
    let rest = [r"\\wsl.localhost\", r"\\wsl$\"]
        .iter()
        .find(|p| lower.starts_with(*p))
        .map(|p| &s[p.len()..])?;
    let mut parts = rest.split('\\').filter(|p| !p.is_empty());
    let distro = parts.next()?.to_owned();
    let linux: Vec<&str> = parts.collect();
    Some((distro, format!("/{}", linux.join("/"))))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn env(k: &str) -> Option<String> {
        match k {
            "USERPROFILE" => Some(r"C:\Users\me".into()),
            "APPDATA" => Some(r"C:\Users\me\AppData\Roaming".into()),
            _ => None,
        }
    }

    fn r(input: &str) -> String {
        resolve_input_with(input, Some(Path::new(r"C:\work\proj")), env)
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn resolves_inputs() {
        assert_eq!(r("%APPDATA%\\x"), r"C:\Users\me\AppData\Roaming\x");
        assert_eq!(r("%NOPE%\\x"), r"C:\work\proj\%NOPE%\x");
        assert_eq!(r("~/Downloads"), r"C:\Users\me\Downloads");
        assert_eq!(r("  \"D:\"  "), r"D:\");
        assert_eq!(r(".."), r"C:\work");
        assert_eq!(r("..\\..\\..\\.."), r"C:\");
        assert_eq!(r("sub/./a/../b"), r"C:\work\proj\sub\b");
        assert_eq!(r("\\Windows"), r"C:\Windows");
        assert_eq!(r("50%off"), r"C:\work\proj\50%off");
        assert!(resolve_input_with("   ", None, env).is_err());
        assert_eq!(r(" this PC "), THIS_PC);
    }

    #[test]
    fn this_pc_is_above_drive_roots() {
        assert!(is_drive_root(Path::new(r"C:\")));
        assert!(is_drive_root(Path::new(r"\\?\D:\")));
        assert!(!is_drive_root(Path::new(r"C:\Users")));
        assert!(!is_drive_root(Path::new(r"\\srv\share\")));
        assert_eq!(display_path(&this_pc()), "This PC");
        assert_eq!(breadcrumbs(&this_pc()).len(), 1);
        assert_eq!(
            breadcrumbs(Path::new(r"\\srv\share\a"))[0].0,
            r"\\srv\share"
        );
    }

    #[test]
    fn display_and_crumbs() {
        assert_eq!(display_path(Path::new(r"\\?\C:\a")), r"C:\a");
        assert_eq!(
            display_path(Path::new(r"\\?\UNC\srv\share\a")),
            r"\\srv\share\a"
        );
        let crumbs = breadcrumbs(Path::new(r"C:\Users\me"));
        let labels: Vec<_> = crumbs.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(labels, ["This PC", "C:", "Users", "me"]);
        assert_eq!(crumbs[0].1, this_pc());
        assert_eq!(crumbs[1].1, PathBuf::from(r"C:\"));
        let crumbs = breadcrumbs(Path::new(r"\\wsl.localhost\Ubuntu\home"));
        assert_eq!(crumbs[0].0, r"\\wsl.localhost\Ubuntu");
        assert_eq!(crumbs[1].1, PathBuf::from(r"\\wsl.localhost\Ubuntu\home"));
    }

    #[test]
    fn wsl_paths() {
        let w = |s: &str| wsl_location(Path::new(s));
        assert_eq!(
            w(r"\\wsl.localhost\Ubuntu\home\me"),
            Some(("Ubuntu".into(), "/home/me".into()))
        );
        assert_eq!(w(r"\\WSL$\Debian\"), Some(("Debian".into(), "/".into())));
        assert_eq!(
            w(r"\\?\UNC\wsl.localhost\Arch\etc"),
            Some(("Arch".into(), "/etc".into()))
        );
        assert_eq!(w(r"C:\wsl.localhost\x"), None);
        assert_eq!(w(r"\\wsl.localhost\"), None);
    }
}
