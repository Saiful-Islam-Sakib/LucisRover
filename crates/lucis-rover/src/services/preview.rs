//! Bounded quick-look extraction for folders, text, code, images, and (through Windows) media and
//! document thumbnails and properties.

pub(crate) mod markdown;
pub(crate) mod table;

use lucis_rover_ops::osfs;
use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

const MAX_TEXT_BYTES: u64 = 2 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;

pub(crate) struct PreviewData {
    pub path: PathBuf,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub content: PreviewContent,
    /// Media and document details from Windows (artist, duration, camera, pages…).
    pub props: Vec<(&'static str, String)>,
}

pub(crate) enum PreviewContent {
    Text(String),
    /// Source code or markup, with syntax colours.
    Code(String, Vec<super::highlight::Span>),
    Image(image::RgbaImage),
    /// A Windows shell thumbnail (PDF page, video frame, album art): not the file's real size.
    Thumbnail(image::RgbaImage),
    Folder(Vec<String>),
    Info(String),
    /// From a plugin: (plugin name, what it returned).
    Plugin(String, lucis_rover_plugins::PreviewOut),
}

pub(crate) fn load(
    path: PathBuf,
    plugins: &super::plugins::Snapshot,
) -> Result<PreviewData, String> {
    let metadata = osfs::symlink_metadata(&path)
        .map_err(|error| format!("Couldn't inspect {}: {error}", path.display()))?;
    let is_link = metadata.file_type().is_symlink();
    let is_pdf = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    let mut pdf_pages = None;
    let size = (!metadata.is_dir()).then_some(metadata.len());
    let content = if metadata.is_dir() {
        folder_preview(&path)?
    } else if is_link {
        PreviewContent::Info("Symbolic link or reparse point; open it to follow the target.".into())
    } else if let Some((source, result)) = super::plugins::preview_for(plugins, &path) {
        match result {
            Ok(out) => PreviewContent::Plugin(source, out),
            Err(e) => {
                PreviewContent::Info(format!("The {source} plugin couldn't preview this: {e}"))
            }
        }
    } else if is_image(&path) {
        image_preview(&path, metadata.len())?
    } else if is_pdf && let Some((page, pages)) = crate::media::pdf_page(&path, 900) {
        pdf_pages = Some(pages);
        PreviewContent::Thumbnail(page)
    } else if crate::media::wants_shell_thumbnail(&path)
        && let Some(thumb) = crate::media::thumbnail(&path, 768)?
    {
        PreviewContent::Thumbnail(thumb)
    } else if let Some(kind) = metadata_only_kind(&path) {
        let verb = if kind == "PDF" { "view" } else { "play" };
        PreviewContent::Info(format!(
            "{kind} file. Windows has no thumbnail for it; open the file to {verb} it."
        ))
    } else if metadata.len() > MAX_TEXT_BYTES {
        PreviewContent::Info("Preview limited to text files up to 2 MiB.".into())
    } else {
        text_preview(&path)?
    };
    let mut props = if !metadata.is_dir() && !is_link && crate::media::has_properties(&path) {
        crate::media::properties(&path)?
    } else {
        Vec::new()
    };
    if let Some(n) = pdf_pages
        && !props.iter().any(|(l, _)| *l == "Pages")
    {
        props.push(("Pages", n.to_string()));
    }
    Ok(PreviewData {
        path,
        size,
        modified: metadata.modified().ok(),
        content,
        props,
    })
}

fn folder_preview(path: &Path) -> Result<PreviewContent, String> {
    let entries = osfs::read_dir(path)
        .map_err(|error| format!("Couldn't read {}: {error}", path.display()))?;
    let mut names = Vec::new();
    for entry in entries.take(100) {
        let entry = entry.map_err(|error| format!("Couldn't read a folder entry: {error}"))?;
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort_by_key(|name| name.to_lowercase());
    Ok(PreviewContent::Folder(names))
}

fn image_preview(path: &Path, size: u64) -> Result<PreviewContent, String> {
    if size > MAX_IMAGE_BYTES {
        return Ok(PreviewContent::Info(
            "Image preview limited to files up to 32 MiB.".into(),
        ));
    }
    let bytes = read_bounded(path, MAX_IMAGE_BYTES)?;
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Ok(PreviewContent::Info(
            "Image preview limited to files up to 32 MiB.".into(),
        ));
    }
    let reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|error| format!("Couldn't identify image format: {error}"))?;
    let (width, height) = reader
        .into_dimensions()
        .map_err(|error| format!("Couldn't read image dimensions: {error}"))?;
    if u64::from(width).saturating_mul(u64::from(height)) > MAX_IMAGE_PIXELS {
        return Ok(PreviewContent::Info(
            "Image dimensions exceed the quick-look safety limit.".into(),
        ));
    }
    let decoded = image::load_from_memory(&bytes)
        .map_err(|error| format!("Couldn't decode image: {error}"))?;
    let decoded = if decoded.width() > 1600 || decoded.height() > 1000 {
        decoded.thumbnail(1600, 1000)
    } else {
        decoded
    };
    let image = decoded.to_rgba8();
    Ok(PreviewContent::Image(image))
}

