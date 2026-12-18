use image::{ImageReader, RgbaImage};
use lucis_rover_core::tasks::CancelToken;
use lucis_rover_platform::{
    fs::{open_snapshot, os_path, read_bounded, volume},
    process,
};
use percent_encoding::percent_decode_str;
use std::{
    fs::{File, OpenOptions},
    io::Cursor,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf, Prefix},
    process::Command,
    time::Duration,
};
use url::Url;
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ,
};

const BYTE_LIMIT: usize = 8 * 1024 * 1024;
const PIXEL_LIMIT: u64 = 16 * 1024 * 1024;
const TEXTURE_SIDE: u32 = 1024;

pub(crate) enum Address {
    Anchor(String),
    Web(Url),
    File(PathBuf),
}

pub(crate) fn address(document: &Path, target: &str) -> Result<Address, String> {
    if target.is_empty() || target.len() > 8192 || target.chars().any(char::is_control) {
        return Err("Missing or invalid address.".into());
    }
    if let Some(fragment) = target.strip_prefix('#') {
        let fragment = percent_decode_str(fragment)
            .decode_utf8()
            .map_err(|_| "Invalid heading address.")?;
        return Ok(Address::Anchor(fragment.into_owned()));
    }
    let path = Path::new(target);
    if !matches!(path.components().next(), Some(Component::Prefix(_)))
        && let Ok(url) = Url::parse(target)
    {
        return match url.scheme() {
            "http" | "https" if url.username().is_empty() && url.password().is_none() => {
                Ok(Address::Web(url))
            }
            "file" => {
                check_path(url.to_file_path().map_err(|_| "Invalid file URL.")?).map(Address::File)
            }
            _ => Err("Only HTTP, HTTPS, and ordinary file addresses are supported.".into()),
        };
    }
    let decoded = percent_decode_str(target)
        .decode_utf8()
        .map_err(|_| "Invalid file address.")?;
    let decoded = Path::new(decoded.as_ref());
    let path = if decoded.is_absolute() {
        decoded.to_path_buf()
    } else if decoded.has_root()
        || matches!(decoded.components().next(), Some(Component::Prefix(_)))
    {
        return Err("File addresses must be absolute or relative to the document.".into());
    } else {
        document
            .parent()
            .ok_or("The document has no folder.")?
            .join(decoded)
    };
    check_path(path).map(Address::File)
}

fn check_path(path: PathBuf) -> Result<PathBuf, String> {
    let path = std::path::absolute(path).map_err(|e| format!("Invalid file address: {e}"))?;
    let mut parts = path.components();
    let normal_root = match parts.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => true,
            Prefix::UNC(_, share) | Prefix::VerbatimUNC(_, share) => {
                !share.eq_ignore_ascii_case("pipe") && !share.eq_ignore_ascii_case("mailslot")
            }
            _ => false,
        },
        _ => false,
    };
    if !normal_root
        || parts.any(|part| {
            matches!(part, Component::Normal(name) if name.encode_wide()
            .any(|unit| unit == u16::from(b':') || unit < 32 || (127..=159).contains(&unit)))
        })
    {
        return Err("Device paths and alternate data streams are not supported.".into());
    }
    Ok(path)
}

pub(crate) enum Load {
    ApprovalRequired,
    Ready(RgbaImage),
}

pub(crate) fn load(
    document: &Path,
    target: &str,
    approved: bool,
    cancel: &CancelToken,
) -> Result<Load, String> {
    if cancel.is_cancelled() {
        return Err("Image load cancelled.".into());
    }
    let bytes = match address(document, target)? {
        Address::Anchor(_) => return Err("A heading cannot be loaded as an image.".into()),
        Address::Web(url) => {
            if !approved {
                return Ok(Load::ApprovalRequired);
            }
            download(&url, cancel)?
        }
        Address::File(path) => {
            let file = if approved {
                open_snapshot(&path).map_err(|e| format!("Couldn't open image: {e}"))?
            } else {
                let Some(file) = open_local(&path)? else {
                    return Ok(Load::ApprovalRequired);
                };
                file
            };
            let info = file
                .metadata()
                .map_err(|e| format!("Couldn't inspect image: {e}"))?;
            if !info.is_file() || info.len() > BYTE_LIMIT as u64 {
                return Err("Image must be a regular file no larger than 8 MiB.".into());
            }
            read_bounded(file, BYTE_LIMIT as u64)
                .map_err(|e| format!("Couldn't read image: {e}"))?
        }
    };
    if cancel.is_cancelled() {
        return Err("Image load cancelled.".into());
    }
    decode(&bytes).map(Load::Ready)
}

