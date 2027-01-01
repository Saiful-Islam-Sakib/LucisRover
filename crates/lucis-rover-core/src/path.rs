use std::{
    ffi::OsString,
    path::{Component, Path, PathBuf, Prefix},
};

/// Explorer's shell name for This PC. It can't exist on disk, so it doubles as the address of the
/// app's drives page (and Windows Explorer understands it too).
pub const THIS_PC: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";

pub fn this_pc() -> PathBuf {
    PathBuf::from(THIS_PC)
}

pub fn is_this_pc(path: &Path) -> bool {
    path.as_os_str() == THIS_PC
}

/// Explorer's shell name for Network; the address of the app's network page.
pub const NETWORK: &str = "::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}";

pub fn network() -> PathBuf {
    PathBuf::from(NETWORK)
}

pub fn is_network(path: &Path) -> bool {
    path.as_os_str() == NETWORK
}

/// Explorer's shell name for the Recycle Bin; the address of the app's Recycle Bin page.
pub const RECYCLE_BIN: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";

pub fn recycle_bin() -> PathBuf {
    PathBuf::from(RECYCLE_BIN)
}

pub fn is_recycle_bin(path: &Path) -> bool {
    path.as_os_str() == RECYCLE_BIN
}

/// The computer name when `path` is a bare `\\server` (the page listing its shares).
pub fn server_of(path: &Path) -> Option<&str> {
    let s = path.to_str()?;
    let name = s.strip_prefix(r"\\")?.trim_end_matches('\\');
    (!name.is_empty() && !name.contains(['\\', '/', '?']) && name != ".").then_some(name)
}

/// `\\server` for a computer name.
pub fn server_path(name: &str) -> PathBuf {
    PathBuf::from(format!(r"\\{name}"))
}

/// Pages the app draws itself instead of listing a folder: This PC, Network, `\\server` and
/// the Recycle Bin.
pub fn is_page(path: &Path) -> bool {
    is_this_pc(path) || is_network(path) || is_recycle_bin(path) || server_of(path).is_some()
}

