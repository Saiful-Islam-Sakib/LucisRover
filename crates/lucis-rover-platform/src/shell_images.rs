//! Thread-affine shell extraction with renderer-independent, bounded RGBA output.

use std::{
    ffi::c_void,
    io,
    mem::size_of,
    path::{Component, Path},
};

use windows::{
    Win32::{
        Foundation::{E_FAIL, E_NOINTERFACE, SIZE},
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC,
            GetDIBits, GetObjectW, HBITMAP, HDC, ReleaseDC,
        },
        Storage::FileSystem::{FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES},
        UI::{
            Shell::{
                IShellItemImageFactory, SHCreateItemFromParsingName, SHFILEINFOW, SHGFI_ICON,
                SHGFI_LARGEICON, SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW, SIIGBF_BIGGERSIZEOK,
                SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY, WTS_E_FAILEDEXTRACTION,
            },
            WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO},
        },
    },
    core::PCWSTR,
};

use crate::{com::Apartment, error::io_error, wstr};

const MAX_EDGE: usize = 4096;
const MAX_PIXELS: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alpha {
    Premultiplied,
    Unmultiplied,
}

pub struct Image {
    size: [usize; 2],
    rgba: Vec<u8>,
    alpha: Alpha,
}

impl Image {
    pub fn new(size: [usize; 2], rgba: Vec<u8>, alpha: Alpha) -> io::Result<Self> {
        if pixel_bytes(size)? != rgba.len() {
            return Err(invalid_bitmap(
                "The shell image has an incomplete pixel buffer.",
            ));
        }
        Ok(Self { size, rgba, alpha })
    }

    pub fn into_parts(self) -> ([usize; 2], Vec<u8>, Alpha) {
        (self.size, self.rgba, self.alpha)
    }

    pub fn byte_len(&self) -> usize {
        self.rgba.len()
    }
}

/// Create and use on the extraction thread. COM interfaces and native handles never escape it.
pub struct ShellImages {
    _apartment: Apartment,
}

impl ShellImages {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            _apartment: Apartment::sta()?,
        })
    }

    pub fn extension_icon(&self, ext: &str) -> io::Result<Option<Image>> {
        let name = if ext.is_empty() {
            "file".to_owned()
        } else {
            format!("file.{ext}")
        };
        self.icon_for(Path::new(&name), true)
    }

    pub fn file_icon(&self, path: &Path) -> io::Result<Option<Image>> {
        self.icon_for(path, false)
    }

    pub fn thumbnail(&self, path: &Path, size: u32) -> io::Result<Option<Image>> {
        self.shell_image(path, size, false)
    }

    /// A real thumbnail, never the file type's icon. Unsupported handlers can return no image.
    pub fn thumbnail_only(&self, path: &Path, size: u32) -> io::Result<Option<Image>> {
        self.shell_image(path, size, true)
    }

    fn icon_for(&self, path: &Path, by_type: bool) -> io::Result<Option<Image>> {
        let wide = if by_type {
            wstr::wide_checked(path)?
        } else {
            image_path(path)?
        };
        let mut info = SHFILEINFOW::default();
        let mut flags = SHGFI_ICON | SHGFI_LARGEICON;
        let mut attrs = FILE_FLAGS_AND_ATTRIBUTES(0);
        if by_type {
            flags |= SHGFI_USEFILEATTRIBUTES;
            attrs = FILE_ATTRIBUTE_NORMAL;
        }
        // SAFETY: The checked string is terminated and lives through the call; info has the
        // exact advertised writable size. SHGFI_ICON transfers ownership of a returned HICON.
        let found = unsafe {
            SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                attrs,
                Some(&mut info),
                size_of::<SHFILEINFOW>() as u32,
                flags,
            )
        };
        let icon = Icon(info.hIcon);
        if found == 0 || icon.0.is_invalid() {
            return Ok(None);
        }
        image_from_icon(&icon)
    }

    fn shell_image(
        &self,
        path: &Path,
        size: u32,
        only_thumbnail: bool,
    ) -> io::Result<Option<Image>> {
        if size == 0 || size as usize > MAX_EDGE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "The shell image edge must be between 1 and 4096 pixels.",
            ));
        }
        let wide = image_path(path)?;
        let mut flags = SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK;
        if only_thumbnail {
            flags |= SIIGBF_THUMBNAILONLY;
        }
        // SAFETY: The terminated native path remains alive. The apartment is initialized
        // here, and the returned interface stays on this thread and is released before it.
        let factory: IShellItemImageFactory =
            unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }
                .map_err(io_error)?;
        let edge = size as i32;
        // SAFETY: The positive dimensions are bounded and the interface belongs to this
        // initialized thread. A successful call transfers one bitmap to the caller.
        let bitmap = match unsafe { factory.GetImage(SIZE { cx: edge, cy: edge }, flags) } {
            Ok(bitmap) => Bitmap(bitmap),
            Err(error)
                if matches!(
                    error.code(),
                    E_FAIL | E_NOINTERFACE | WTS_E_FAILEDEXTRACTION
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(io_error(error)),
        };
        let (size, mut rgba) = bitmap_pixels(&bitmap)?;
        if rgba.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) {
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
        }
        Image::new(size, rgba, Alpha::Premultiplied).map(Some)
    }
}