fn text_preview(path: &Path) -> Result<PreviewContent, String> {
    let bytes = read_bounded(path, MAX_TEXT_BYTES)?;
    if bytes.len() as u64 > MAX_TEXT_BYTES {
        return Ok(PreviewContent::Info(
            "Preview limited to text files up to 2 MiB.".into(),
        ));
    }
    match std::str::from_utf8(&bytes) {
        Ok(text) if !text.contains('\0') => Ok(PreviewContent::Text(text.to_owned())),
        _ => {
            let ext = path
                .extension()
                .and_then(|extension| extension.to_str())
                .unwrap_or("file")
                .to_ascii_uppercase();
            Ok(PreviewContent::Info(format!(
                "{ext} file; no text preview is available."
            )))
        }
    }
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let file =
        osfs::open(path).map_err(|error| format!("Couldn't open {}: {error}", path.display()))?;
    osfs::read_bounded(file, limit)
        .map_err(|error| format!("Couldn't read {}: {error}", path.display()))
}

fn is_image(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "bmp" | "gif" | "jpg" | "jpeg" | "png" | "webp"
            )
        })
}

fn metadata_only_kind(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "pdf" => "PDF",
        "aac" | "flac" | "m4a" | "mp3" | "ogg" | "wav" | "wma" => "Audio",
        "avi" | "mkv" | "mov" | "mp4" | "mpeg" | "webm" | "wmv" => "Video",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::SystemTime};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "lucis-rover-preview-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn previews_small_utf8_text_and_folder_contents() {
        let temp = TempDir::new();
        fs::write(temp.0.join("notes.txt"), "hello preview").unwrap();
        let text = load(temp.0.join("notes.txt"), &Default::default()).unwrap();
        assert!(matches!(text.content, PreviewContent::Text(ref s) if s == "hello preview"));
        let folder = load(temp.0.clone(), &Default::default()).unwrap();
        assert!(
            matches!(folder.content, PreviewContent::Folder(ref names) if names.len() == 1 && names[0] == "notes.txt")
        );
    }

    #[test]
    fn plugin_previews_use_the_provided_snapshot_without_changing_other_requests() {
        let temp = TempDir::new();
        let path = temp.0.join("sample.bin");
        fs::write(&path, "MZ hello").unwrap();
        let plugin = lucis_rover_plugins::Plugin::load(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join(r"..\..\plugins\samples\hex-view"),
        );
        assert!(plugin.ok().is_some(), "{:?}", plugin.error);
        let enabled = crate::services::plugins::Snapshot::new(vec![plugin]);
        let disabled = crate::services::plugins::Snapshot::default();
        let captured = enabled.clone();
        for plugins in [&captured, &disabled, &enabled] {
            let preview = load(path.clone(), plugins).unwrap();
            if plugins.is_empty() {
                assert!(
                    matches!(preview.content, PreviewContent::Text(ref text) if text == "MZ hello")
                );
            } else {
                assert!(matches!(
                    preview.content,
                    PreviewContent::Plugin(_, ref output)
                        if output.text.starts_with("00000000  4D 5A")
                ));
            }
        }
        assert_eq!(fs::read(path).unwrap(), b"MZ hello");
    }

    #[test]
    fn decodes_a_small_png_and_limits_oversized_text() {
        let temp = TempDir::new();
        let image_path = temp.0.join("pixel.png");
        let image = image::RgbaImage::from_pixel(1, 1, image::Rgba([1, 2, 3, 255]));
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        fs::write(&image_path, encoded.into_inner()).unwrap();
        let preview = load(image_path, &Default::default()).unwrap();
        match preview.content {
            PreviewContent::Image(image) => assert_eq!(image.dimensions(), (1, 1)),
            PreviewContent::Info(message) => panic!("unexpected image info: {message}"),
            _ => panic!("unexpected preview content"),
        }

        let large_text = temp.0.join("large.txt");
        fs::write(&large_text, vec![b'a'; MAX_TEXT_BYTES as usize + 1]).unwrap();
        let preview = load(large_text, &Default::default()).unwrap();
        assert!(matches!(preview.content, PreviewContent::Info(_)));
    }
}
