//! Media and document details from the Windows property system — the same values Explorer's
//! Details pane shows (duration, artist, frame size, camera, page count…), formatted by Windows.

use std::path::Path;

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

/// Renders page 1 of a PDF `width` pixels wide with Windows' built-in PDF engine
/// (Windows.Data.Pdf, present on every Windows 10/11), plus the page count. `None` for
/// password-protected or damaged files.
///
/// Drawing goes through a software (WARP) Direct2D device created here. Letting Windows pick
/// the GPU instead crashed some graphics drivers (seen with Intel's) when the app exited.
#[cfg(windows)]
pub(crate) fn pdf_page(path: &Path, width: u32) -> Option<(image::RgbaImage, u32)> {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    // WinRT's blocking waits are safest on a multithreaded apartment, so use a fresh thread.
    std::thread::scope(|s| {
        s.spawn(|| {
            let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let out = render_pdf_page(path, width).ok();
            if init.is_ok() {
                unsafe { CoUninitialize() };
            }
            out
        })
        .join()
        .ok()
        .flatten()
    })
}

#[cfg(windows)]
fn render_pdf_page(path: &Path, width: u32) -> windows::core::Result<(image::RgbaImage, u32)> {
    use windows::{
        Data::Pdf::PdfDocument,
        Storage::StorageFile,
        Win32::{
            Foundation::HMODULE,
            Graphics::{
                Direct2D::{
                    Common::{
                        D2D_COLOR_F, D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED,
                        D2D1_PIXEL_FORMAT,
                    },
                    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_CPU_READ,
                    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
                    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
                    D2D1_MAP_OPTIONS_READ, D2D1CreateFactory, ID2D1Factory1,
                },
                Direct3D::D3D_DRIVER_TYPE_WARP,
                Direct3D11::{
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
                    ID3D11Device,
                },
                Dxgi::{Common::DXGI_FORMAT_B8G8R8A8_UNORM, IDXGIDevice},
            },
            System::WinRT::Pdf::{PDF_RENDER_PARAMS, PdfCreateRenderer},
        },
        core::{HSTRING, Interface},
    };

    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))?.join()?;
    let doc = PdfDocument::LoadFromFileAsync(&file)?.join()?;
    let pages = doc.PageCount()?;
    let page = doc.GetPage(0)?;
    let size = page.Size()?;
    let w = width.max(1);
    let h = ((f64::from(size.Height) / f64::from(size.Width.max(1.0)) * f64::from(w)).round()
        as u32)
        .clamp(1, 8192);

    unsafe {
        let mut device: Option<ID3D11Device> = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_WARP,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
        let dxgi: IDXGIDevice = device.ok_or_else(windows::core::Error::empty)?.cast()?;
        let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let dc = factory
            .CreateDevice(&dxgi)?
            .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        let props = |options| D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: options,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        let px = D2D_SIZE_U {
            width: w,
            height: h,
        };
        let target = dc.CreateBitmap(
            px,
            None,
            0,
            &props(D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW),
        )?;
        dc.SetTarget(&target);
        dc.SetDpi(96.0, 96.0);
        let params = PDF_RENDER_PARAMS {
            SourceRect: D2D_RECT_F::default(),
            DestinationWidth: w,
            DestinationHeight: h,
            BackgroundColor: D2D_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            IgnoreHighContrast: 1,
        };
        let renderer = PdfCreateRenderer(&dxgi)?;
        dc.BeginDraw();
        dc.Clear(Some(
            &params.BackgroundColor as *const D2D_COLOR_F as *const _,
        ));
        let drawn = renderer.RenderPageToDeviceContext(&page, &dc, Some(&params));
        dc.EndDraw(None, None)?;
        drawn?;
        let cpu = dc.CreateBitmap(
            px,
            None,
            0,
            &props(D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW),
        )?;
        cpu.CopyFromBitmap(None, &target, None)?;
        let map = cpu.Map(D2D1_MAP_OPTIONS_READ)?;
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            let row =
                std::slice::from_raw_parts(map.bits.add(y * map.pitch as usize), w as usize * 4);
            for p in row.as_chunks::<4>().0 {
                rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
            }
        }
        cpu.Unmap()?;
        let img = image::RgbaImage::from_raw(w, h, rgba).ok_or_else(windows::core::Error::empty)?;
        Ok((img, pages))
    }
}

#[cfg(not(windows))]
pub(crate) fn pdf_page(_: &Path, _: u32) -> Option<(image::RgbaImage, u32)> {
    None
}