fn image_path(path: &Path) -> io::Result<Vec<u16>> {
    let path = lucis_rover_core::path::plain_path(path.to_path_buf());
    let wide = wstr::wide_checked(&path)?;
    // Shell image handlers reject verbatim paths but can silently open a different, trimmed
    // file for their plain spelling. Never ask them to resolve a normalization-sensitive name.
    if path.components().any(|component| {
        matches!(component, Component::Normal(name)
            if lucis_rover_core::path::is_special_name(&name.to_string_lossy()))
    }) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Windows shell images don't support literal device, trailing-dot or trailing-space names. Built-in icons remain available.",
        ));
    }
    Ok(wide)
}

fn image_from_icon(icon: &Icon) -> io::Result<Option<Image>> {
    let mut info = ICONINFO::default();
    // SAFETY: The live owned icon is valid and info is an initialized writable output.
    unsafe { GetIconInfo(icon.0, &mut info) }.map_err(io_error)?;
    let color = Bitmap(info.hbmColor);
    let mask = Bitmap(info.hbmMask);
    if color.0.is_invalid() {
        return Ok(None);
    }
    let (size, mut rgba) = bitmap_pixels(&color)?;
    if rgba.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) {
        let (mask_size, mask_rgba) = bitmap_pixels(&mask)?;
        if mask_size[0] != size[0] || mask_size[1] < size[1] {
            return Err(invalid_bitmap("The shell icon has an incomplete AND mask."));
        }
        for (pixel, mask) in rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(mask_rgba.as_chunks::<4>().0)
        {
            pixel[3] = if mask[0] == 0 { 255 } else { 0 };
        }
    }
    Image::new(size, rgba, Alpha::Unmultiplied).map(Some)
}

fn bitmap_pixels(bitmap: &Bitmap) -> io::Result<([usize; 2], Vec<u8>)> {
    if bitmap.0.is_invalid() {
        return Err(invalid_bitmap("Windows returned an invalid shell bitmap."));
    }
    let mut native = BITMAP::default();
    // SAFETY: The bitmap remains live, and native is writable for exactly the supplied size.
    let written = unsafe {
        GetObjectW(
            bitmap.0.into(),
            size_of::<BITMAP>() as i32,
            Some(&mut native as *mut BITMAP as *mut c_void),
        )
    };
    if written != size_of::<BITMAP>() as i32 {
        return Err(invalid_bitmap("Couldn't read the shell bitmap dimensions."));
    }
    let height = native
        .bmHeight
        .checked_abs()
        .filter(|height| *height > 0)
        .ok_or_else(|| invalid_bitmap("The shell bitmap has an invalid height."))?;
    let width = usize::try_from(native.bmWidth)
        .map_err(|_| invalid_bitmap("The shell bitmap has an invalid width."))?;
    let size = [width, height as usize];
    let bytes = pixel_bytes(size)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes).map_err(io::Error::other)?;
    rgba.resize(bytes, 0);
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: native.bmWidth,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: A screen DC is acquired on this thread and released by its nonescaping guard.
    let dc = ScreenDc(unsafe { GetDC(None) });
    if dc.0.is_invalid() {
        return Err(io::Error::other(
            "Couldn't acquire the shell image screen DC.",
        ));
    }
    // SAFETY: All dimensions and checked allocation match the requested top-down 32-bit
    // RGB rows (whose stride is width * 4). Both handles and the output buffers remain live.
    let lines = unsafe {
        GetDIBits(
            dc.0,
            bitmap.0,
            0,
            height as u32,
            Some(rgba.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    if lines != height {
        return Err(invalid_bitmap(
            "Windows returned an incomplete shell bitmap.",
        ));
    }
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok((size, rgba))
}

fn pixel_bytes([width, height]: [usize; 2]) -> io::Result<usize> {
    if width == 0 || height == 0 || width > MAX_EDGE || height > MAX_EDGE {
        return Err(invalid_bitmap(
            "The shell bitmap dimensions exceed the pixel limit.",
        ));
    }
    width
        .checked_mul(height)
        .filter(|pixels| *pixels <= MAX_PIXELS)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| invalid_bitmap("The shell bitmap dimensions exceed the pixel limit."))
}

fn invalid_bitmap(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

struct Icon(HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: SHGFI_ICON transferred this icon to this sole, noncloned owner.
            if let Err(error) = unsafe { DestroyIcon(self.0) } {
                eprintln!("Couldn't release a shell icon: {error}");
            }
        }
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: The image factory or GetIconInfo transferred this bitmap to this
            // sole, noncloned owner; it is not selected into a device context.
            if !unsafe { DeleteObject(self.0.into()) }.as_bool() {
                eprintln!("Couldn't release a shell bitmap.");
            }
        }
    }
}

struct ScreenDc(HDC);

impl Drop for ScreenDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Matches GetDC(None) on this same thread, without transferring the DC.
            if unsafe { ReleaseDC(None, self.0) } == 0 {
                eprintln!("Couldn't release the shell image screen DC.");
            }
        }
    }
}

#[cfg(test)]
mod tests;