/// The `\\server` above a share root (`\\server\share` or `\\?\UNC\server\share`).
pub fn share_server(path: &Path) -> Option<PathBuf> {
    let mut c = path.components();
    let Some(Component::Prefix(p)) = c.next() else {
        return None;
    };
    let server = match p.kind() {
        Prefix::UNC(server, _) | Prefix::VerbatimUNC(server, _) => server,
        _ => return None,
    };
    if c.any(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    server
        .to_str()
        .filter(|s| is_lan_server(s))
        .map(server_path)
}

/// Whether a UNC server name is a real computer whose shares can be listed (not WSL or WebDAV).
pub fn is_lan_server(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !(lower == "wsl$" || lower == "wsl.localhost" || lower.contains('@') || lower == "?")
}

/// An `ftp://` address, which Windows can only open in Explorer (it isn't a filesystem path).
pub fn is_ftp(path: &Path) -> bool {
    path.to_str()
        .is_some_and(|s| s.len() > 6 && s.as_bytes()[..6].eq_ignore_ascii_case(b"ftp://"))
}

/// Turns a web address into the WebDAV path Windows can open as a folder:
/// `https://host:444/a/b` → `\\host@SSL@444\DavWWWRoot\a\b`. `None` if it isn't http(s).
pub fn webdav_unc(url: &str) -> Option<PathBuf> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    let (ssl, rest) = if lower.starts_with("https://") {
        (true, &url[8..])
    } else if lower.starts_with("http://") {
        (false, &url[7..])
    } else {
        return None;
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => (h, Some(p)),
        _ => (authority, None),
    };
    if host.is_empty() {
        return None;
    }
    let mut out = format!(r"\\{host}");
    if ssl {
        out.push_str("@SSL");
    }
    if let Some(port) = port.filter(|p| !matches!((*p, ssl), ("443", true) | ("80", false))) {
        out.push('@');
        out.push_str(port);
    }
    out.push_str(r"\DavWWWRoot");
    for part in path.split('/').filter(|p| !p.is_empty()) {
        out.push('\\');
        out.push_str(&percent_decode(part));
    }
    Some(PathBuf::from(out))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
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
    if [
        "network",
        "shell:networkplacesfolder",
        "shell:::{f02c1a0d-be21-4350-88b0-7367fc96ef3c}",
        NETWORK,
    ]
    .iter()
    .any(|n| s.eq_ignore_ascii_case(n))
    {
        return Ok(network());
    }
    if [
        "recycle bin",
        "shell:recyclebinfolder",
        "shell:::{645ff040-5081-101b-9f08-00aa002f954e}",
        RECYCLE_BIN,
    ]
    .iter()
    .any(|n| s.eq_ignore_ascii_case(n))
    {
        return Ok(recycle_bin());
    }
    if let Some(dav) = webdav_unc(s) {
        return Ok(dav);
    }
    if is_ftp(Path::new(s)) {
        return Ok(PathBuf::from(s));
    }
    let bare = s.replace('/', "\\");
    if let Some(name) = server_of(Path::new(&bare)) {
        return Ok(server_path(name));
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

/// True for a file name Win32 treats specially unless the path is verbatim (`\\?\`): device
/// names (`CON`, `nul.txt`, `COM1`…) and names ending in a dot or a space.
pub fn is_special_name(name: &str) -> bool {
    if name.ends_with('.') && name != "." && name != ".." || name.ends_with(' ') {
        return true;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim_end()
        .to_ascii_uppercase();
    let digit =
        |s: &str| s.len() == 4 && matches!(s.as_bytes()[3], b'1'..=b'9' | 0xB9 | 0xB2 | 0xB3);
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ((stem.starts_with("COM") || stem.starts_with("LPT")) && digit(&stem))
}

/// The path to hand to file APIs: the verbatim `\\?\` form when the plain one wouldn't work —
/// longer than Win32's legacy limit, or with a part named like a device or ending in a dot or
/// space. Other paths are returned unchanged. Relative paths are left alone.
pub fn os_path(path: &Path) -> std::borrow::Cow<'_, Path> {
    use std::borrow::Cow;
    let s = path.as_os_str();
    let mut comps = path.components();
    let needs = s.len() >= 248
        || comps
            .any(|c| matches!(c, Component::Normal(n) if is_special_name(&n.to_string_lossy())));
    if !needs || !path.is_absolute() {
        return Cow::Borrowed(path);
    }
    match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Verbatim(_) | Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(..) => {
                Cow::Borrowed(path)
            }
            Prefix::DeviceNS(_) => Cow::Borrowed(path),
            Prefix::UNC(server, share) => {
                let mut root = OsString::from(r"\\?\UNC\");
                root.push(server);
                root.push(r"\");
                root.push(share);
                Cow::Owned(native_components(root, path.components().skip(1)))
            }
            Prefix::Disk(_) => {
                // Verbatim paths aren't normalised by Windows, so do it here.
                let n = normalize(path);
                let mut extended = OsString::from(r"\\?\");
                extended.push(n.as_os_str());
                Cow::Owned(PathBuf::from(extended))
            }
        },
        _ => Cow::Borrowed(path),
    }
}

/// Removes drive/UNC extended prefixes without converting native names to display text.
pub fn plain_path(path: PathBuf) -> PathBuf {
    if !path.is_absolute() {
        return path;
    }
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return path;
    };
    let root = match prefix.kind() {
        Prefix::VerbatimDisk(drive) => OsString::from(format!("{}:", char::from(drive))),
        Prefix::VerbatimUNC(server, share) => {
            let mut root = OsString::from(r"\\");
            root.push(server);
            root.push(r"\");
            root.push(share);
            root
        }
        _ => return path,
    };
    native_components(root, components)
}

fn native_components<'a>(
    mut root: OsString,
    components: impl Iterator<Item = Component<'a>>,
) -> PathBuf {
    for component in components {
        if component == Component::RootDir {
            root.push(r"\");
        } else {
            if !root.as_os_str().as_encoded_bytes().ends_with(b"\\") {
                root.push(r"\");
            }
            root.push(component.as_os_str());
        }
    }
    PathBuf::from(root)
}

/// Path text for display: hides the `\\?\` long-path prefix.
pub fn display_path(path: &Path) -> String {
    if is_this_pc(path) {
        return "This PC".into();
    }
    if is_network(path) {
        return "Network".into();
    }
    if is_recycle_bin(path) {
        return "Recycle Bin".into();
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
    if is_network(path) {
        return vec![("Network".to_owned(), network())];
    }
    if is_recycle_bin(path) {
        return vec![("Recycle Bin".to_owned(), recycle_bin())];
    }
    if let Some(name) = server_of(path) {
        return vec![
            ("Network".to_owned(), network()),
            (name.to_owned(), server_path(name)),
        ];
    }
    let mut acc = PathBuf::new();
    let mut pending_prefix: Option<String> = None;
    for c in path.components() {
        acc.push(c.as_os_str());
        match c {
            Component::Prefix(p) => {
                pending_prefix = Some(match p.kind() {
                    Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share)
                        if server.to_str().is_some_and(is_lan_server) =>
                    {
                        let server = server.to_string_lossy();
                        out.push(("Network".to_owned(), network()));
                        out.push((server.clone().into_owned(), server_path(&server)));
                        share.to_string_lossy().into_owned()
                    }
                    _ => display_path(Path::new(p.as_os_str())),
                })
            }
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
        let labels: Vec<_> = breadcrumbs(Path::new(r"\\srv\share\a"))
            .into_iter()
            .map(|c| c.0)
            .collect();
        assert_eq!(labels, ["Network", "srv", "share", "a"]);
    }

    #[test]
    fn os_paths_for_special_names() {
        let os = |s: &str| os_path(Path::new(s)).to_string_lossy().into_owned();
        assert_eq!(os(r"C:\a\b.txt"), r"C:\a\b.txt");
        assert_eq!(os(r"C:\a\CON"), r"\\?\C:\a\CON");
        assert_eq!(os(r"C:\a\nul.txt\x"), r"\\?\C:\a\nul.txt\x");
        assert_eq!(os(r"C:\a\trailing."), r"\\?\C:\a\trailing.");
        assert_eq!(os(r"C:\a\space \..\x"), r"\\?\C:\a\x");
        assert_eq!(os(r"\\srv\share\COM1"), r"\\?\UNC\srv\share\COM1");
        assert_eq!(os(r"\\?\C:\CON"), r"\\?\C:\CON");
        let long = format!(r"C:\{}\f", "d".repeat(260));
        assert!(os(&long).starts_with(r"\\?\C:\ddd"));
        assert!(
            !is_special_name("console") && !is_special_name("COM0") && is_special_name("lpt9.log")
        );
        assert!(!is_special_name(".gitignore") && !is_special_name(".."));
    }

    #[test]
    fn extended_paths_preserve_non_unicode_drive_and_unc_components() {
        use std::{
            ffi::OsString,
            os::windows::ffi::{OsStrExt, OsStringExt},
        };
        for (plain, extended) in [
            (r"C:\folder\", r"\\?\C:\folder\"),
            (r"\\server\share\", r"\\?\UNC\server\share\"),
        ] {
            let suffix: Vec<u16> = [0xd800, b'x' as u16, b'\\' as u16]
                .into_iter()
                .chain("CON".encode_utf16())
                .collect();
            let original: Vec<_> = plain.encode_utf16().chain(suffix.iter().copied()).collect();
            let path = PathBuf::from(OsString::from_wide(&original));
            let expected: Vec<_> = extended.encode_utf16().chain(suffix).collect();
            assert_eq!(
                os_path(&path).as_os_str().encode_wide().collect::<Vec<_>>(),
                expected
            );
        }
    }

    #[test]
    fn ftp_classification_accepts_unicode_paths_without_byte_boundary_panics() {
        for input in ["C:\\\u{1f4c1}", "C:\\a\u{20ac}", "\\\\\u{1f4c1}\\share"] {
            assert!(!is_ftp(Path::new(input)));
            assert_eq!(
                resolve_input_with(input, None, env).unwrap(),
                normalize(Path::new(input))
            );
        }
        assert!(is_ftp(Path::new("FtP://host/\u{1f4c1}")));
        assert!(!is_ftp(Path::new("ftp://")));
        assert!(!is_ftp(Path::new("ftp:/host")));
    }

    #[test]
    fn network_addresses() {
        assert_eq!(r("network"), NETWORK);
        assert_eq!(r(r"\\NAS"), r"\\NAS");
        assert_eq!(r("//nas/"), r"\\nas");
        assert_eq!(r(r"\\nas\media"), r"\\nas\media\");
        assert_eq!(
            r("https://dav.example.com/remote.php/my%20files"),
            r"\\dav.example.com@SSL\DavWWWRoot\remote.php\my files"
        );
        assert_eq!(r("http://box:8080/"), r"\\box@8080\DavWWWRoot");
        assert_eq!(
            r("ftp://files.example.com/pub"),
            "ftp://files.example.com/pub"
        );
        assert!(is_page(Path::new(r"\\nas")) && is_page(&network()));
        assert!(!is_page(Path::new(r"\\nas\media")));
        assert!(is_page(&recycle_bin()));
        assert_eq!(resolve_input("Recycle Bin", None), Ok(recycle_bin()));
        assert_eq!(
            resolve_input("shell:RecycleBinFolder", None),
            Ok(recycle_bin())
        );
        assert_eq!(display_path(&recycle_bin()), "Recycle Bin");
        assert_eq!(
            breadcrumbs(&recycle_bin()),
            [("Recycle Bin".to_owned(), recycle_bin())]
        );
        assert_eq!(
            share_server(Path::new(r"\\nas\media\")),
            Some(server_path("nas"))
        );
        assert_eq!(share_server(Path::new(r"\\nas\media\x")), None);
        assert_eq!(share_server(Path::new(r"\\wsl.localhost\Ubuntu")), None);
        let crumbs = breadcrumbs(Path::new(r"\\nas"));
        assert_eq!(crumbs[0].1, network());
        assert_eq!(crumbs[1].0, "nas");
        assert_eq!(display_path(&network()), "Network");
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