#[cfg(windows)]
pub(crate) fn properties(path: &Path) -> Result<Vec<(&'static str, String)>, String> {
    use windows::{
        Win32::{
            Foundation::PROPERTYKEY,
            System::Com::CoTaskMemFree,
            UI::Shell::PropertiesSystem::{
                GPS_BESTEFFORT, GPS_OPENSLOWITEM, IPropertyStore, PDFF_DEFAULT,
                PSFormatForDisplayAlloc, SHGetPropertyStoreFromParsingName,
            },
        },
        core::{GUID, PCWSTR},
    };

    const DOC: u128 = 0xf29f85e0_4ff9_1068_ab91_08002b27b3d9;
    const MEDIA: u128 = 0x64440490_4c8b_11d1_8b70_080036b11a03;
    const MUSIC: u128 = 0x56a3372e_ce9c_11d2_9f0e_006097c686f6;
    const VIDEO: u128 = 0x64440491_4c8b_11d1_8b70_080036b11a03;
    const IMAGE: u128 = 0x6444048f_4c8b_11d1_8b70_080036b11a03;
    const PHOTO: u128 = 0x14b81da1_0135_4d31_96d9_6cbfc9671a99;
    const KEYS: &[(&str, u128, u32)] = &[
        ("Title", DOC, 2),
        ("Artist", MUSIC, 2),
        ("Album", MUSIC, 4),
        ("Year", MUSIC, 5),
        ("Genre", MUSIC, 11),
        ("Authors", DOC, 4),
        ("Subject", DOC, 3),
        ("Pages", DOC, 14),
        ("Duration", MEDIA, 3),
        ("Frame width", VIDEO, 3),
        ("Frame height", VIDEO, 4),
        ("Frame rate", VIDEO, 6),
        ("Video bit rate", VIDEO, 8),
        ("Audio bit rate", MEDIA, 4),
        ("Sample rate", MEDIA, 5),
        ("Channels", MEDIA, 7),
        ("Dimensions", IMAGE, 13),
        ("Camera maker", PHOTO, 271),
        ("Camera model", PHOTO, 272),
        ("Date taken", PHOTO, 36867),
        ("F-stop", PHOTO, 33437),
        ("Exposure time", PHOTO, 33434),
        ("ISO speed", PHOTO, 34855),
        ("Focal length", PHOTO, 37386),
        ("Program name", DOC, 18),
    ];

    let _apartment = lucis_rover_platform::com::Apartment::sta()
        .map_err(|error| format!("Couldn't initialize shell properties: {error}"))?;
    let wide = lucis_rover_platform::wstr::wide_path_checked(path)
        .map_err(|error| format!("Couldn't read shell properties: {error}"))?;
    let store: IPropertyStore = match unsafe {
        SHGetPropertyStoreFromParsingName(
            PCWSTR(wide.as_ptr()),
            None,
            GPS_BESTEFFORT | GPS_OPENSLOWITEM,
        )
    } {
        Ok(s) => s,
        Err(_) => return Ok(Vec::new()),
    };
    let mut out = Vec::new();
    for &(label, fmtid, pid) in KEYS {
        let key = PROPERTYKEY {
            fmtid: GUID::from_u128(fmtid),
            pid,
        };
        let Ok(value) = (unsafe { store.GetValue(&key) }) else {
            continue;
        };
        let Ok(text) = (unsafe { PSFormatForDisplayAlloc(&key, &value, PDFF_DEFAULT) }) else {
            continue;
        };
        let s = unsafe { text.to_string() }.unwrap_or_default();
        unsafe { CoTaskMemFree(Some(text.0 as _)) };
        // Windows wraps some values in invisible direction marks.
        let s = s.replace(['\u{200e}', '\u{200f}'], "").trim().to_owned();
        if !s.is_empty() {
            out.push((label, s));
        }
    }
    Ok(out)
}

#[cfg(not(windows))]
pub(crate) fn properties(_: &Path) -> Result<Vec<(&'static str, String)>, String> {
    Ok(Vec::new())
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A one-page PDF with a correct cross-reference table.
    fn tiny_pdf() -> Vec<u8> {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 300] >>",
        ];
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend(format!("{} 0 obj\n{o}\nendobj\n", i + 1).bytes());
        }
        let xref = pdf.len();
        pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
        for o in offsets {
            pdf.extend(format!("{o:010} 00000 n \n").bytes());
        }
        pdf.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
                objects.len() + 1
            )
            .bytes(),
        );
        pdf
    }

    /// One second of 8 kHz mono silence.
    fn tiny_wav() -> Vec<u8> {
        let data = vec![0u8; 16_000];
        let mut w = b"RIFF".to_vec();
        w.extend((36 + data.len() as u32).to_le_bytes());
        w.extend(b"WAVEfmt ");
        w.extend(16u32.to_le_bytes());
        w.extend(1u16.to_le_bytes()); // PCM
        w.extend(1u16.to_le_bytes()); // mono
        w.extend(8000u32.to_le_bytes());
        w.extend(16000u32.to_le_bytes());
        w.extend(2u16.to_le_bytes());
        w.extend(16u16.to_le_bytes());
        w.extend(b"data");
        w.extend((data.len() as u32).to_le_bytes());
        w.extend(data);
        w
    }

    #[test]
    fn renders_pdf_first_page() {
        let dir = std::env::temp_dir().join(format!("lucis-rover-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pdf = dir.join("one.pdf");
        std::fs::write(&pdf, tiny_pdf()).unwrap();
        let (page, pages) = pdf_page(&pdf, 400).expect("Windows.Data.Pdf renders the page");
        assert_eq!(pages, 1);
        assert_eq!((page.width(), page.height()), (400, 600));
        // A blank page comes out white, not transparent (which would show as black).
        assert!(page.pixels().all(|p| p.0 == [255, 255, 255, 255]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn reads_media_properties() {
        let dir = std::env::temp_dir().join(format!("lucis-rover-media-p-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("tone.wav");
        std::fs::write(&wav, tiny_wav()).unwrap();
        let props = properties(&wav).unwrap();
        assert!(
            props
                .iter()
                .any(|(l, v)| *l == "Duration" && v.contains("00:00:01")),
            "{props:?}"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