/// Check each component without following reparse points. Pins exclude mutation/deletion while
/// opening the next component, so a link can't redirect an automatic read to a share.
fn open_local(path: &Path) -> Result<Option<File>, String> {
    let mut paths: Vec<_> = path.ancestors().filter(|p| p.has_root()).collect();
    let Some(root) = paths.pop() else {
        return Err("Image address has no drive root.".into());
    };
    if !matches!(
        root.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    ) || !volume::is_local_drive_root(root)
        || volume::subst_resolved(root).is_some()
    {
        return Ok(None);
    }
    let mut pins = Vec::new();
    for component in paths.into_iter().rev() {
        let leaf = component == path;
        let mut options = OpenOptions::new();
        options
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0);
        if leaf {
            options.read(true);
        } else {
            options.access_mode(0);
        }
        let file = options
            .open(os_path(component))
            .map_err(|e| format!("Couldn't open image path: {e}"))?;
        let attrs = file
            .metadata()
            .map_err(|e| format!("Couldn't inspect image path: {e}"))?
            .file_attributes();
        if attrs & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
            return Ok(None);
        }
        if leaf {
            return Ok(Some(file));
        }
        pins.push(file);
    }
    Err("Image address must name a file, not a drive root.".into())
}

fn download(url: &Url, cancel: &CancelToken) -> Result<Vec<u8>, String> {
    let system =
        std::env::var_os("SystemRoot").ok_or("Windows system directory is unavailable.")?;
    let mut command = Command::new(PathBuf::from(system).join(r"System32\curl.exe"));
    command
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-redirs",
            "4",
            "--globoff",
            "--proto",
            "=http,https",
            "--proto-redir",
            "=http,https",
            "--max-filesize",
        ])
        .arg(BYTE_LIMIT.to_string())
        .arg("--")
        .arg(url.as_str());
    let output = process::capture_bytes(
        &mut command,
        Duration::from_secs(12),
        Some(cancel.flag()),
        BYTE_LIMIT,
    )
    .map_err(|e| format!("Couldn't download image: {e}"))?;
    if !output.status.success() {
        return Err(format!("Couldn't download image ({}).", output.status));
    }
    Ok(output.stdout)
}

fn decode(bytes: &[u8]) -> Result<RgbaImage, String> {
    if bytes.len() > BYTE_LIMIT {
        return Err("Image exceeds the 8 MiB limit.".into());
    }
    let reader = || {
        ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|e| format!("Couldn't recognize image: {e}"))
    };
    let (width, height) = reader()?
        .into_dimensions()
        .map_err(|e| format!("Couldn't inspect image: {e}"))?;
    if u64::from(width) * u64::from(height) > PIXEL_LIMIT {
        return Err("Image exceeds the 16 megapixel preview limit.".into());
    }
    let mut reader = reader()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    reader
        .decode()
        .map(|img| {
            if width > TEXTURE_SIDE || height > TEXTURE_SIDE {
                img.thumbnail(TEXTURE_SIDE, TEXTURE_SIDE).into_rgba8()
            } else {
                img.into_rgba8()
            }
        })
        .map_err(|e| format!("Couldn't decode image: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::SystemTime};

    #[test]
    fn web_and_unc_images_require_consent_before_any_io() {
        for src in [
            "https://example.invalid/a.png",
            r"\\nonexistent\share\a.png",
            "file://nonexistent/share/a.png",
        ] {
            assert!(matches!(
                load(
                    Path::new(r"C:\docs\README.md"),
                    src,
                    false,
                    &CancelToken::default()
                ),
                Ok(Load::ApprovalRequired)
            ));
        }
    }

    #[test]
    fn relative_paths_and_fragments_resolve_without_opening_and_devices_are_rejected() {
        let document = Path::new(r"C:\docs\README.md");
        assert!(
            matches!(address(document, "../other/My%20image.png"), Ok(Address::File(p)) if p == Path::new(r"C:\other\My image.png"))
        );
        assert!(matches!(address(document, "#caf%C3%A9"), Ok(Address::Anchor(s)) if s == "café"));
        for target in [
            "javascript:alert(1)",
            "https://name:secret@example.invalid/a",
            r"\\.\pipe\image",
            r"\\host\pipe\image",
            "x.png%3Astream",
            "anything%00.png",
        ] {
            assert!(address(document, target).is_err(), "{target}");
        }
    }

    #[test]
    fn local_images_outside_the_document_folder_load_and_decode_errors_are_explicit() {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                if let Err(error) = fs::remove_dir_all(&self.0) {
                    eprintln!("Couldn't clean Markdown image fixture: {error}");
                }
            }
        }
        let root = std::env::temp_dir().join(format!(
            "lucis-markdown-image-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let fixture = Fixture(root);
        let document = fixture.0.join(r"docs\readme.md");
        fs::create_dir(document.parent().unwrap()).unwrap();
        let path = fixture.0.join("picture.png");
        RgbaImage::new(1, 1).save(&path).unwrap();
        let cancel = CancelToken::default();
        assert!(matches!(
            load(&document, "../picture.png", false, &cancel),
            Ok(Load::Ready(image)) if image.dimensions() == (1, 1)
        ));
        fs::write(path, b"not an image").unwrap();
        assert!(
            load(&document, "../picture.png", false, &cancel)
                .is_err_and(|error| error.contains("image"))
        );
    }
}
