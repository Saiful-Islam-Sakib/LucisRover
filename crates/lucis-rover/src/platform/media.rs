#![forbid(unsafe_code)]

use std::path::Path;

pub(crate) use lucis_rover_platform::media::{pdf_page, properties};

/// File types worth asking the property system about.
pub(crate) fn has_properties(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg"
            | "jpeg"
            | "png"
            | "gif"
            | "bmp"
            | "webp"
            | "tif"
            | "tiff"
            | "heic"
            | "heif"
            | "avif"
            | "dng"
            | "cr2"
            | "cr3"
            | "nef"
            | "arw"
            | "orf"
            | "rw2"
            | "mp3"
            | "flac"
            | "m4a"
            | "aac"
            | "ogg"
            | "opus"
            | "wav"
            | "wma"
            | "mp4"
            | "m4v"
            | "mkv"
            | "mov"
            | "avi"
            | "wmv"
            | "webm"
            | "mpeg"
            | "mpg"
            | "3gp"
            | "pdf"
            | "docx"
            | "doc"
            | "xlsx"
            | "xls"
            | "pptx"
            | "ppt"
            | "odt"
            | "epub"
    )
}

/// Types the image decoder can't show but Windows can thumbnail.
pub(crate) fn wants_shell_thumbnail(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "heic"
            | "heif"
            | "avif"
            | "tif"
            | "tiff"
            | "dng"
            | "cr2"
            | "cr3"
            | "nef"
            | "arw"
            | "orf"
            | "rw2"
            | "mp3"
            | "flac"
            | "m4a"
            | "wma"
            | "mp4"
            | "m4v"
            | "mkv"
            | "mov"
            | "avi"
            | "wmv"
            | "webm"
            | "mpeg"
            | "mpg"
            | "3gp"
            | "pdf"
            | "docx"
            | "xlsx"
            | "pptx"
            | "epub"
    )
}

/// A shell thumbnail as RGBA, or `None` when Windows has no thumbnail handler for the type.
pub(crate) fn thumbnail(path: &Path, size: u32) -> Result<Option<image::RgbaImage>, String> {
    let shell = lucis_rover_platform::shell_images::ShellImages::new()
        .map_err(|error| format!("Couldn't initialize shell thumbnails: {error}"))?;
    let Some(img) = shell
        .thumbnail_only(path, size)
        .map_err(|error| format!("Couldn't load the shell thumbnail: {error}"))?
    else {
        return Ok(None);
    };
    let img = crate::ui::images::color_image(img);
    let [w, h] = img.resolution();
    let px: Vec<u8> = img
        .pixels()
        .iter()
        .flat_map(|c| c.to_srgba_unmultiplied())
        .collect();
    image::RgbaImage::from_raw(w as u32, h as u32, px)
        .map(Some)
        .ok_or_else(|| "The shell thumbnail has an incomplete pixel buffer.".into())
}
